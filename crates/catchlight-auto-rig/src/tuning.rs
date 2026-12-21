//! Bake the rig-specific fits into ordinary project controls.
use std::collections::HashMap;

use catchlight_core::{Model, ModelNodeKind, TexId};
use catchlight_project::tuning::{
    self, Axis, Control, ModelPatch, Property, Sample, Target, TuningDefinition,
};
use catchlight_project::{BlobHash, Files, ProjectModel};

use crate::error::{Result, RigError};
use crate::grid::Rgba8;
use crate::ops::{par, pil};
use crate::repair::Clothing;
use crate::rig::sway_map::Maps;
use crate::rig::{arm_front, compact, motion_fit, mouth_follow};
use crate::rigmeasure::hair_parts;
use crate::standard;

fn clothes(model: &Model, clothing: Clothing) -> Result<Option<TuningDefinition>> {
    let mut targets = Vec::new();
    for (piece, (drawn, cleaned)) in clothing {
        if drawn.alpha() != cleaned.alpha() {
            continue;
        }
        let names = std::iter::once(piece.clone()).chain(arm_front::copies(&piece));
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
            let Some(drawn) = cut_like(&texture.data, &cleaned, &drawn)? else {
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

type Preset = (&'static str, Model);

fn hair_models(base: &Model, maps: &Maps) -> Result<(Model, Vec<Preset>)> {
    use crate::rig::fits::HairFit;
    use motion_fit::{DEFAULT_AMPLITUDE, DEFAULT_DAMPING};

    let build = |fit: &HairFit<'_>, scale| -> Result<Model> {
        let mut model = fit.at(scale * DEFAULT_AMPLITUDE)?;
        standard::author(&mut model)?;
        standard::move_to_controls(&mut model)?;
        Ok(model)
    };
    let (damping, swings) = par::join(
        || {
            par::map(
                &[("looser", 0.7), ("calmer", 1.6)],
                |&(name, scale)| -> Result<Preset> {
                    let fit = HairFit::new(base, DEFAULT_AMPLITUDE, DEFAULT_DAMPING * scale, maps)?;
                    Ok((name, build(&fit, 1.)?))
                },
            )
        },
        || -> Result<_> {
            let fit = HairFit::new(base, DEFAULT_AMPLITUDE, DEFAULT_DAMPING, maps)?;
            let (model, presets) = par::join(
                || build(&fit, 1.),
                || {
                    par::map(&[("subtler", 0.6), ("livelier", 1.5)], |&(name, scale)| {
                        build(&fit, scale).map(|model| (name, model))
                    })
                },
            );
            Ok((model?, presets))
        },
    );
    let (model, amplitudes) = swings?;
    let presets = damping
        .into_iter()
        .chain(amplitudes)
        .filter_map(keep_preset)
        .collect();
    Ok((model, presets))
}

fn keep_preset<T>(fit: Result<T>) -> Option<T> {
    match fit {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!("omitting a hair preset: {error}");
            None
        }
    }
}

fn hair_choices(model: &Model, presets: Vec<Preset>) -> Result<Option<TuningDefinition>> {
    let parts = hair_parts(model);
    if parts.is_empty() {
        return Ok(None);
    }
    let (before, trials) = par::join(
        || motion_fit::all_folds(model, &parts),
        || {
            par::map(&presets, |(_, candidate)| {
                motion_fit::all_folds(candidate, &parts)
            })
        },
    );
    let before = before?;
    let fits = presets
        .into_iter()
        .zip(trials)
        .map(|((name, candidate), trial)| {
            for (part, folds) in trial? {
                let old = before
                    .get(&part)
                    .ok_or_else(|| RigError::Rig(format!("no reference folds for {part}")))?;
                if folds.flipped > old.flipped || folds.squeezed > old.squeezed {
                    return Err(RigError::Rig(format!("{name} worsens folds in {part}")));
                }
            }
            Ok((name, changes(model, &candidate)?))
        });
    let mut options = vec!["as-built".to_owned()];
    let mut patches = vec![ModelPatch::default()];
    for (name, patch) in fits.filter_map(keep_preset) {
        if !patch.writes.is_empty() {
            options.push(name.into());
            patches.push(patch);
        }
    }
    if options.len() == 1 {
        return Ok(None);
    }
    Ok(Some(TuningDefinition {
        id: "hair-swing".into(),
        name: "Hair swing".into(),
        description: "Choose a fitted hair response.".into(),
        control: Control::Choice {
            options,
            default: "as-built".into(),
        },
        targets: samples(model, patches)?,
    }))
}

fn mouth(model: &Model) -> Result<Option<TuningDefinition>> {
    let Some(range) = mouth_follow::lead_range(model)? else {
        return Ok(None);
    };
    let mut keys = vec![range.min, range.default, range.max];
    keys.dedup();
    let mut patches = Vec::new();
    for &lead in &keys {
        patches.push(if lead == range.default {
            ModelPatch::default()
        } else {
            changes(model, &mouth_follow::with_lead(model, lead)?)?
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

pub fn create(
    name: String,
    base: Model,
    tune_hair: bool,
    maps: &Maps,
    flow: crate::rig::hair_flow::HairFlow,
    clothing: Clothing,
) -> Result<ProjectModel> {
    let (mut model, mut presets) = if tune_hair && !hair_parts(&base).is_empty() {
        let mut timing = crate::Timings::start();
        let models = hair_models(&base, maps)?;
        timing.stage("hair fit and presets");
        models
    } else {
        let mut model = crate::pipeline::assemble(base, tune_hair, maps)?;
        standard::move_to_controls(&mut model)?;
        (model, Vec::new())
    };
    let mut timing = crate::Timings::start();
    flow.fit(&mut model, presets.iter_mut().map(|(_, m)| m))?;
    timing.stage("hair mesh fitting");
    crate::rig::coverage::grids(&mut model, presets.iter_mut().map(|(_, m)| m))?;
    timing.stage("fitted grid compaction");
    let mut definitions = Vec::new();
    if !presets.is_empty() {
        definitions.extend(hair_choices(&model, presets)?);
        timing.stage("hair preset checks");
    }
    definitions.extend(mouth(&model)?);
    definitions.extend(clothes(&model, clothing)?);
    let mut held = ProjectModel {
        name,
        model,
        files: Files::default(),
    };
    let generator =
        serde_json::json!({"name":env!("CARGO_PKG_NAME"),"version":env!("CARGO_PKG_VERSION")});
    tuning::install(&mut held, definitions, generator)?;
    timing.stage("remaining project tuning");
    Ok(held)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::fixture::{hair, head};
    use catchlight_project::{Contents, MemoryStore, Project};
    use std::collections::BTreeMap;

    #[test]
    fn shared_hair_calibration_matches_independent_fits() {
        let base = hair(0.1, 0.02).unwrap();
        let maps = Maps::default();
        let (model, presets) = hair_models(&base, &maps).unwrap();
        let mut expected = crate::pipeline::assemble(base.clone(), true, &maps).unwrap();
        standard::move_to_controls(&mut expected).unwrap();
        assert_eq!(
            model.to_clm_bytes().unwrap(),
            expected.to_clm_bytes().unwrap()
        );

        let settings = [
            ("looser", 1., 0.7),
            ("calmer", 1., 1.6),
            ("subtler", 0.6, 1.),
            ("livelier", 1.5, 1.),
        ];
        assert_eq!(presets.len(), settings.len());
        for ((name, model), (wanted, amplitude, damping)) in presets.into_iter().zip(settings) {
            assert_eq!(name, wanted);
            let mut expected = base.clone();
            crate::rig::fits::fit_hair_with(
                &mut expected,
                amplitude * motion_fit::DEFAULT_AMPLITUDE,
                damping * motion_fit::DEFAULT_DAMPING,
                &maps,
            )
            .unwrap();
            standard::author(&mut expected).unwrap();
            standard::move_to_controls(&mut expected).unwrap();
            assert_eq!(
                model.to_clm_bytes().unwrap(),
                expected.to_clm_bytes().unwrap()
            );
        }
    }

    #[test]
    fn tuning_survives_saving_and_resets_to_the_same_export() {
        let rig = hair(0.1, 0.02).unwrap();
        let model = create(
            "test".into(),
            rig,
            true,
            &Maps::default(),
            Default::default(),
            Clothing::new(),
        )
        .unwrap();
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
        let mut held = create(
            "test".into(),
            Model::from_clm_file(&file).unwrap(),
            false,
            &Maps::default(),
            Default::default(),
            clothing.clone(),
        )
        .unwrap();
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
        let mut changed = create(
            "test".into(),
            Model::from_clm_file(&file).unwrap(),
            false,
            &Maps::default(),
            Default::default(),
            clothing,
        )
        .unwrap();
        assert!(tuning::apply(&mut changed, &store, settings).is_err());
    }
}
