use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU32;
use std::sync::Arc;

use catchlight_core::{ExtensionKey, Model};
use serde::{Deserialize, Serialize};

use super::evaluate::check_id;
use super::property::digest;
use super::{
    Control, ModelPatch, Property, Result, Sample, TuningDefinition, TuningSelections, TuningValue,
    encode, evaluate, invalid,
};
use crate::{Files, ProjectExtension, ProjectModel, ProjectStore};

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
            self.property.validate(&sample)?;
        }
        Ok(sample)
    }
}

/// A sparse edit on one character. Omitted selections survive, null resets.
/// Offsets are accepted against the model after the manual writes.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TuningEdit {
    pub edits: Vec<(Property, Sample)>,
    pub detach: Vec<String>,
    pub definitions: Vec<TuningDefinition>,
    pub keep_offsets: Vec<String>,
    pub selections: BTreeMap<String, Option<TuningValue>>,
}

struct Catalog {
    ext: ProjectExtension,
    summary: TuningSummary,
    states: BTreeMap<String, Vec<Applied>>,
}

impl Catalog {
    fn new(generator: serde_json::Value) -> Result<Self> {
        let mut ext = ProjectExtension::new(key()?, SCHEMA);
        ext.info.metadata.insert("generator".into(), generator);
        Ok(Self {
            ext,
            summary: TuningSummary::default(),
            states: BTreeMap::new(),
        })
    }

    fn open(held: &ProjectModel, store: &dyn ProjectStore) -> Result<Option<Self>> {
        let Some(ext) = held.files.extension(&key()?, store)? else {
            return Ok(None);
        };
        if ext.info.schema_version != SCHEMA {
            return Err(invalid(format!(
                "unsupported schema {}",
                ext.info.schema_version
            )));
        }
        let controls: BTreeMap<String, Descriptor> = Deserialize::deserialize(
            ext.info
                .metadata
                .get("controls")
                .ok_or_else(|| invalid("missing controls"))?,
        )
        .map_err(invalid)?;
        let selections: TuningSelections =
            serde_json::from_slice(&row(&ext, store, SELECTIONS)?).map_err(invalid)?;
        for (id, descriptor) in &controls {
            check_id(id)?;
            descriptor.control.validate()?;
            if let Some(value) = selections.get(id) {
                descriptor.control.weights(value)?;
            }
        }
        if selections.keys().any(|id| !controls.contains_key(id)) {
            return Err(invalid("unknown selection"));
        }
        Ok(Some(Self {
            ext,
            summary: TuningSummary {
                controls,
                selections,
            },
            states: BTreeMap::new(),
        }))
    }

    fn required(held: &ProjectModel, store: &dyn ProjectStore) -> Result<Self> {
        Self::open(held, store)?.ok_or_else(|| invalid("no tunings"))
    }

    fn descriptor(&self, id: &str) -> Result<&Descriptor> {
        self.summary
            .controls
            .get(id)
            .ok_or_else(|| invalid(format!("unknown tuning {id}")))
    }

    fn definition(&self, store: &dyn ProjectStore, id: &str) -> Result<TuningDefinition> {
        let descriptor = self.descriptor(id)?;
        let bytes = row(&self.ext, store, &format!("targets/{id}.cbor"))?;
        let def = TuningDefinition {
            id: id.to_owned(),
            name: descriptor.name.clone(),
            description: descriptor.description.clone(),
            control: descriptor.control.clone(),
            targets: ciborium::from_reader(&*bytes).map_err(invalid)?,
        };
        def.validate_targets()?;
        Ok(def)
    }

    fn load_states(&mut self, store: &dyn ProjectStore) -> Result<()> {
        for id in self.summary.controls.keys() {
            if !self.states.contains_key(id) {
                let bytes = row(&self.ext, store, &format!("applications/{id}.cbor"))?;
                self.states
                    .insert(id.clone(), ciborium::from_reader(&*bytes).map_err(invalid)?);
            }
        }
        self.check_ownership()
    }

