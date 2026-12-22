use std::collections::{BTreeMap, BTreeSet};

use catchlight_core::{
    BindingParams, Model, ModelBinding, ModelNodeKind, MotionResponse, NodeId, ParamId,
    ResponseSource,
};

use crate::error::{Result, RigError};
use crate::ops::par;
use crate::rigmeasure::{FoldRows, Folds, hair_folds, hair_responses, hair_trace};

pub const CALIBRATION_AMPLITUDE: f64 = 4.0;
pub const DEFAULT_AMPLITUDE: f64 = 2.5;
pub const DEFAULT_DAMPING: f64 = 1.0;

#[must_use]
pub const fn calibration_amplitude(requested: f64) -> f64 {
    CALIBRATION_AMPLITUDE.max(requested)
}

struct Painted {
    id: NodeId,
    output: ParamId,
    response: MotionResponse,
    paint: BTreeSet<NodeId>,
}

impl Painted {
    fn squeezed(&self, folds: &FoldRows) -> bool {
        let squeezed = |part| folds.get(part).is_some_and(|row: &Folds| row.squeezed > 0);
        self.paint.iter().any(squeezed)
    }

    fn is_driver(&self) -> bool {
        let parent = |source: &ResponseSource| matches!(source, ResponseSource::Parent);
        self.response.inputs.iter().any(|i| !parent(&i.source))
    }
}

fn painted_responses(model: &Model) -> Vec<Painted> {
    let mut moved: BTreeMap<NodeId, BTreeSet<NodeId>> = BTreeMap::new();
    for part in model.node_ids() {
        let kind = model.node(part).map(|node| &node.kind);
        if !matches!(kind, Some(ModelNodeKind::Part(_))) {
            continue;
        }
        let mut above = Some(part);
        while let Some(node) = above {
            moved.entry(node.clone()).or_default().insert(part.clone());
            above = model.node(node).and_then(|node| node.parent());
        }
    }
    let mut bound: BTreeMap<&ParamId, BTreeSet<NodeId>> = BTreeMap::new();
    for binding in model.bindings() {
        let (BindingParams::One(param), Some(_)) =
            (binding.params(), binding.values().deform_cells())
        else {
            continue;
        };
        let target = binding.node();
        let paint = moved.get(target).cloned();
        let paint = paint.unwrap_or_else(|| BTreeSet::from([target.clone()]));
        bound.entry(param).or_default().extend(paint);
    }
    let mut responses = Vec::new();
    for (id, output, response) in hair_responses(model) {
        let parent = model.node(&id).and_then(|node| node.parent());
        let inherited = || parent.and_then(|parent| moved.get(parent));
        let paint = bound.get(&output).or_else(inherited).cloned();
        let paint = paint.unwrap_or_default();
        moved.insert(id.clone(), paint.clone());
        responses.push(Painted {
            id,
            output,
            response,
            paint,
        });
    }
    responses
}

#[must_use]
pub fn any_squeezed(folds: &FoldRows) -> bool {
    folds.values().any(|row| row.squeezed > 0)
}

fn any_flipped(folds: &FoldRows) -> bool {
    folds.values().any(|row| row.flipped > 0)
}

fn improves(previous: &FoldRows, trial: &FoldRows) -> bool {
    let no_worse = |(part, old): (&NodeId, &Folds)| {
        let new = trial[part];
        new.flipped <= old.flipped
            && new.squeezed <= old.squeezed
            && new.frames_flipped <= old.frames_flipped
    };
    trial != previous && previous.iter().all(no_worse)
}

fn with_gains(response: &MotionResponse, gain: impl Fn(usize, f64) -> f64) -> MotionResponse {
    let mut scaled = response.clone();
    for (i, input) in scaled.inputs.iter_mut().enumerate() {
        if !matches!(input.source, ResponseSource::Parent) {
            input.gain = gain(i, f64::from(input.gain)) as f32;
        }
    }
    scaled
}

