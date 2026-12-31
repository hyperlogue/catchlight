//! Bake the rig-specific fits into ordinary project controls.
use std::collections::HashMap;

use catchlight_core::{Model, ModelNodeKind, ResponseSource, TexId};
use catchlight_project::tuning::{
    self, Axis, Control, ModelPatch, Property, Sample, Target, TuningDefinition,
};
use catchlight_project::{BlobHash, ProjectModel};

use crate::error::{Result, RigError};
use crate::grid::Rgba8;
use crate::ops::pil;
use crate::repair::Clothing;
use crate::rig::response::Trail;
use crate::rig::{arm_front, cloth, compact, mouth_lead};

fn clothes(model: &Model, clothing: &Clothing) -> Result<Option<TuningDefinition>> {
    let mut targets = Vec::new();
    for (piece, (drawn, cleaned)) in clothing {
        if drawn.alpha() != cleaned.alpha() {
            continue;
        }
        let names = std::iter::once(piece.clone()).chain(arm_front::copies(piece));
        for name in names {
            let Some(id) = model.node_ids().find(|id| {
                id.as_str() == name
                    && model
                        .node(id)
                        .is_some_and(|n| matches!(n.kind, ModelNodeKind::Part(_)))
            }) else {
                continue;
            };
            let property = Property::Texture(id.clone());
            let Ok(Sample::Texture(texture)) = property.capture(model) else {
                continue;
            };
            // A later repair or the body fit may have repainted this
            // receiver. A split arm draws it with a share of its alpha.
            let Some(drawn) = cut_like(&texture.data, cleaned, drawn)? else {
                continue;
            };
            let data = compact::png(&drawn)?;
            if data == texture.data {
                continue;
            }
            let original = catchlight_core::formats::clm::ClmTexture {
                id: TexId::new(format!("drawn/{}", BlobHash::of(&data)))
                    .map_err(|e| RigError::Rig(e.to_string()))?,
                data,
                ..texture
            };
            targets.push(Target {
                property,
                samples: vec![Sample::Texture(texture), Sample::Texture(original)],
            });
        }
    }
    Ok((!targets.is_empty()).then(|| TuningDefinition {
        id: "clothing-shading".into(),
        name: "Clothing shading".into(),
        description: "Switch the matched garments between repaired and drawn shading.".into(),
        control: Control::Choice {
            options: vec!["cleaned".into(), "drawn".into()],
            default: "cleaned".into(),
        },
        targets,
    }))
}

/// `drawn` with the alpha of the encoded texture `data`, when `data` is
/// `cleaned`'s paint under some of its alpha.
fn cut_like(data: &[u8], cleaned: &Rgba8, drawn: &Rgba8) -> Result<Option<Rgba8>> {
    if data == compact::png(cleaned)? {
        return Ok(Some(drawn.clone()));
    }
    let texture = pil::decode_rgba(data)?;
    if texture.shape() != cleaned.shape() {
        return Ok(None);
    }
    let pairs = || texture.data().iter().zip(cleaned.data());
    let cut =
        pairs().all(|(cut, whole)| cut[3] == 0 || (cut[..3] == whole[..3] && cut[3] <= whole[3]));
    if !cut {
        return Ok(None);
    }
    let mut out = drawn.clone();
    out.zip_apply(&texture, |pixel, cut| pixel[3] = cut[3]);
    Ok(Some(out))
}