    fn check_ownership(&self) -> Result<()> {
        let mut used = HashMap::new();
        for (id, states) in &self.states {
            for state in states {
                let property = &state.property;
                if let Some(other) = used.insert(property, id) {
                    return Err(invalid(format!("{other} and {id} both write {property:?}")));
                }
            }
        }
        Ok(())
    }

    fn author(&mut self, model: &Model, def: TuningDefinition) -> Result<()> {
        let id = &def.id;
        if self.states.contains_key(id) {
            return Err(invalid(format!("duplicate tuning {id}")));
        }
        let patch = evaluate(&def, &def.control.default_value())?;
        let mut states = Vec::new();
        for (property, sample) in patch.writes {
            if property.capture(model)? != sample {
                return Err(invalid(format!(
                    "{id}: default differs from live {property:?}"
                )));
            }
            states.push(Applied {
                structure: property.structure(model)?,
                property,
                last: Last::of(&sample)?,
                correction: vec![],
            });
        }
        self.ext
            .rows
            .put(format!("targets/{id}.cbor"), encode(&def.targets)?)?;
        self.ext
            .rows
            .put(format!("applications/{id}.cbor"), encode(&states)?)?;
        self.states.insert(id.clone(), states);
        self.summary.selections.remove(id);
        self.summary.controls.insert(
            def.id,
            Descriptor {
                name: def.name,
                description: def.description,
                control: def.control,
            },
        );
        Ok(())
    }

    fn detach(&mut self, id: &str) -> Result<()> {
        if self.summary.controls.remove(id).is_none() {
            return Err(invalid(format!("unknown tuning {id}")));
        }
        self.summary.selections.remove(id);
        self.ext.rows.remove(&format!("applications/{id}.cbor"));
        self.ext.rows.remove(&format!("targets/{id}.cbor"));
        Ok(())
    }

    fn save(mut self, files: &mut Files, definitions_changed: bool) -> Result<()> {
        if definitions_changed {
            self.ext.info.metadata.insert(
                "controls".into(),
                serde_json::to_value(self.summary.controls).map_err(invalid)?,
            );
        }
        self.ext.rows.put(
            SELECTIONS,
            serde_json::to_vec(&self.summary.selections).map_err(invalid)?,
        )?;
        files.put_extension(&self.ext)
    }

    fn conflicts(&self, model: &Model) -> Result<Vec<Conflict>> {
        let mut out = Vec::new();
        for (id, states) in &self.states {
            for state in states {
                if let Some(kind) = state.conflict(model)? {
                    out.push(Conflict {
                        id: id.clone(),
                        property: state.property.clone(),
                        kind,
                    });
                }
            }
        }
        Ok(out)
    }

    fn rebase(
        &mut self,
        store: &dyn ProjectStore,
        model: &Model,
        reviewed: &[Conflict],
    ) -> Result<()> {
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
            let def = self.definition(store, id)?;
            let default = def.control.default_value();
            let patch = def.patch(self.summary.selections.get(id).unwrap_or(&default))?;
            let states = self
                .states
                .get_mut(id)
                .ok_or_else(|| invalid("missing application"))?;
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
                if state.property != property || state.conflict(model)?.as_ref() != Some(kind) {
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
            self.ext
                .rows
                .put(format!("applications/{id}.cbor"), encode(states)?)?;
        }
        Ok(())
    }