const TRIALS: [(Option<f64>, bool); 6] = [
    (Some(0.5), false),
    (Some(0.25), false),
    (Some(0.1), false),
    (Some(0.05), true),
    (Some(0.05), false),
    (None, false),
];

pub fn fit_compression(model: &mut Model, mut folds: FoldRows) -> Result<FoldRows> {
    let responses = painted_responses(model);
    let parts: BTreeSet<NodeId> = folds.keys().cloned().collect();
    let first = if any_flipped(&folds) {
        0
    } else {
        TRIALS.len() - 1
    };
    for &(fraction, depth_only) in &TRIALS[first..] {
        if fraction.is_none() && any_flipped(&folds) {
            continue;
        }
        let drives = |row: &&Painted| row.is_driver() && row.squeezed(&folds);
        let mut drivers: Vec<&Painted> = responses.iter().filter(drives).collect();
        if drivers.is_empty() {
            break;
        }
        if depth_only {
            drivers.retain(|row| row.output.as_str().ends_with("_z"));
            if drivers.is_empty() {
                continue;
            }
        }
        let mut candidate = model.clone();
        for row in drivers {
            let Some(ModelNodeKind::MotionResponse(current)) = model.node(&row.id).map(|n| &n.kind)
            else {
                continue;
            };
            let original = |i: usize| f64::from(row.response.inputs[i].gain);
            let scaled = with_gains(current, |i, gain| {
                fraction.map_or(0.8 * gain, |fraction| fraction * original(i))
            });
            candidate.set_motion_response(&row.id, scaled)?;
        }
        let trial = hair_folds(&candidate, &parts, false)?;
        if improves(&folds, &trial) {
            *model = candidate;
            folds = trial;
        }
    }
    Ok(folds)
}

pub fn scale_responses(model: &mut Model, amplitude: f64, damping: f64) -> Result<()> {
    for (id, _, response) in hair_responses(model) {
        let mut scaled = with_gains(&response, |_, gain| gain * amplitude);
        scaled.damping_ratio = (f64::from(response.damping_ratio) * damping) as f32;
        model.set_motion_response(&id, scaled)?;
    }
    Ok(())
}

pub fn scale_fitted(model: &mut Model, amplitude: f64) -> Result<()> {
    let original = model.clone();
    scale_responses(model, amplitude, 1.0)?;
    let outputs = hair_responses(model).into_iter().map(|row| row.1);
    scale_envelope(model, &original, &outputs.collect(), amplitude)
}

const DRIVE_TRAVEL: f64 = 0.92;
const MOST_RAISE: f64 = 2.0;
const STILL: f64 = 1e-3;
const UNBOUNDED: f64 = 20.0;

pub fn fit_drive(model: &mut Model) -> Result<BTreeMap<ParamId, f64>> {
    let responses = hair_responses(model);
    if responses.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut free = model.clone();
    let outputs: Vec<ParamId> = responses.iter().map(|row| row.1.clone()).collect();
    let mut ranges = Vec::new();
    for output in &outputs {
        let param = model.param(output);
        let param = param.ok_or_else(|| RigError::Rig(format!("unknown param {output}")))?;
        let (low, high) = (f64::from(param.min), f64::from(param.max));
        let (far_low, far_high) = (low * UNBOUNDED, high * UNBOUNDED);
        free.set_param_range(output, far_low as f32, far_high as f32)?;
        ranges.push((low, high));
    }
    let trace = hair_trace(&free, &outputs)?;
    let mut roots: BTreeMap<&NodeId, &ParamId> = BTreeMap::new();
    let mut travel: BTreeMap<&ParamId, f64> = BTreeMap::new();
    for (((id, output, _), (low, high)), values) in responses.iter().zip(ranges).zip(&trace) {
        let parent = model.node(id).and_then(|node| node.parent());
        let root = parent.and_then(|parent| roots.get(parent).copied());
        let root = root.unwrap_or(output);
        roots.insert(id, root);
        let most = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let least = values.iter().copied().fold(f64::INFINITY, f64::min);
        let above = if high > 0.0 { most / high } else { 0.0 };
        let below = if low < 0.0 { least / low } else { 0.0 };
        let busiest = travel.entry(root).or_insert(0.0);
        *busiest = busiest.max(above.max(below));
    }
    let gains: BTreeMap<&ParamId, f64> = travel
        .into_iter()
        .filter(|&(_, used)| used > STILL)
        .map(|(root, used)| (root, (DRIVE_TRAVEL / used).min(MOST_RAISE)))
        .filter(|&(_, gain)| gain != 1.0)
        .collect();
    for (id, _, response) in &responses {
        if let Some(gain) = gains.get(roots[id]) {
            model.set_motion_response(id, with_gains(response, |_, old| old * gain))?;
        }
    }
    let gains = gains
        .into_iter()
        .map(|(output, gain)| (output.clone(), gain));
    Ok(gains.collect())
}

