use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU32;
use std::sync::Arc;

use catchlight_core::{ExtensionKey, Model};
use serde::{Deserialize, Serialize};

use super::evaluate::check_id;
use super::property::digest;
use super::{
    Control, Property, Result, Sample, TuningDefinition, TuningSelections, TuningValue, encode,
    evaluate, invalid,
};
use crate::{ProjectExtension, ProjectModel, ProjectStore};

pub const KEY: &str = "catchlight.tuning";
pub const SCHEMA: NonZeroU32 = NonZeroU32::MIN.saturating_add(1);
const SELECTIONS: &str = "selections.json";

pub fn key() -> Result<ExtensionKey> {
    ExtensionKey::new(KEY).map_err(invalid)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Descriptor {
    pub name: String,
    pub description: String,
    pub control: Control,
}

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct TuningSummary {
    pub controls: BTreeMap<String, Descriptor>,
    pub selections: TuningSelections,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum Last {
    Numeric(Vec<f32>),
    Digest(String),
}

impl Last {
    fn of(sample: &Sample) -> Result<Self> {
        Ok(match sample {
            Sample::Numbers(values) => Self::Numeric(values.clone()),
            _ => Self::Digest(digest(sample)?),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Applied {
    property: Property,
    structure: Option<String>,
    last: Last,
    correction: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conflict {
    pub id: String,
    pub property: Property,
    pub kind: ConflictKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
    Structure,
    Replacement,
    Numeric { last: Vec<f32>, live: Vec<f32> },
}

impl Applied {
    fn conflict(&self, model: &Model) -> Result<Option<ConflictKind>> {
        let p = &self.property;
        let Ok(sample) = p.capture(model) else {
            return Ok(Some(ConflictKind::Structure));
        };
        if p.structure(model)? != self.structure {
            return Ok(Some(ConflictKind::Structure));
        }
        let live = Last::of(&sample)?;
        Ok(if live == self.last {
            None
        } else {
            Some(match (&self.last, live) {
                (Last::Numeric(last), Last::Numeric(live)) if live.len() == last.len() => {
                    ConflictKind::Numeric {
                        last: last.clone(),
                        live,
                    }
                }
                _ => ConflictKind::Replacement,
            })
        })
    }

    fn corrected(&self, mut sample: Sample) -> Result<Sample> {
        if !self.correction.is_empty() {
            let Sample::Numbers(values) = &mut sample else {
                return Err(invalid("non-numeric correction"));
            };
            if self.correction.len() != values.len() {
                return Err(invalid("wrong correction size"));
            }
            for (v, delta) in values.iter_mut().zip(&self.correction) {
                *v = (f64::from(*v) + delta) as f32;
            }
        }
        self.property.validate(&sample)?;
        Ok(sample)
    }
}

fn extension(held: &ProjectModel, store: &dyn ProjectStore) -> Result<Option<ProjectExtension>> {
    let extension = held.files.extension(&key()?, store)?;
    if let Some(ext) = &extension
        && ext.info.schema_version != SCHEMA
    {
        return Err(invalid(format!(
            "unsupported schema {}",
            ext.info.schema_version
        )));
    }
    Ok(extension)
}

fn row(ext: &ProjectExtension, store: &dyn ProjectStore, name: &str) -> Result<Arc<[u8]>> {
    Ok(ext
        .rows
        .get(name)
        .ok_or_else(|| invalid(format!("missing row {name}")))?
        .bytes(store)?)
}

fn summary(ext: &ProjectExtension, store: &dyn ProjectStore) -> Result<TuningSummary> {
    let controls: BTreeMap<String, Descriptor> = serde_json::from_value(
        ext.info
            .metadata
            .get("controls")
            .ok_or_else(|| invalid("missing controls"))?
            .clone(),
    )
    .map_err(invalid)?;
    let selections: TuningSelections =
        serde_json::from_slice(&row(ext, store, SELECTIONS)?).map_err(invalid)?;
    for (id, descriptor) in &controls {
        check_id(id)?;
        let control = &descriptor.control;
        let default = control.default_value();
        control.check(selections.get(id).unwrap_or(&default))?;
    }
    if selections.keys().any(|id| !controls.contains_key(id)) {
        return Err(invalid("unknown selection"));
    }
    Ok(TuningSummary {
        controls,
        selections,
    })
}

/// Read the catalog and sparse selections without fetching any samples.
pub fn read(held: &ProjectModel, store: &dyn ProjectStore) -> Result<Option<TuningSummary>> {
    extension(held, store)?
        .map(|ext| summary(&ext, store))
        .transpose()
}

fn load(
    ext: &ProjectExtension,
    store: &dyn ProjectStore,
    id: &str,
    descriptor: &Descriptor,
) -> Result<TuningDefinition> {
    let bytes = row(ext, store, &format!("targets/{id}.cbor"))?;
    let targets = ciborium::from_reader(&*bytes).map_err(invalid)?;
    Ok(TuningDefinition {
        id: id.to_owned(),
        name: descriptor.name.clone(),
        description: descriptor.description.clone(),
        control: descriptor.control.clone(),
        targets,
    })
}

pub fn definition(
    held: &ProjectModel,
    store: &dyn ProjectStore,
    id: &str,
) -> Result<TuningDefinition> {
    let ext = extension(held, store)?.ok_or_else(|| invalid("no tunings"))?;
    let catalog = summary(&ext, store)?;
    let descriptor = catalog
        .controls
        .get(id)
        .ok_or_else(|| invalid(format!("unknown tuning {id}")))?;
    let def = load(&ext, store, id, descriptor)?;
    evaluate(&def, &def.control.default_value())?;
    Ok(def)
}

fn applications(
    ext: &ProjectExtension,
    store: &dyn ProjectStore,
    catalog: &TuningSummary,
) -> Result<BTreeMap<String, Vec<Applied>>> {
    let mut used = HashMap::new();
    let mut all = BTreeMap::new();
    for id in catalog.controls.keys() {
        let bytes = row(ext, store, &format!("applications/{id}.cbor"))?;
        let states: Vec<Applied> = ciborium::from_reader(&*bytes).map_err(invalid)?;
        for state in &states {
            own(&mut used, &state.property, id)?;
        }
        all.insert(id.clone(), states);
    }
    Ok(all)
}

fn own(used: &mut HashMap<Property, String>, p: &Property, id: &str) -> Result<()> {
    if let Some(other) = used.insert(p.clone(), id.to_owned()) {
        return Err(invalid(format!("{other} and {id} both write {p:?}")));
    }
    Ok(())
}

fn author(
    ext: &mut ProjectExtension,
    model: &Model,
    def: TuningDefinition,
    catalog: &mut TuningSummary,
    used: &mut HashMap<Property, String>,
) -> Result<()> {
    let id = &def.id;
    if catalog.controls.contains_key(id) {
        return Err(invalid(format!("duplicate tuning {id}")));
    }
    let patch = evaluate(&def, &def.control.default_value())?;
    let mut states = Vec::new();
    for (property, sample) in patch.writes {
        own(used, &property, id)?;
        if property.capture(model)? != sample {
            return Err(invalid(format!(
                "{id}: default differs from live {property:?}"
            )));
        }
        let structure = property.structure(model)?;
        states.push(Applied {
            property,
            structure,
            last: Last::of(&sample)?,
            correction: vec![],
        });
    }
    ext.rows
        .put(format!("targets/{id}.cbor"), encode(&def.targets)?)?;
    ext.rows
        .put(format!("applications/{id}.cbor"), encode(&states)?)?;
    catalog.controls.insert(
        def.id,
        Descriptor {
            name: def.name,
            description: def.description,
            control: def.control,
        },
    );
    Ok(())
}

fn save(held: &mut ProjectModel, mut ext: ProjectExtension, catalog: TuningSummary) -> Result<()> {
    ext.info.metadata.insert(
        "controls".into(),
        serde_json::to_value(catalog.controls).map_err(invalid)?,
    );
    ext.rows.put(
        SELECTIONS,
        serde_json::to_vec(&catalog.selections).map_err(invalid)?,
    )?;
    held.files.put_extension(&ext)
}

/// Replace the tuning catalog on a newly authored model. Each default must
/// reproduce the live property exactly. Other project files are preserved.
pub fn install(
    held: &mut ProjectModel,
    definitions: Vec<TuningDefinition>,
    generator: serde_json::Value,
) -> Result<()> {
    let mut ext = ProjectExtension::new(key()?, SCHEMA);
    let mut catalog = TuningSummary::default();
    let mut used = HashMap::new();
    for def in definitions {
        author(&mut ext, &held.model, def, &mut catalog, &mut used)?;
    }
    ext.info.metadata.insert("generator".into(), generator);
    save(held, ext, catalog)
}

/// Add one control, or explicitly adopt the current model as the new
/// default of a replacement control. Other selections and offsets survive.
pub fn define(
    held: &mut ProjectModel,
    store: &dyn ProjectStore,
    def: TuningDefinition,
) -> Result<()> {
    let Some(mut ext) = extension(held, store)? else {
        return install(held, vec![def], serde_json::Value::Null);
    };
    let mut catalog = summary(&ext, store)?;
    catalog.controls.remove(&def.id);
    catalog.selections.remove(&def.id);
    let mut used = HashMap::new();
    for (id, states) in applications(&ext, store, &catalog)? {
        for state in states {
            own(&mut used, &state.property, &id)?;
        }
    }
    author(&mut ext, &held.model, def, &mut catalog, &mut used)?;
    save(held, ext, catalog)
}

/// Remove the control while keeping its current appearance in the model.
pub fn detach(held: &mut ProjectModel, store: &dyn ProjectStore, id: &str) -> Result<()> {
    let mut ext = extension(held, store)?.ok_or_else(|| invalid("no tunings"))?;
    let mut catalog = summary(&ext, store)?;
    if catalog.controls.remove(id).is_none() {
        return Err(invalid(format!("unknown tuning {id}")));
    }
    catalog.selections.remove(id);
    ext.rows.remove(&format!("applications/{id}.cbor"));
    ext.rows.remove(&format!("targets/{id}.cbor"));
    save(held, ext, catalog)
}

/// A conflict pauses only its own control. Call again after any manual edit.
pub fn preview_rebase(held: &ProjectModel, store: &dyn ProjectStore) -> Result<Vec<Conflict>> {
    let Some(ext) = extension(held, store)? else {
        return Ok(vec![]);
    };
    let mut out = Vec::new();
    for (id, states) in applications(&ext, store, &summary(&ext, store)?)? {
        for state in states {
            if let Some(kind) = state.conflict(&held.model)? {
                out.push(Conflict {
                    id: id.clone(),
                    property: state.property,
                    kind,
                });
            }
        }
    }
    Ok(out)
}

/// Accept only the reviewed numeric edits as offsets at every control position.
/// Shape changes and ambiguous replacements require a new definition.
pub fn rebase(
    held: &mut ProjectModel,
    store: &dyn ProjectStore,
    reviewed: &[Conflict],
) -> Result<()> {
    let mut ext = extension(held, store)?.ok_or_else(|| invalid("no tunings"))?;
    let catalog = summary(&ext, store)?;
    let mut all = applications(&ext, store, &catalog)?;
    if reviewed.is_empty() {
        return Ok(());
    }
    let mut groups = BTreeMap::<&str, HashMap<&Property, &ConflictKind>>::new();
    for conflict in reviewed {
        if groups
            .entry(&conflict.id)
            .or_default()
            .insert(&conflict.property, &conflict.kind)
            .is_some()
        {
            return Err(invalid("duplicate rebase target"));
        }
    }
    for (id, mut changes) in groups {
        let descriptor = catalog
            .controls
            .get(id)
            .ok_or_else(|| invalid("unknown tuning"))?;
        let states = all
            .get_mut(id)
            .ok_or_else(|| invalid("missing application"))?;
        let def = load(&ext, store, id, descriptor)?;
        let default = descriptor.control.default_value();
        let patch = evaluate(&def, catalog.selections.get(id).unwrap_or(&default))?;
        for ((state, (property, raw)), target) in
            states.iter_mut().zip(patch.writes).zip(&def.targets)
        {
            let Some(kind) = changes.remove(&property) else {
                continue;
            };
            let (ConflictKind::Numeric { live, .. }, Sample::Numbers(raw)) = (kind, raw) else {
                return Err(invalid(
                    "cannot offset a structural change or a replacement",
                ));
            };
            if state.property != property || state.conflict(&held.model)?.as_ref() != Some(kind) {
                return Err(invalid("stale rebase preview"));
            }
            if raw.len() != live.len() {
                return Err(invalid("changed target shape"));
            }
            // The raw sample excludes all previous offsets. One difference
            // from it captures the cumulative edit without double counting.
            state.correction = live
                .iter()
                .zip(&raw)
                .map(|(a, b)| f64::from(*a) - f64::from(*b))
                .collect();
            state.last = Last::Numeric(live.clone());
            if state.corrected(Sample::Numbers(raw))? != Sample::Numbers(live.clone()) {
                return Err(invalid("correction cannot reproduce the current pose"));
            }
            for sample in &target.samples {
                state.corrected(sample.clone())?;
            }
        }
        if !changes.is_empty() {
            return Err(invalid("unknown rebase target"));
        }
        ext.rows
            .put(format!("applications/{id}.cbor"), encode(states)?)?;
    }
    held.files.put_extension(&ext)
}

pub fn select(
    held: &mut ProjectModel,
    store: &dyn ProjectStore,
    id: &str,
    value: TuningValue,
) -> Result<()> {
    let mut values = read(held, store)?
        .ok_or_else(|| invalid("no tunings"))?
        .selections;
    values.insert(id.to_owned(), value);
    apply(held, store, values)
}

pub fn reset(held: &mut ProjectModel, store: &dyn ProjectStore, id: &str) -> Result<()> {
    let catalog = read(held, store)?.ok_or_else(|| invalid("no tunings"))?;
    let mut values = catalog.selections;
    if !catalog.controls.contains_key(id) {
        return Err(invalid(format!("unknown tuning {id}")));
    }
    values.remove(id);
    apply(held, store, values)
}

/// Apply a complete preset atomically. Missing entries take their default.
pub fn apply(
    held: &mut ProjectModel,
    store: &dyn ProjectStore,
    mut values: TuningSelections,
) -> Result<()> {
    let mut ext = extension(held, store)?.ok_or_else(|| invalid("no tunings"))?;
    let catalog = summary(&ext, store)?;
    for (id, value) in &values {
        let descriptor = catalog
            .controls
            .get(id)
            .ok_or_else(|| invalid(format!("unknown tuning {id}")))?;
        descriptor.control.check(value)?;
    }
    values.retain(|id, v| *v != catalog.controls[id].control.default_value());
    if values == catalog.selections {
        return Ok(());
    }
    let mut all = applications(&ext, store, &catalog)?;
    let mut next = held.model.clone();
    for (id, descriptor) in &catalog.controls {
        if values.get(id) == catalog.selections.get(id) {
            continue;
        }
        let def = load(&ext, store, id, descriptor)?;
        let default = descriptor.control.default_value();
        let patch = evaluate(&def, values.get(id).unwrap_or(&default))?;
        let states = all
            .get_mut(id)
            .ok_or_else(|| invalid("missing application"))?;
        if states.len() != patch.writes.len() {
            return Err(invalid("target count changed"));
        }
        for (state, (property, sample)) in states.iter_mut().zip(patch.writes) {
            if state.property != property {
                return Err(invalid("target changed"));
            }
            if state.conflict(&held.model)?.is_some() {
                return Err(invalid(format!(
                    "{id}: manual edit to {property:?} needs review"
                )));
            }
            let corrected = state.corrected(sample)?;
            property.write(&mut next, &corrected)?;
            state.last = Last::of(&corrected)?;
        }
        for state in states.iter_mut() {
            state.structure = state.property.structure(&next)?;
        }
        ext.rows
            .put(format!("applications/{id}.cbor"), encode(states)?)?;
    }
    ext.rows
        .put(SELECTIONS, serde_json::to_vec(&values).map_err(invalid)?)?;
    held.files.put_extension(&ext)?;
    held.model = next;
    Ok(())
}
