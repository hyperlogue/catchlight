//! Reversible auto-rig adjustments kept with the model in a Project.
//! A normal model export plays the selected settings without these files.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::sync::Arc;

use catchlight_core::{ExtensionKey, Model, ModelNodeKind, TexId};
use catchlight_project::{
    BlobHash, Files, ProjectError, ProjectExtension, ProjectModel, ProjectStore,
};
use serde::{Deserialize, Serialize};

use crate::error::{Result, RigError};
use crate::ops::pil;
use crate::repair::Clothing;
use crate::rig::{compact, motion_fit, mouth_follow};
use crate::rigmeasure::hair_parts;
use crate::standard;

pub const KEY: &str = "catchlight.tuning";
pub const SCHEMA: NonZeroU32 = NonZeroU32::MIN;
const BEFORE: &str = "before-hair";
const BUILT: &str = "as-built";

pub fn key() -> Result<ExtensionKey> {
    ExtensionKey::new(KEY).map_err(|e| RigError::Rig(e.to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HairSwing {
    #[default]
    AsBuilt,
    Looser,
    Calmer,
    Subtler,
    Livelier,
}

impl HairSwing {
    pub(crate) const fn fit(self) -> (f64, f64) {
        let (amplitude, damping) = match self {
            Self::AsBuilt => (1.0, 1.0),
            Self::Looser => (1.0, 0.7),
            Self::Calmer => (1.0, 1.6),
            Self::Subtler => (0.6, 1.0),
            Self::Livelier => (1.5, 1.0),
        };
        (
            amplitude * motion_fit::DEFAULT_AMPLITUDE,
            damping * motion_fit::DEFAULT_DAMPING,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClothingShading {
    #[default]
    Cleaned,
    Drawn,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Settings {
    pub hair_swing: HairSwing,
    /// None keeps the original calibration.
    pub mouth_lead: Option<f64>,
    pub clothing_shading: ClothingShading,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Controls {
    pub active: Settings,
    pub hair_swing: bool,
    pub mouth_lead: Option<mouth_follow::LeadRange>,
    pub garments: Vec<TexId>,
    model_hash: String,
}

fn invalid(reason: &str) -> RigError {
    RigError::Rig(format!("{KEY}: {reason}"))
}

impl Controls {
    fn validate(&self, settings: Settings) -> Result<()> {
        if !self.hair_swing && settings.hair_swing != HairSwing::AsBuilt {
            return Err(invalid("hair swing unavailable"));
        }
        if let Some(value) = settings.mouth_lead
            && !self
                .mouth_lead
                .is_some_and(|range| value.is_finite() && (range.min..=range.max).contains(&value))
        {
            return Err(invalid("mouth lead outside the calibrated range"));
        }
        if self.garments.is_empty() && settings.clothing_shading == ClothingShading::Drawn {
            return Err(invalid("drawn clothing unavailable"));
        }
        Ok(())
    }

    fn save(&self, extension: &mut ProjectExtension, files: &mut Files) -> Result<()> {
        extension
            .info
            .metadata
            .insert("controls".into(), serde_json::to_value(self)?);
        files.put_extension(extension)?;
        Ok(())
    }
}

fn hash(model: &Model) -> Result<String> {
    Ok(BlobHash::of(&model.to_clm_bytes()?).to_string())
}

fn garments(model: &Model, clothing: Clothing, rows: &mut Files) -> Result<Vec<TexId>> {
    let mut ids = Vec::new();
    for (name, (drawn, cleaned)) in clothing {
        let Some(ModelNodeKind::Part(part)) = model
            .node_ids()
            .filter_map(|id| model.node(id))
            .find(|node| node.properties.name.as_str() == name)
            .map(|node| &node.kind)
        else {
            continue;
        };
        let Some(albedo) = part.albedo() else {
            continue;
        };
        let Some(texture) = model.texture(albedo) else {
            continue;
        };
        // A later repair or the body fit may have repainted this receiver.
        if texture.data.as_ref() != compact::png(&cleaned)? || drawn.alpha() != cleaned.alpha() {
            continue;
        }
        let original = compact::png(&drawn)?;
        if original == texture.data.as_ref() {
            continue;
        }
        let i = ids.len();
        rows.put(format!("clothing/{i}/drawn.png"), original)?;
        rows.put(format!("clothing/{i}/cleaned.png"), texture.data.clone())?;
        ids.push(albedo.clone());
    }
    Ok(ids)
}

pub(crate) fn create(
    name: String,
    model: Model,
    tune_hair: bool,
    clothing: Clothing,
) -> Result<ProjectModel> {
    let mut extension = ProjectExtension::new(key()?, SCHEMA);
    extension.info.metadata.insert(
        "generator".into(),
        serde_json::json!({"name":env!("CARGO_PKG_NAME"),"version":env!("CARGO_PKG_VERSION")}),
    );
    let before = tune_hair.then(|| model.to_structure_bytes()).transpose()?;
    let mut model = crate::pipeline::assemble(model, tune_hair.then_some(HairSwing::AsBuilt))?;
    standard::move_to_controls(&mut model)?;
    let hair_swing = tune_hair && !hair_parts(&model).is_empty();
    if hair_swing && let Some(before) = before {
        extension.rows.put(BEFORE, before)?;
    }
    let controls = Controls {
        active: Settings::default(),
        hair_swing,
        mouth_lead: mouth_follow::lead_range(&model)?,
        garments: garments(&model, clothing, &mut extension.rows)?,
        model_hash: hash(&model)?,
    };
    let mut files = Files::default();
    controls.save(&mut extension, &mut files)?;
    Ok(ProjectModel { name, model, files })
}

/// Reads only the tuning header, including the choices currently in effect.
pub fn read(held: &ProjectModel, store: &dyn ProjectStore) -> Result<Option<Controls>> {
    let Some(mut info) = held.files.extension_info(&key()?, store)? else {
        return Ok(None);
    };
    if info.schema_version != SCHEMA {
        return Err(invalid("unsupported tuning schema"));
    }
    let data = info
        .metadata
        .remove("controls")
        .ok_or_else(|| invalid("missing controls"))?;
    Ok(Some(serde_json::from_value(data)?))
}

fn row(rows: &Files, store: &dyn ProjectStore, name: &str) -> Result<Arc<[u8]>> {
    let file = rows
        .get(name)
        .ok_or_else(|| invalid(&format!("missing {name}")))?;
    Ok(file.bytes(store).map_err(ProjectError::from)?)
}

fn restore(model: &Model, bytes: &[u8], garments: &BTreeMap<TexId, Arc<[u8]>>) -> Result<Model> {
    let mut next = Model::new();
    next.replace_structure(
        bytes,
        |id| {
            let mut texture = model.texture(id)?.clone();
            if let Some(data) = garments.get(id) {
                texture.data = data.clone();
            }
            Some(texture)
        },
        |key| model.extensions().get(key)?.bytes().cloned(),
        None,
    )?;
    Ok(next)
}

fn refit(hair: HairSwing, built: &Model, bytes: &[u8]) -> Result<Model> {
    let before = restore(built, bytes, &BTreeMap::new())?;
    let mut model = crate::pipeline::assemble(before, Some(hair))?;
    standard::move_to_controls(&mut model)?;
    let parts = hair_parts(built);
    let original = motion_fit::all_folds(built, &parts)?;
    for (id, after) in motion_fit::all_folds(&model, &parts)? {
        let before = original.get(&id).copied().unwrap_or_default();
        if after.flipped > before.flipped || after.squeezed > before.squeezed {
            return Err(invalid(&format!("this swing worsens folds in {id}")));
        }
    }
    Ok(model)
}

/// Apply all choices together. Starting from the same rig avoids accumulating
/// offsets. Refuse a stale rig instead of overwriting unrelated model edits.
pub fn apply(held: &mut ProjectModel, store: &dyn ProjectStore, settings: Settings) -> Result<()> {
    let mut controls = read(held, store)?.ok_or_else(|| invalid("no tuning data"))?;
    controls.validate(settings)?;
    if controls.model_hash != hash(&held.model)? {
        return Err(invalid("model has changed since tuning"));
    }
    if settings == controls.active {
        return Ok(());
    }
    let mut extension = held
        .files
        .extension(&key()?, store)?
        .ok_or_else(|| invalid("no tuning data"))?;
    let rows = &mut extension.rows;
    // The Project already holds the original structure until the first edit.
    if controls.active == Settings::default() && rows.get(BUILT).is_none() {
        rows.put(BUILT, held.model.to_structure_bytes()?)?;
    }
    let mut garments = BTreeMap::new();
    if settings.clothing_shading != controls.active.clothing_shading {
        let kind = match settings.clothing_shading {
            ClothingShading::Cleaned => "cleaned",
            ClothingShading::Drawn => "drawn",
        };
        for (i, id) in controls.garments.iter().enumerate() {
            let data = row(rows, store, &format!("clothing/{i}/{kind}.png"))?;
            let texture = held
                .model
                .texture(id)
                .ok_or_else(|| invalid("missing garment"))?;
            if pil::shape(&data)? != pil::shape(&texture.data)?
                || pil::decode_rgba(&data)?.alpha() != pil::decode_rgba(&texture.data)?.alpha()
            {
                return Err(invalid("garment silhouette has changed"));
            }
            garments.insert(id.clone(), data);
        }
    }
    let built = restore(&held.model, &row(rows, store, BUILT)?, &garments)?;
    let mut model = match settings.hair_swing {
        HairSwing::AsBuilt => built,
        hair => refit(hair, &built, &row(rows, store, BEFORE)?)?,
    };
    if let Some(lead) = settings.mouth_lead {
        model = mouth_follow::with_lead(&model, lead)?;
    }
    if settings == Settings::default() {
        rows.remove(BUILT);
    }
    controls.model_hash = hash(&model)?;
    controls.active = settings;
    controls.save(&mut extension, &mut held.files)?;
    held.model = model;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::fixture::{hair, head};
    use catchlight_project::{Contents, MemoryStore, Project};

    #[test]
    fn tuning_survives_saving_and_resets_to_the_same_export() {
        let rig = hair(0.1, 0.02).unwrap();
        let model = create("test".into(), rig, true, Clothing::new()).unwrap();
        let before = model.model.to_clm_bytes().unwrap();
        let store = MemoryStore::new();
        Project::create(&store, &Contents::from(model)).unwrap();
        let (mut project, mut contents) = Project::open(&store).unwrap();
        let held = contents.models.values_mut().next().unwrap();
        let settings = Settings {
            hair_swing: HairSwing::Calmer,
            ..Settings::default()
        };
        apply(held, &store, settings).unwrap();
        assert!(held.model.to_clm_bytes().unwrap() != before);
        project.save(&store, &contents).unwrap();
        let (_, mut contents) = Project::open(&store).unwrap();
        let held = contents.models.values_mut().next().unwrap();
        assert_eq!(read(held, &store).unwrap().unwrap().active, settings);
        apply(held, &store, Settings::default()).unwrap();
        assert!(held.model.to_clm_bytes().unwrap() == before);
        let previous = held.files.clone();
        held.model = Model::new();
        assert!(apply(held, &store, settings).is_err());
        assert_eq!(held.files, previous);
        assert_eq!(held.model.node_count(), 1);
    }

    #[test]
    fn clothing_swaps_only_the_unchanged_receiver() {
        let mut file = head().unwrap().to_clm_file().unwrap();
        let cleaned = Rgba8::new(24, 24, [90, 60, 40, 255]);
        let drawn = Rgba8::new(24, 24, [80, 50, 30, 255]);
        let expected = compact::png(&drawn).unwrap();
        file.textures[0].data = compact::png(&cleaned).unwrap();
        let clothing = Clothing::from([("face".to_owned(), (drawn, cleaned))]);
        let store = MemoryStore::new();
        let mut held = create(
            "test".into(),
            Model::from_clm_file(&file).unwrap(),
            false,
            clothing.clone(),
        )
        .unwrap();
        let before = held.model.to_clm_bytes().unwrap();
        let settings = Settings {
            clothing_shading: ClothingShading::Drawn,
            ..Settings::default()
        };
        apply(&mut held, &store, settings).unwrap();
        assert_eq!(held.model.to_clm_file().unwrap().textures[0].data, expected);
        apply(&mut held, &store, Settings::default()).unwrap();
        assert!(held.model.to_clm_bytes().unwrap() == before);
        file.textures[0].data = compact::png(&Rgba8::new(24, 24, [1, 2, 3, 255])).unwrap();
        let mut changed = create(
            "test".into(),
            Model::from_clm_file(&file).unwrap(),
            false,
            clothing,
        )
        .unwrap();
        assert!(apply(&mut changed, &store, settings).is_err());
    }
}