pub fn scale_deform_binding(
    model: &mut Model,
    binding: &ModelBinding,
    scale: impl Fn(usize) -> f64,
) -> Result<()> {
    let (BindingParams::One(_), Some(cells)) = (binding.params(), binding.values().deform_cells())
    else {
        let param = binding.params().x();
        return Err(RigError::Rig(format!("{param} does more than bend hair")));
    };
    for cell in cells {
        let mut offsets = cell.value.clone();
        for (vertex, offset) in offsets.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *offset = offset.map(|v| (f64::from(v) * scale(vertex)) as f32);
        }
        model.set_deform_vertices(binding.key(), [cell.x, cell.y], offsets)?;
    }
    Ok(())
}

fn scale_envelope(
    model: &mut Model,
    original: &Model,
    affected: &BTreeSet<ParamId>,
    fraction: f64,
) -> Result<()> {
    let mut scaled = BTreeSet::new();
    for output in affected {
        let Some(param) = original.param(output) else {
            continue;
        };
        let [low, high] = [param.min, param.max].map(|v| (f64::from(v) * fraction) as f32);
        if low < high {
            model.set_param_range(output, low, high)?;
            scaled.insert(output);
        }
    }
    for binding in original.bindings() {
        if binding.params().iter().any(|param| scaled.contains(param)) {
            scale_deform_binding(model, binding, |_| fraction)?;
        }
    }
    Ok(())
}

#[must_use]
pub fn combined_folds(mut burst: FoldRows, release: &FoldRows) -> FoldRows {
    for (part, row) in &mut burst {
        let other = release[part];
        row.flipped = row.flipped.max(other.flipped);
        row.squeezed = row.squeezed.max(other.squeezed);
        row.frames_flipped += other.frames_flipped;
    }
    burst
}

pub fn all_folds(model: &Model, parts: &BTreeSet<NodeId>) -> Result<FoldRows> {
    let (burst, release) = par::join(
        || hair_folds(model, parts, false),
        || hair_folds(model, parts, true),
    );
    Ok(combined_folds(burst?, &release?))
}

const ENVELOPE: [f64; 11] = [0.8, 0.65, 0.5, 0.4, 0.3, 0.2, 0.12, 0.08, 0.04, 0.02, 0.01];

// A range change can also reach a clean lock through a weld, a shared
// deformer or a spring input. Reuse its result only when playback excludes
// every changed response from the clean locks' dependency closure.
fn trial_parts(
    model: &Model,
    folds: &FoldRows,
    responses: &[Painted],
    affected: &BTreeSet<ParamId>,
) -> BTreeSet<NodeId> {
    if folds.values().all(|row| row.squeezed != 0) {
        return folds.keys().cloned().collect();
    }
    let clean = folds
        .iter()
        .filter(|(_, row)| row.squeezed == 0)
        .map(|(id, _)| id);
    let probe = crate::rigmeasure::measuring(model, clean);
    if responses
        .iter()
        .any(|r| affected.contains(&r.output) && probe.response_trace(&r.id).is_some())
    {
        return folds.keys().cloned().collect();
    }
    folds
        .iter()
        .filter(|(_, row)| row.squeezed > 0)
        .map(|(id, _)| id.clone())
        .collect()
}