fn changes(model: &Model, other: &Model) -> Result<ModelPatch> {
    let mut writes = Vec::new();
    let mut capture = |p: Property| -> Result<()> {
        let value = p.capture(other)?;
        if p.capture(model)? != value {
            writes.push((p, value));
        }
        Ok(())
    };
    for id in model.param_ids() {
        capture(Property::ParamRange(id.clone()))?;
    }
    for id in model.nodes_in_order() {
        if matches!(
            model.node(&id).map(|n| &n.kind),
            Some(ModelNodeKind::MotionResponse(_))
        ) {
            capture(Property::MotionResponse(id))?;
        }
    }
    for binding in model.bindings() {
        let Some(cells) = binding.values().deform_cells() else {
            continue;
        };
        if other
            .binding(binding.key())
            .is_some_and(|b| b.values() == binding.values())
        {
            continue;
        }
        for cell in cells {
            for axis in [Axis::X, Axis::Y] {
                capture(Property::Deform {
                    node: binding.node().clone(),
                    params: binding.params().iter().cloned().collect(),
                    cell: [cell.x, cell.y],
                    axis,
                })?;
            }
        }
    }
    let patch = ModelPatch { writes };
    let check = patch.applied_to(model)?;
    // A fallback fitter can build a different response tree. Never offer
    // a partial preset that cannot reproduce the validated fit.
    if check.to_clm_structure()? != other.to_clm_structure()? {
        return Err(RigError::Rig("the fit requires structural changes".into()));
    }
    Ok(patch)
}

fn samples(model: &Model, patches: Vec<ModelPatch>) -> Result<Vec<Target>> {
    let count = patches.len();
    let mut indices = HashMap::new();
    let mut targets = Vec::<Target>::new();
    for (index, patch) in patches.into_iter().enumerate() {
        for (property, value) in patch.writes {
            let slot = indices
                .entry(property.clone())
                .or_insert_with(|| targets.len());
            if *slot == targets.len() {
                let original = property.capture(model)?;
                targets.push(Target {
                    property,
                    samples: vec![original; count],
                });
            }
            targets[*slot].samples[index] = value;
        }
    }
    Ok(targets)
}

/// Every response of the rig but those of its cloth and those that trail behind a
/// param swings hair, so the choices scale all others.
fn hair(model: &Model) -> Result<Option<TuningDefinition>> {
    const CHOICES: [(&str, f32, f32); 5] = [
        ("as-built", 1.0, 1.0),
        ("looser", 1.0, 0.7),
        ("calmer", 1.0, 1.6),
        ("subtler", 0.6, 1.0),
        ("livelier", 1.25, 1.0),
    ];
    let mut patches = vec![ModelPatch::default(); CHOICES.len()];
    for id in model.nodes_in_order() {
        if cloth::is_spring(&id) {
            continue;
        }
        let Some(ModelNodeKind::MotionResponse(built)) = model.node(&id).map(|n| &n.kind) else {
            continue;
        };
        if Trail::is(built) {
            continue;
        }
        for (patch, (_, gain, damping)) in patches.iter_mut().zip(CHOICES).skip(1) {
            let mut response = built.clone();
            response.damping_ratio *= damping;
            for input in &mut response.inputs {
                if !matches!(input.source, ResponseSource::Parent) {
                    input.gain *= gain;
                }
            }
            let property = Property::MotionResponse(id.clone());
            patch
                .writes
                .push((property, Sample::MotionResponse(response)));
        }
    }
    let targets = samples(model, patches)?;
    Ok((!targets.is_empty()).then(|| TuningDefinition {
        id: "hair-swing".into(),
        name: "Hair swing".into(),
        description: "Choose how far the hair swings and how soon it settles.".into(),
        control: Control::Choice {
            options: CHOICES.map(|(name, ..)| name.into()).into(),
            default: "as-built".into(),
        },
        targets,
    }))
}

fn mouth(model: &Model) -> Result<Option<TuningDefinition>> {
    let Some(range) = mouth_lead::lead_range(model)? else {
        return Ok(None);
    };
    let mut keys = vec![range.min, range.default, range.max];
    keys.dedup();
    let mut patches = Vec::new();
    for &lead in &keys {
        patches.push(if lead == range.default {
            ModelPatch::default()
        } else {
            changes(model, &mouth_lead::with_lead(model, lead)?)?
        });
    }
    let targets = samples(model, patches)?;
    Ok((!targets.is_empty()).then(|| TuningDefinition {
        id: "mouth-lead".into(),
        name: "Mouth lead".into(),
        description: "Adjust the mouth’s travel relative to the eyes during a turn.".into(),
        control: Control::Slider {
            keys,
            default: range.default,
        },
        targets,
    }))
}