    fn select(
        &mut self,
        store: &dyn ProjectStore,
        model: &mut Model,
        changes: BTreeMap<String, Option<TuningValue>>,
    ) -> Result<()> {
        for id in changes.keys() {
            let states = self
                .states
                .get(id)
                .ok_or_else(|| invalid("missing application"))?;
            for state in states {
                if state.conflict(model)?.is_some() {
                    return Err(invalid(format!(
                        "{id}: manual edit to {:?} needs review",
                        state.property
                    )));
                }
            }
        }
        for (id, value) in changes {
            let def = self.definition(store, &id)?;
            let default = def.control.default_value();
            let patch = def.patch(value.as_ref().unwrap_or(&default))?;
            if let Some(value) = value {
                self.summary.selections.insert(id.clone(), value);
            } else {
                self.summary.selections.remove(&id);
            }
            let states = self
                .states
                .get_mut(&id)
                .ok_or_else(|| invalid("missing application"))?;
            if states.len() != patch.writes.len() {
                return Err(invalid("target count changed"));
            }
            for (state, (property, sample)) in states.iter_mut().zip(patch.writes) {
                if state.property != property {
                    return Err(invalid("target changed"));
                }
                let corrected = state.corrected(sample)?;
                property.write(model, &corrected)?;
                state.last = Last::of(&corrected)?;
            }
            for state in states.iter_mut() {
                state.structure = state.property.structure(model)?;
            }
            self.ext
                .rows
                .put(format!("applications/{id}.cbor"), encode(states)?)?;
        }
        Ok(())
    }

    fn edit(
        mut self,
        held: &mut ProjectModel,
        store: &dyn ProjectStore,
        edit: TuningEdit,
    ) -> Result<()> {
        let mut next = if edit.edits.is_empty() {
            Cow::Borrowed(&held.model)
        } else {
            Cow::Owned(ModelPatch { writes: edit.edits }.applied_to(&held.model)?)
        };
        let changed_definitions = !edit.detach.is_empty() || !edit.definitions.is_empty();
        for id in edit.detach {
            self.detach(&id)?;
        }
        for def in edit.definitions {
            self.author(&next, def)?;
        }
        let mut changes = edit.selections;
        for (id, value) in &mut changes {
            let control = &self.descriptor(id)?.control;
            if value
                .as_ref()
                .is_some_and(|v| *v == control.default_value())
            {
                *value = None;
            }
        }
        changes.retain(|id, value| value.as_ref() != self.summary.selections.get(id));
        if changed_definitions || !edit.keep_offsets.is_empty() || !changes.is_empty() {
            self.load_states(store)?;
            if !edit.keep_offsets.is_empty() {
                let mut reviewed = self.conflicts(&next)?;
                for id in &edit.keep_offsets {
                    if !reviewed.iter().any(|c| &c.id == id) {
                        return Err(invalid(format!("no manual edit to {id}")));
                    }
                }
                reviewed.retain(|c| edit.keep_offsets.contains(&c.id));
                self.rebase(store, &next, &reviewed)?;
            }
            if !changes.is_empty() {
                self.select(store, next.to_mut(), changes)?;
            }
            self.save(&mut held.files, changed_definitions)?;
        }
        if let Cow::Owned(model) = next {
            held.model = model;
        }
        Ok(())
    }
}

fn row(ext: &ProjectExtension, store: &dyn ProjectStore, name: &str) -> Result<Arc<[u8]>> {
    Ok(ext
        .rows
        .get(name)
        .ok_or_else(|| invalid(format!("missing row {name}")))?
        .bytes(store)?)
}

/// Read the catalog and sparse selections without fetching any samples.
pub fn read(held: &ProjectModel, store: &dyn ProjectStore) -> Result<Option<TuningSummary>> {
    Ok(Catalog::open(held, store)?.map(|catalog| catalog.summary))
}

pub fn definition(
    held: &ProjectModel,
    store: &dyn ProjectStore,
    id: &str,
) -> Result<TuningDefinition> {
    Catalog::required(held, store)?.definition(store, id)
}

/// Replace the tuning catalog on a newly authored model. Each default must
/// reproduce the live property exactly. Other project files are preserved.
pub fn install(
    held: &mut ProjectModel,
    definitions: Vec<TuningDefinition>,
    generator: serde_json::Value,
) -> Result<()> {
    let mut catalog = Catalog::new(generator)?;
    for def in definitions {
        catalog.author(&held.model, def)?;
    }
    catalog.check_ownership()?;
    catalog.save(&mut held.files, true)
}