pub fn fit_envelope(model: &mut Model, folds: FoldRows, include_release: bool) -> Result<FoldRows> {
    fit_envelope_with(model, folds, |model, parts| {
        if include_release {
            all_folds(model, parts)
        } else {
            hair_folds(model, parts, false)
        }
    })
}

pub(super) fn fit_envelope_with(
    model: &mut Model,
    mut folds: FoldRows,
    measure: impl Fn(&Model, &BTreeSet<NodeId>) -> Result<FoldRows>,
) -> Result<FoldRows> {
    let original = model.clone();
    let responses = painted_responses(model);
    let mut previous = BTreeSet::new();
    let mut parts = BTreeSet::new();
    for fraction in ENVELOPE {
        let squeezed = responses.iter().filter(|row| row.squeezed(&folds));
        let affected: BTreeSet<ParamId> = squeezed.map(|row| row.output.clone()).collect();
        if affected.is_empty() {
            break;
        }
        let mut candidate = model.clone();
        scale_envelope(&mut candidate, &original, &affected, fraction)?;
        if affected != previous {
            parts = trial_parts(model, &folds, &responses, &affected);
            previous = affected;
        }
        let mut trial = measure(&candidate, &parts)?;
        for (id, folds) in &folds {
            trial.entry(id.clone()).or_insert(*folds);
        }
        if improves(&folds, &trial) {
            *model = candidate;
            folds = trial;
        }
    }
    Ok(folds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::fixture::{deform, hair, node, param};
    use crate::rigmeasure::hair_parts;

    #[test]
    fn a_shared_spring_keeps_both_locks_in_the_trial() -> Result<()> {
        use crate::rig::fixture::add_part;
        use crate::rig::layers::Rect;

        let mut model = hair(1.4, 0.3)?;
        let fringe = node("fringe")?;
        let other = node("other")?;
        let affected = BTreeSet::from([param("front_hair_strand")?]);
        let folds = FoldRows::from([
            (
                fringe.clone(),
                Folds {
                    squeezed: 1,
                    ..Folds::default()
                },
            ),
            (other.clone(), Folds::default()),
        ]);
        let root = model.roots()[0].clone();
        let mut independent = model.clone();
        let area = Rect::new(-20., 10., 20., 70.);
        for (rig, parent, expected) in [
            (&mut independent, root, BTreeSet::from([fringe.clone()])),
            (
                &mut model,
                node("mg-hair")?,
                BTreeSet::from([fringe, other]),
            ),
        ] {
            add_part(rig, "other", &parent, area)?;
            assert_eq!(
                trial_parts(rig, &folds, &painted_responses(rig), &affected),
                expected
            );
        }
        Ok(())
    }

    fn gain(model: &Model, output: &str) -> f32 {
        let rows = hair_responses(model);
        let row = rows.iter().find(|row| row.1.as_str() == output);
        row.map_or(f32::NAN, |row| row.2.inputs[0].gain)
    }

    fn tip(model: &Model, output: &str) -> f32 {
        let key = deform(output, "mg-hair").ok();
        let binding = key.and_then(|key| model.binding(&key));
        let cells = binding.and_then(|binding| binding.values().deform_cells());
        cells.map_or(f32::NAN, |cells| cells[2].value[cells[2].value.len() - 1])
    }

    #[test]
    fn a_trial_must_not_make_any_part_worse() {
        let rows = |flipped, squeezed| {
            let row = Folds {
                flipped,
                squeezed,
                frames_flipped: flipped,
            };
            FoldRows::from([(node("fringe").unwrap(), row)])
        };
        assert!(improves(&rows(2, 4), &rows(1, 4)));
        assert!(!improves(&rows(2, 4), &rows(2, 4)));
        assert!(!improves(&rows(2, 4), &rows(1, 5)));
        assert!(any_squeezed(&rows(0, 1)) && !any_flipped(&rows(0, 1)));
        let both = combined_folds(rows(2, 3), &rows(1, 4));
        let both = both.into_values().next().unwrap();
        assert_eq!(
            (both.flipped, both.squeezed, both.frames_flipped),
            (2, 4, 3)
        );
    }

    #[test]
    fn amplitude_scales_drivers_but_not_links() {
        let mut model = hair(0.1, 0.02).unwrap();
        let id = node("motion/front_hair_strand").unwrap();
        let mut response = hair_responses(&model)[1].2.clone();
        let mut inherited = response.inputs[0].clone();
        inherited.source = ResponseSource::Parent;
        response.inputs.push(inherited);
        let scaled = with_gains(&response, |_, gain| 4.0 * gain);
        assert_eq!([scaled.inputs[0].gain, scaled.inputs[1].gain], [0.08, 0.02]);

        scale_responses(&mut model, 2.0, 1.5).unwrap();
        assert_eq!(gain(&model, "front_hair_strand"), 0.04);
        assert_eq!(hair_responses(&model)[1].2.damping_ratio, 0.75);
        let before = tip(&model, "front_hair_strand");
        scale_fitted(&mut model, 0.5).unwrap();
        assert_eq!(gain(&model, "front_hair_strand"), 0.02);
        assert_eq!(tip(&model, "front_hair_strand"), 0.5 * before);
        let range = model.param(&param("front_hair_strand").unwrap()).unwrap();
        assert_eq!([range.min, range.max], [-0.5, 0.5]);
        assert!(model.node(&id).is_some());
    }

    #[test]
    fn folded_hair_is_driven_less() {
        let mut model = hair(1.4, 0.3).unwrap();
        let parts = hair_parts(&model);
        let folds = hair_folds(&model, &parts, false).unwrap();
        assert!(any_flipped(&folds));
        let fitted = fit_compression(&mut model, folds.clone()).unwrap();
        assert!(improves(&folds, &fitted));
        assert!(gain(&model, "front_hair_strand") < 0.3);
        assert_eq!(hair_folds(&model, &parts, false).unwrap(), fitted);
    }

    #[test]
    fn limits_shrink_from_where_the_fit_began() {
        for release in [false, true] {
            let mut model = hair(1.4, 1.0).unwrap();
            let before = tip(&model, "front_hair_strand");
            let parts = hair_parts(&model);
            let measure = |model: &Model| {
                if release {
                    all_folds(model, &parts)
                } else {
                    hair_folds(model, &parts, false)
                }
            };
            let folds = measure(&model).unwrap();
            assert!(any_squeezed(&folds));
            let fitted = fit_envelope(&mut model, folds, release).unwrap();
            assert!(!any_squeezed(&fitted));
            assert_eq!(measure(&model).unwrap(), fitted);
            let range = model.param(&param("front_hair_strand").unwrap()).unwrap();
            let rungs = ENVELOPE.map(|fraction| fraction as f32);
            assert!(rungs.contains(&range.max), "{}", range.max);
            assert_eq!(tip(&model, "front_hair_strand"), range.max * before);
        }
    }

    #[test]
    fn drives_are_scaled_to_reach_most_of_their_limit() {
        let strand = param("front_hair_strand").unwrap();
        let busiest = |model: &Model| {
            let trace = hair_trace(model, std::slice::from_ref(&strand)).unwrap();
            trace[0].iter().fold(0.0, |most: f64, v| most.max(v.abs()))
        };
        for (drive, capped) in [(1.0, None), (0.1, None), (0.02, Some(2.0))] {
            let mut model = hair(0.1, drive).unwrap();
            let before = busiest(&model);
            let gains = fit_drive(&mut model).unwrap();
            assert_eq!(gains.len(), 2);
            assert_eq!(
                gain(&model, "front_hair_strand"),
                drive * gains[&strand] as f32
            );
            let reached = capped.map_or(DRIVE_TRAVEL, |raise| raise * before);
            assert!((busiest(&model) - reached).abs() < 1e-4, "{drive}");
        }
        assert!(fit_drive(&mut hair(0.1, 1e-4).unwrap()).unwrap().is_empty());
    }
}