/// Adds the choices that the model of `held` offers.
pub fn add(held: &mut ProjectModel, clothing: &Clothing) -> Result<()> {
    let mut definitions = Vec::new();
    definitions.extend(hair(&held.model)?);
    definitions.extend(mouth(&held.model)?);
    definitions.extend(clothes(&held.model, clothing)?);
    let generator =
        serde_json::json!({"name":env!("CARGO_PKG_NAME"),"version":env!("CARGO_PKG_VERSION")});
    tuning::install(held, definitions, generator)?;
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::fixture::{add_param, hair, head, respond};
    use catchlight_core::{MotionResponse, NodeId, ParamId, ResponseInput};
    use catchlight_project::{Contents, Files, MemoryStore, Project};
    use std::collections::BTreeMap;

    pub fn tuned(model: Model, clothing: &Clothing) -> Result<ProjectModel> {
        let mut held = ProjectModel {
            name: "test".into(),
            model,
            files: Files::default(),
        };
        add(&mut held, clothing)?;
        Ok(held)
    }

    #[test]
    fn a_hair_swing_choice_scales_every_spring_but_not_what_it_takes_from_the_one_above() {
        let mut rig = hair(0.1, 0.02).unwrap();
        let spring = |rig: &Model, id: &str| {
            let id = NodeId::new(format!("motion/{id}")).unwrap();
            match rig.node(&id).map(|node| node.kind.clone()) {
                Some(ModelNodeKind::MotionResponse(response)) => response,
                _ => panic!("{id}"),
            }
        };
        add_param(&mut rig, "below", 1.0).unwrap();
        let below = respond(&mut rig, "motion/front_hair_lift", "below", 0.5).unwrap();
        let mut chained = spring(&rig, "below");
        let source = ResponseSource::Parent;
        chained.inputs.push(ResponseInput { source, gain: 1.0 });
        rig.set_motion_response(&below, chained).unwrap();
        let mut held = tuned(rig, &Clothing::new()).unwrap();
        let built = ["front_hair_lift", "below"].map(|id| spring(&held.model, id));
        for (choice, gain, damping) in [("calmer", 1.0, 1.6), ("livelier", 1.25, 1.0)] {
            let choice = tuning::TuningValue::Choice(choice.into());
            tuning::select(&mut held, &MemoryStore::new(), "hair-swing", choice).unwrap();
            let [lift, below] = ["front_hair_lift", "below"].map(|id| spring(&held.model, id));
            assert_eq!(lift.damping_ratio, built[0].damping_ratio * damping);
            assert_eq!(lift.inputs[0].gain, built[0].inputs[0].gain * gain);
            assert_eq!(below.inputs[0].gain, built[1].inputs[0].gain * gain);
            assert_eq!(below.inputs[1].gain, 1.0);
        }
    }

    #[test]
    fn a_hair_swing_choice_leaves_cloth_and_lids_as_they_are() {
        let mut rig = hair(0.1, 0.02).unwrap();
        for param in ["cloth_1_bend_1", "eye_left_open", "eye_left_open_lag"] {
            add_param(&mut rig, param, 1.0).unwrap();
        }
        let [cloth, lid] = ["cloth_1_bend_1", "eye_left_open_lag"]
            .map(|output| respond(&mut rig, "mg-hair", output, 0.5).unwrap());
        let param = ParamId::new("eye_left_open").unwrap();
        let source = ResponseSource::PoseParam { param };
        let trail = MotionResponse {
            inputs: vec![ResponseInput { source, gain: 1.0 }],
            output_param: Some(ParamId::new("eye_left_open_lag").unwrap()),
            ..MotionResponse::default()
        };
        rig.set_motion_response(&lid, trail).unwrap();
        let hair = NodeId::new("motion/front_hair_lift").unwrap();
        let mut held = tuned(rig, &Clothing::new()).unwrap();
        let spring =
            |rig: &Model, id: &NodeId| Property::MotionResponse(id.clone()).capture(rig).unwrap();
        let built = [&cloth, &lid, &hair].map(|id| spring(&held.model, id));
        for choice in ["looser", "calmer", "subtler", "livelier"] {
            let choice = tuning::TuningValue::Choice(choice.into());
            tuning::select(&mut held, &MemoryStore::new(), "hair-swing", choice).unwrap();
            assert_eq!(spring(&held.model, &cloth), built[0]);
            assert_eq!(spring(&held.model, &lid), built[1]);
            assert_ne!(spring(&held.model, &hair), built[2]);
        }
    }

    #[test]
    fn tuning_survives_saving_and_resets_to_the_same_export() {
        let rig = hair(0.1, 0.02).unwrap();
        let model = tuned(rig, &Clothing::new()).unwrap();
        let before = model.model.to_clm_bytes().unwrap();
        let store = MemoryStore::new();
        Project::create(&store, &Contents::from(model)).unwrap();
        let (mut project, mut contents) = Project::open(&store).unwrap();
        let held = contents.models.values_mut().next().unwrap();
        let settings = BTreeMap::from([(
            "hair-swing".to_owned(),
            tuning::TuningValue::Choice("calmer".into()),
        )]);
        tuning::apply(held, &store, settings.clone()).unwrap();
        assert!(held.model.to_clm_bytes().unwrap() != before);
        project.save(&store, &contents).unwrap();
        let (_, mut contents) = Project::open(&store).unwrap();
        let held = contents.models.values_mut().next().unwrap();
        assert_eq!(
            tuning::read(held, &store).unwrap().unwrap().selections,
            settings
        );
        tuning::apply(held, &store, BTreeMap::new()).unwrap();
        assert!(held.model.to_clm_bytes().unwrap() == before);
        let previous = held.files.clone();
        held.model = Model::new();
        assert!(tuning::apply(held, &store, settings).is_err());
        assert_eq!(held.files, previous);
        assert_eq!(held.model.node_count(), 1);
    }

    #[test]
    fn a_receiver_split_by_alpha_swaps_to_the_drawn_paint_under_the_same_alpha() {
        let cleaned = Rgba8::new(2, 2, [90, 60, 40, 255]);
        let drawn = Rgba8::new(2, 2, [80, 50, 30, 255]);
        let mut cut = cleaned.clone();
        cut[(0, 1)][3] = 0;
        cut[(1, 1)][3] = 100;
        let data = compact::png(&cut).unwrap();
        let swapped = cut_like(&data, &cleaned, &drawn).unwrap().unwrap();
        let alpha = |image: &Rgba8| image.data().iter().map(|p| p[3]).collect::<Vec<_>>();
        assert_eq!(alpha(&swapped), alpha(&cut));
        assert_eq!(swapped[(1, 1)][..3], drawn[(1, 1)][..3]);
        cut[(0, 0)][0] = 91;
        let repainted = compact::png(&cut).unwrap();
        assert!(cut_like(&repainted, &cleaned, &drawn).unwrap().is_none());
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
        let model = Model::from_clm_file(&file).unwrap();
        let mut held = tuned(model, &clothing).unwrap();
        let before = held.model.to_clm_bytes().unwrap();
        let settings = BTreeMap::from([(
            "clothing-shading".to_owned(),
            tuning::TuningValue::Choice("drawn".into()),
        )]);
        tuning::apply(&mut held, &store, settings.clone()).unwrap();
        assert_eq!(held.model.to_clm_file().unwrap().textures[0].data, expected);
        tuning::apply(&mut held, &store, BTreeMap::new()).unwrap();
        assert!(held.model.to_clm_bytes().unwrap() == before);
        file.textures[0].data = compact::png(&Rgba8::new(24, 24, [1, 2, 3, 255])).unwrap();
        let model = Model::from_clm_file(&file).unwrap();
        let mut changed = tuned(model, &clothing).unwrap();
        assert!(tuning::apply(&mut changed, &store, settings).is_err());
    }
}