/// Apply manual edits, detachments, definitions, reviewed offsets and
/// selections in order. A failure leaves both the model and its files intact.
pub fn update(held: &mut ProjectModel, store: &dyn ProjectStore, edit: TuningEdit) -> Result<()> {
    let catalog = match Catalog::open(held, store)? {
        Some(catalog) => catalog,
        None if !edit.definitions.is_empty() => Catalog::new(serde_json::Value::Null)?,
        None => return Err(invalid("no tunings")),
    };
    catalog.edit(held, store, edit)
}

/// Add one control, or explicitly adopt the current model as the new
/// default of a replacement control. Other selections and offsets survive.
pub fn define(
    held: &mut ProjectModel,
    store: &dyn ProjectStore,
    def: TuningDefinition,
) -> Result<()> {
    let mut edit = TuningEdit::default();
    edit.definitions.push(def);
    update(held, store, edit)
}

/// Remove the control while keeping its current appearance in the model.
pub fn detach(held: &mut ProjectModel, store: &dyn ProjectStore, id: &str) -> Result<()> {
    let mut catalog = Catalog::required(held, store)?;
    catalog.detach(id)?;
    catalog.save(&mut held.files, true)
}

#[derive(Debug, Default, Serialize)]
pub struct Inspection {
    pub tuning: Option<TuningSummary>,
    pub conflicts: Vec<Conflict>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition: Option<TuningDefinition>,
}

/// Compare the catalog with the live model, loading samples only for the requested definition.
pub fn inspect(
    held: &ProjectModel,
    store: &dyn ProjectStore,
    definition: Option<&str>,
) -> Result<Inspection> {
    let Some(mut catalog) = Catalog::open(held, store)? else {
        return if definition.is_some() {
            Err(invalid("no tunings"))
        } else {
            Ok(Inspection::default())
        };
    };
    catalog.load_states(store)?;
    Ok(Inspection {
        conflicts: catalog.conflicts(&held.model)?,
        definition: definition
            .map(|id| catalog.definition(store, id))
            .transpose()?,
        tuning: Some(catalog.summary),
    })
}

/// A conflict pauses only its own control. Call again after any manual edit.
pub fn preview_rebase(held: &ProjectModel, store: &dyn ProjectStore) -> Result<Vec<Conflict>> {
    Ok(inspect(held, store, None)?.conflicts)
}

/// Accept only the reviewed numeric edits as offsets at every control position.
/// Shape changes and ambiguous replacements require a new definition.
pub fn rebase(
    held: &mut ProjectModel,
    store: &dyn ProjectStore,
    reviewed: &[Conflict],
) -> Result<()> {
    let mut catalog = Catalog::required(held, store)?;
    if reviewed.is_empty() {
        return Ok(());
    }
    catalog.load_states(store)?;
    catalog.rebase(store, &held.model, reviewed)?;
    held.files.put_extension(&catalog.ext)
}

pub fn select(
    held: &mut ProjectModel,
    store: &dyn ProjectStore,
    id: &str,
    value: TuningValue,
) -> Result<()> {
    let mut edit = TuningEdit::default();
    edit.selections.insert(id.to_owned(), Some(value));
    update(held, store, edit)
}

pub fn reset(held: &mut ProjectModel, store: &dyn ProjectStore, id: &str) -> Result<()> {
    let mut edit = TuningEdit::default();
    edit.selections.insert(id.to_owned(), None);
    update(held, store, edit)
}

/// Apply a complete preset atomically. Missing entries take their default.
pub fn apply(
    held: &mut ProjectModel,
    store: &dyn ProjectStore,
    values: TuningSelections,
) -> Result<()> {
    let catalog = Catalog::required(held, store)?;
    let mut edit = TuningEdit::default();
    for id in catalog.summary.selections.keys() {
        edit.selections.insert(id.clone(), None);
    }
    edit.selections
        .extend(values.into_iter().map(|(id, v)| (id, Some(v))));
    catalog.edit(held, store, edit)
}
