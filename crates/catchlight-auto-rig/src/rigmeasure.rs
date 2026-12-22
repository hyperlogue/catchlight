use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;
use std::sync::{Arc, OnceLock};

use catchlight_core::formats::clm::ClmIndices;
use catchlight_core::geometry::{EvaluatedGeometry, EvaluatedMesh};
use catchlight_core::{
    Model, ModelBinding, ModelNodeKind, MotionResponse, NodeId, ParamId, Pose, Puppet,
};
use glam::{DVec2, Vec2};

use crate::error::{Result, RigError};
use crate::grid::Grid;
use crate::ops::math::smoothstep;
use crate::ops::pil;
use crate::rig::parts::PartMesh;

const HAIR_SQUEEZE: f64 = 0.2;

pub type Geometry = BTreeMap<NodeId, Vec<DVec2>>;

fn finite(mesh: &EvaluatedMesh<'_>) -> Result<Vec<DVec2>> {
    let world: Vec<DVec2> = mesh
        .vertices()
        .map(|vertex| vertex.world.truncate().as_dvec2())
        .collect();
    if world.iter().all(|p| p.is_finite()) {
        Ok(world)
    } else {
        Err(RigError::Rig(format!("{} moves out of range", mesh.node())))
    }
}

pub fn geometry<'a>(
    model: &Model,
    pose: &[(&ParamId, f64)],
    nodes: impl IntoIterator<Item = &'a NodeId>,
) -> Result<Geometry> {
    let mut puppet = Puppet::new(model);
    puppet.set_motion_responses_enabled(false);
    for &(param, value) in pose {
        puppet.set_param_value(param, value as f32);
    }
    puppet.tick(model, 0.0);
    posed_geometry(model, &puppet, nodes)
}

fn posed_geometry<'a>(
    model: &Model,
    puppet: &Puppet,
    nodes: impl IntoIterator<Item = &'a NodeId>,
) -> Result<Geometry> {
    let evaluated = EvaluatedGeometry::new(model, puppet)?;
    let mut out = Geometry::new();
    for node in nodes {
        let world = finite(&evaluated.mesh(node)?)?;
        if world.is_empty() {
            return Err(RigError::Rig(format!("{node} has no mesh")));
        }
        out.insert(node.clone(), world);
    }
    Ok(out)
}

pub fn mesh(model: &Model, node: &NodeId) -> Result<PartMesh> {
    let mesh = model.node_mesh(node);
    let mesh = mesh.ok_or_else(|| RigError::Rig(format!("{node} has no mesh")))?;
    let points = |flat: &[f32]| {
        let pairs = flat.as_chunks::<2>().0.iter();
        pairs.map(|&pair| Vec2::from(pair).as_dvec2()).collect()
    };
    let indices: Vec<usize> = match &mesh.indices {
        ClmIndices::U16(indices) => indices.iter().copied().map(usize::from).collect(),
        ClmIndices::U32(indices) => indices.iter().map(|&i| i as usize).collect(),
    };
    Ok(PartMesh {
        verts: points(&mesh.verts),
        uvs: points(&mesh.uvs),
        tris: indices.as_chunks().0.to_vec(),
    })
}

pub fn textured(model: &Model, part: &NodeId) -> Result<(PartMesh, Grid<u8>)> {
    let albedo = match model.node(part).map(|node| &node.kind) {
        Some(ModelNodeKind::Part(part)) => part.albedo(),
        _ => None,
    };
    let texture = albedo.and_then(|albedo| model.texture(albedo));
    let mesh = mesh(model, part)?;
    match texture {
        Some(texture) if mesh.uvs.len() == mesh.verts.len() => {
            Ok((mesh, pil::decode_rgba(&texture.data)?.alpha()))
        }
        _ => Err(RigError::Rig(format!("{part} has no texture"))),
    }
}

const HAIR_BURSTS: [(&str, f64, f64, f64, f64); 4] = [
    ("head_yaw", 0.2, 1.5, 2.0, 30.0),
    ("head_roll", 2.4, 1.6, 2.0, 30.0),
    ("head_pitch", 4.8, 1.3, 2.0, 30.0),
    ("hair_root_z", 3.8, 1.3, 2.0, 1.0),
];
const HAIR_BURST_SECONDS: f64 = 6.8;
const HAIR_BURST_HZ: f64 = 48.0;
const HAIR_BURST_EVERY: usize = 2;

#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub length: usize,
    pub lanes: Vec<(ParamId, Vec<f32>)>,
}

fn find<'a>(model: &'a Model, param: &str) -> Option<&'a ParamId> {
    model.param_ids().iter().find(|id| id.as_str() == param)
}

fn rounded(value: f64, unit: f64) -> f32 {
    ((value * unit).round_ties_even() / unit) as f32
}

fn clip<'a>(
    model: &Model,
    length: usize,
    lanes: impl IntoIterator<Item = (&'a str, Vec<f32>)>,
) -> Clip {
    let lane = |(param, keys)| Some((find(model, param)?.clone(), keys));
    Clip {
        length,
        lanes: lanes.into_iter().filter_map(lane).collect(),
    }
}

#[must_use]
pub fn hair_burst(model: &Model) -> Clip {
    let length = (HAIR_BURST_SECONDS * HAIR_BURST_HZ).round_ties_even() as usize + 1;
    let lanes = HAIR_BURSTS.map(|(param, start, seconds, swings, limit)| {
        let key = |frame| {
            let u = (frame as f64 / HAIR_BURST_HZ - start) / seconds;
            let value = if 0.0 < u && u < 1.0 {
                1.171 * (2.0 * PI * swings * u).sin() * (PI * u).sin().powi(2)
            } else {
                0.0
            };
            rounded(limit * value.clamp(-1.0, 1.0), 1e3)
        };
        (param, (0..length).map(key).collect())
    });
    clip(model, length, lanes)
}

const RELEASE_PARAMS: [&str; 4] = ["head_yaw", "head_pitch", "head_roll", "body_pitch"];
const RELEASE_POSES: [(f64, [f64; 4]); 16] = [
    (0.0, [0.0, 0.0, 0.0, 0.0]),
    (0.12, [0.0, 0.0, 0.0, 0.0]),
    (0.44, [11.0, 3.0, 3.0, 0.0]),
    (0.70, [11.0, 3.0, 3.0, 0.0]),
    (1.02, [-10.0, -3.0, -3.0, 0.0]),
    (1.28, [-6.0, 8.0, -1.0, 0.6]),
    (1.59, [4.0, -4.0, 2.0, -0.3]),
    (1.94, [0.0, 0.0, 0.0, 0.0]),
    (2.25, [0.0, 0.0, 0.0, 0.0]),
    (2.53, [28.0, 3.0, 13.0, 0.4]),
    (2.78, [28.0, 3.0, 13.0, 0.4]),
    (3.10, [-28.0, -8.0, -15.0, -1.0]),
    (3.38, [-15.0, 21.0, -3.0, 2.0]),
    (3.63, [12.0, -16.0, 7.0, -1.7]),
    (3.92, [0.0, 0.0, 0.0, 0.0]),
    (12.0, [0.0, 0.0, 0.0, 0.0]),
];

fn eased(keys: &[(f64, f64)], length: usize, segment: impl Fn(f64) -> usize) -> Vec<f32> {
    let key = |frame| {
        let t = frame as f64 / HAIR_BURST_HZ;
        let at = segment(t).saturating_sub(1).min(keys.len() - 2);
        let ((start, a), (end, b)) = (keys[at], keys[at + 1]);
        let u = (t - start) / (end - start);
        rounded(a + smoothstep(u) * (b - a), 1e5)
    };
    (0..length).map(key).collect()
}

#[must_use]
pub fn hair_release(model: &Model) -> Clip {
    let length = 12 * HAIR_BURST_HZ as usize + 1;
    let lanes = RELEASE_PARAMS.into_iter().enumerate().map(|(axis, param)| {
        let keys = RELEASE_POSES.map(|(at, pose)| (at, pose[axis]));
        let before = |t: f64| keys.partition_point(|key| key.0 < t);
        (param, eased(&keys, length, before))
    });
    clip(model, length, lanes)
}

const HAIR_SWING: [(&str, &[(f64, f64)]); 3] = [
    (
        "head_yaw",
        &[
            (0.5, 0.0),
            (0.75, 22.0),
            (0.9, 22.0),
            (1.25, -22.0),
            (1.8, -22.0),
            (2.1, 0.0),
        ],
    ),
    ("head_pitch", &[(2.7, 0.0), (2.9, -14.0), (3.1, 0.0)]),
    (
        "head_roll",
        &[(3.6, 0.0), (3.9, 12.0), (4.3, 12.0), (4.6, 0.0)],
    ),
];
const HAIR_SWING_SECONDS: f64 = 5.6;

#[must_use]
pub fn hair_swing(model: &Model) -> Clip {
    let length = (HAIR_SWING_SECONDS * HAIR_BURST_HZ).round_ties_even() as usize + 1;
    let lanes = HAIR_SWING.iter().filter_map(|&(param, swing)| {
        let range = model.param(find(model, param)?)?;
        let (low, high) = (0.9 * f64::from(range.min), 0.9 * f64::from(range.max));
        let ends = [(0.0, 0.0), (HAIR_SWING_SECONDS, 0.0)];
        let mut keys = vec![ends[0]];
        keys.extend_from_slice(swing);
        keys.push(ends[1]);
        for key in &mut keys {
            key.1 = key.1.max(low).min(high);
        }
        let reached = |t: f64| keys.partition_point(|key| key.0 <= t);
        Some((param, eased(&keys, length, reached)))
    });
    clip(model, length, lanes)
}

fn sample(keys: &[f32], frame: f32) -> f32 {
    let last = keys.len() - 1;
    if frame <= 0.0 {
        return keys[0];
    }
    if frame >= last as f32 {
        return keys[last];
    }
    let next = frame.ceil();
    let (a, b) = (keys[next as usize - 1], keys[next as usize]);
    a + (b - a) * (frame - (next - 1.0))
}

pub fn play(
    model: &Model,
    clip: &Clip,
    mut observe: impl FnMut(usize, &Puppet) -> Result<()>,
) -> Result<()> {
    play_beside(
        model,
        clip,
        [Puppet::new(model)],
        Measurement::Geometry { every: 1 },
        |index, [puppet]| observe(index, puppet),
    )
}

enum Measurement {
    Parameters,
    Geometry { every: usize },
}

/// Steps every puppet through `clip` in lockstep. A param the first puppet's
/// responses drive is left alone in all of them.
fn play_beside<const N: usize>(
    model: &Model,
    clip: &Clip,
    mut puppets: [Puppet; N],
    measurement: Measurement,
    mut observe: impl FnMut(usize, &[Puppet; N]) -> Result<()>,
) -> Result<()> {
    let step = (1.0 / HAIR_BURST_HZ) as f32;
    for puppet in &mut puppets {
        puppet.apply_pose(&Pose::new());
        for (param, keys) in &clip.lanes {
            puppet.set_param_value(param, keys[0]);
        }
    }
    let mut time = 0.0_f32;
    for index in 0..clip.length {
        if index > 0 {
            time += step;
            let frame = (time / step).min((clip.length - 1) as f32);
            for (param, keys) in &clip.lanes {
                if !puppets[0].is_driven(param) {
                    let value = sample(keys, frame);
                    for puppet in &mut puppets {
                        puppet.set_param_value(param, value);
                    }
                }
            }
        }
        let dt = if index == 0 { 0.0 } else { step };
        let geometry = match measurement {
            Measurement::Parameters => false,
            Measurement::Geometry { every } => index.is_multiple_of(every),
        };
        for puppet in &mut puppets {
            if geometry {
                puppet.tick(model, dt);
            } else {
                puppet.tick_responses(model, dt);
            }
        }
        if geometry || matches!(measurement, Measurement::Parameters) {
            observe(index, &puppets)?;
        }
    }
    Ok(())
}

pub(crate) fn swing_geometry<'a>(
    model: &Model,
    nodes: impl Iterator<Item = &'a NodeId> + Clone,
) -> Result<Vec<Geometry>> {
    let mut frames = Vec::new();
    // The long tail of the release clip measures settling. Sample
    // through the first swing back after the last key.
    let mut release = hair_release(model);
    release.length = (5. * HAIR_BURST_HZ) as usize;
    for (clip, every) in [
        (hair_burst(model), 8),
        (hair_swing(model), 16),
        (release, 8),
    ] {
        play_beside(
            model,
            &clip,
            [measuring(model, nodes.clone())],
            Measurement::Geometry { every },
            |_, [p]| {
                frames.push(posed_geometry(model, p, nodes.clone())?);
                Ok(())
            },
        )?;
    }
    Ok(frames)
}

pub fn hair_trace(model: &Model, params: &[ParamId]) -> Result<Vec<Vec<f64>>> {
    let mut trace = vec![Vec::new(); params.len()];
    play_beside(
        model,
        &hair_swing(model),
        [Puppet::new(model)],
        Measurement::Parameters,
        |_, [puppet]| {
            for (param, values) in params.iter().zip(&mut trace) {
                let default = model.param(param).map(|param| param.default);
                let value = puppet.param_value(param).or(default);
                let value = value.filter(|value| value.is_finite());
                let value = value.ok_or_else(|| RigError::Rig(format!("{param} has no value")))?;
                values.push(f64::from(value));
            }
            Ok(())
        },
    )?;
    Ok(trace)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Folds {
    pub flipped: usize,
    pub squeezed: usize,
    pub frames_flipped: usize,
}

pub type FoldRows = BTreeMap<NodeId, Folds>;

fn areas(mesh: &EvaluatedMesh<'_>) -> Result<Vec<f64>> {
    let world = finite(mesh)?;
    let area = |(_, triangle): (usize, [u32; 3])| {
        let [a, b, c] = triangle.map(|i| world[i as usize]);
        (b - a).perp_dot(c - a)
    };
    Ok(mesh.triangles().map(area).collect())
}

struct SpringFold {
    flipped: bool,
    squeezed: bool,
}

/// Judges one triangle by its area with springs (`posed`) and without
/// (`pose`), both over its rest area. The springs squeeze it when they leave
/// it under [`HAIR_SQUEEZE`] of the area the pose leaves; a triangle the pose
/// alone squeezes that far is not judged.
fn spring_fold(posed: f64, pose: f64) -> Option<SpringFold> {
    (pose >= HAIR_SQUEEZE).then_some(SpringFold {
        flipped: posed <= 0.0,
        squeezed: posed < HAIR_SQUEEZE * pose,
    })
}

/// Counts the triangles motion responses fold, against the same clip played
/// with responses off.
pub fn hair_folds(model: &Model, parts: &BTreeSet<NodeId>, release: bool) -> Result<FoldRows> {
    inspect_hair_folds(model, parts, release, |_, _| {})
}

// Evaluate the same dependency closure as playback with only the measured
// branches visible. Keep welded endpoints enabled even outside that closure.
pub(crate) fn measuring<'a>(model: &Model, parts: impl IntoIterator<Item = &'a NodeId>) -> Puppet {
    let mut puppet = Puppet::new(model);
    let mut keep = BTreeSet::new();
    for id in parts {
        let mut node = Some(id);
        while let Some(at) = node {
            if !keep.insert(at) {
                break;
            }
            node = model.node(at).and_then(|n| n.parent());
        }
    }
    for weld in model.welds() {
        keep.extend([weld.a(), weld.b()]);
    }
    // Overrides also change the enabled flag read by the response solver.
    let disabled = model
        .node_ids()
        .filter(|id| {
            !keep.contains(id)
                && !matches!(
                    model.node(id).map(|n| &n.kind),
                    Some(ModelNodeKind::MotionResponse(_))
                )
        })
        .map(|id| (id.clone(), false))
        .collect();
    puppet.set_enabled_overrides(model, disabled);
    puppet
}

type Areas = Vec<Vec<f64>>;

pub(crate) struct FoldReference {
    parts: BTreeMap<NodeId, usize>,
    base: Areas,
    samples: Vec<Arc<Areas>>,
}

pub(crate) fn inspect_hair_folds(
    model: &Model,
    parts: &BTreeSet<NodeId>,
    release: bool,
    on_fold: impl FnMut(&NodeId, usize),
) -> Result<FoldRows> {
    measure_folds(model, parts, release, on_fold, None)
}

/// Record the pose without springs while running the first trial. Replays
/// must use the same meshes, clip inputs and bindings at zero response.
pub(crate) fn measure_folds(
    model: &Model,
    parts: &BTreeSet<NodeId>,
    release: bool,
    mut on_fold: impl FnMut(&NodeId, usize),
    cache: Option<&OnceLock<FoldReference>>,
) -> Result<FoldRows> {
    let springs = measuring(model, parts);
    let areas_at = |puppet: &Puppet| -> Result<Areas> {
        let frame = EvaluatedGeometry::new(model, puppet)?;
        parts.iter().map(|part| areas(&frame.mesh(part)?)).collect()
    };

    let clip = if release {
        hair_release(model)
    } else {
        hair_burst(model)
    };
    let measurement = Measurement::Geometry {
        every: HAIR_BURST_EVERY,
    };
    let saved = cache.and_then(OnceLock::get);
    let slots: Vec<_> = parts
        .iter()
        .enumerate()
        .map(|(i, part)| saved.map_or(i, |s| s.parts[part]))
        .collect();
    let mut rows = vec![Folds::default(); parts.len()];
    let mut assess = |springs: &Puppet, base: &Areas, reference: &Areas| -> Result<()> {
        let posed = EvaluatedGeometry::new(model, springs)?;
        for ((part, row), &slot) in parts.iter().zip(&mut rows).zip(&slots) {
            let (base, pose_only) = (&base[slot], &reference[slot]);
            let (mut flipped, mut squeezed) = (0, 0);
            let posed = areas(&posed.mesh(part)?)?;
            for (index, ((posed, &pose), &base)) in
                posed.into_iter().zip(pose_only).zip(base).enumerate()
            {
                if base.abs() <= 1e-6 {
                    continue;
                }
                if let Some(fold) = spring_fold(posed / base, pose / base) {
                    if fold.flipped || fold.squeezed {
                        on_fold(part, index);
                    }
                    flipped += usize::from(fold.flipped);
                    squeezed += usize::from(fold.squeezed);
                }
            }
            row.flipped = row.flipped.max(flipped);
            row.squeezed = row.squeezed.max(squeezed);
            row.frames_flipped += usize::from(flipped > 0);
        }
        Ok(())
    };
    if let Some(saved) = saved {
        play_beside(model, &clip, [springs], measurement, |index, [springs]| {
            assess(
                springs,
                &saved.base,
                &saved.samples[index / HAIR_BURST_EVERY],
            )
        })?;
        return Ok(parts.iter().cloned().zip(rows).collect());
    }

    let mut pose_only = springs.clone();
    pose_only.set_motion_responses_enabled(false);
    pose_only.tick(model, 0.0);
    let base = areas_at(&pose_only)?;
    // The release holds its final pose for eight seconds. Its springs
    // still move, but identical clip inputs leave the reference areas fixed.
    let mut last = Vec::new();
    let mut reference = Arc::new(Vec::new());
    // Bound extra memory for large custom meshes even if every pose differs.
    let frames = clip.length.div_ceil(HAIR_BURST_EVERY);
    let cache = cache.filter(|_| {
        base.iter().map(Vec::len).sum::<usize>()
            <= 32 * 1024 * 1024 / size_of::<f64>() / (frames + 1)
    });
    let mut samples = Vec::new();
    play_beside(
        model,
        &clip,
        [springs, pose_only],
        measurement,
        |_, [springs, pose_only]| {
            let values = || clip.lanes.iter().map(|(id, _)| pose_only.param_value(id));
            if reference.is_empty() || values().ne(last.iter().copied()) {
                reference = Arc::new(areas_at(pose_only)?);
                last.clear();
                last.extend(values());
            }
            if cache.is_some() {
                samples.push(Arc::clone(&reference));
            }
            assess(springs, &base, &reference)
        },
    )?;
    if let Some(cache) = cache {
        let parts = parts.iter().cloned().zip(0..).collect();
        let _ = cache.set(FoldReference {
            parts,
            base,
            samples,
        });
    }
    Ok(parts.iter().cloned().zip(rows).collect())
}

pub fn hair_responses(model: &Model) -> Vec<(NodeId, ParamId, MotionResponse)> {
    let response = |id: NodeId| match &model.node(&id)?.kind {
        ModelNodeKind::MotionResponse(response) => {
            let output = response.output_param.clone()?;
            crate::rig::layers::HairPiece::output(output.as_str())?;
            Some((id, output, response.clone()))
        }
        _ => None,
    };
    let nodes = model.nodes_in_order().into_iter();
    nodes.filter_map(response).collect()
}

#[must_use]
pub fn hair_parts(model: &Model) -> BTreeSet<NodeId> {
    let responses = hair_responses(model);
    let outputs: BTreeSet<&ParamId> = responses.iter().map(|(_, output, _)| output).collect();
    let driven = |binding: &&ModelBinding| binding.params().iter().any(|p| outputs.contains(p));
    let bound: BTreeSet<&NodeId> = model
        .bindings()
        .filter(driven)
        .map(ModelBinding::node)
        .collect();
    let moved = |id: &&NodeId| {
        let node = model.node(id);
        let mut above = node.filter(|node| matches!(node.kind, ModelNodeKind::Part(_)));
        while let Some(parent) = above.and_then(|node| node.parent()) {
            if bound.contains(parent) {
                return true;
            }
            above = model.node(parent);
        }
        false
    };
    model.node_ids().filter(moved).cloned().collect()
}

#[cfg(test)]
mod tests {
    use glam::dvec2;

    use super::*;
    use crate::rig::fixture::{bend, deform, hair, head, node, param};
    use crate::rig::layers::Rect;

    #[test]
    fn clips_move_only_the_params_a_model_has() {
        let mut model = head().unwrap();
        let [burst, release] = [hair_burst(&model), hair_release(&model)];
        assert_eq!((burst.length, burst.lanes.len()), (327, 4));
        assert_eq!((release.length, release.lanes.len()), (577, 4));
        let key = |clip: &Clip, lane: usize, frame: usize| clip.lanes[lane].1[frame];
        assert_eq!([key(&burst, 0, 0), key(&burst, 0, 326)], [0.0; 2]);
        assert_eq!([key(&release, 0, 30), key(&release, 1, 30)], [11.0, 3.0]);
        model.delete_param(&param("hair_root_z").unwrap()).unwrap();
        assert_eq!(hair_burst(&model).lanes.len(), 3);

        let yaw = param("head_yaw").unwrap();
        model.set_param_range(&yaw, -10.0, 10.0).unwrap();
        let swing = hair_swing(&model);
        assert_eq!((swing.length, swing.lanes.len()), (270, 3));
        assert_eq!([key(&swing, 0, 40), key(&swing, 0, 70)], [9.0, -9.0]);
    }

    #[test]
    fn keys_between_frames_are_mixed() {
        let keys = [0.0, 2.0, 6.0];
        let at = [-1.0, 0.5, 1.0, 1.5, 9.0].map(|frame| sample(&keys, frame));
        assert_eq!(at, [0.0, 1.0, 2.0, 4.0, 6.0]);
    }

    #[test]
    fn playing_a_clip_leaves_driven_params_to_their_responses() {
        let model = hair(0.1, 0.02).unwrap();
        let strand = param("front_hair_strand").unwrap();
        let yaw = param("head_yaw").unwrap();
        let clip = Clip {
            length: 20,
            lanes: vec![
                (yaw.clone(), vec![20.0; 20]),
                (strand.clone(), vec![0.75; 20]),
            ],
        };
        let mut frames = Vec::new();
        play(&model, &clip, |index, puppet| {
            assert_eq!(index, frames.len());
            assert_eq!(puppet.param_value(&yaw), Some(20.0));
            frames.push(puppet.param_value(&strand).unwrap());
            Ok(())
        })
        .unwrap();
        assert_eq!(frames.len(), 20);
        assert!(frames.iter().all(|&value| value != 0.75));

        let trace = hair_trace(&model, &[yaw, strand]).unwrap();
        assert_eq!([trace[0].len(), trace[1].len()], [270; 2]);
        assert!(trace[1].iter().any(|&value| value > 0.0));
    }

    #[test]
    fn skipping_geometry_preserves_springs_and_the_next_measured_mesh() {
        let model = hair(0.1, 0.02).unwrap();
        let yaw = param("head_yaw").unwrap();
        let strand = param("front_hair_strand").unwrap();
        let fringe = node("fringe").unwrap();
        let mut full = Puppet::new(&model);
        let mut sampled = Puppet::new(&model);
        let vertices = |puppet: &Puppet| {
            let frame = EvaluatedGeometry::new(&model, puppet).unwrap();
            finite(&frame.mesh(&fringe).unwrap()).unwrap()
        };
        for (i, value) in [0., 10., -15., 20., 0., 0., 0.].into_iter().enumerate() {
            let dt = if i == 0 { 0. } else { 1. / 48. };
            full.set_param_value(&yaw, value);
            sampled.set_param_value(&yaw, value);
            let motion = full.tick(&model, dt);
            if i % 2 == 0 {
                assert_eq!(motion, sampled.tick(&model, dt));
                assert_eq!(vertices(&full), vertices(&sampled));
            } else {
                assert_eq!(motion, sampled.tick_responses(&model, dt));
            }
            assert_eq!(full.param_value(&strand), sampled.param_value(&strand));
        }
    }

    fn rows(model: &Model, parts: &BTreeSet<NodeId>, release: bool) -> Vec<Folds> {
        hair_folds(model, parts, release)
            .unwrap()
            .into_values()
            .collect()
    }

    #[test]
    fn a_fold_the_pose_makes_alone_is_not_counted() {
        let mut model = head().unwrap();
        let face_id = node("face").unwrap();
        let face = BTreeSet::from([face_id.clone()]);
        let lean = deform("body_pitch", "face").unwrap();
        bend(&mut model, &lean, &[0.0, 0.5, 1.0], |x, p| {
            dvec2(-12.0 * (x as f64 - 1.0) * p.x, 0.0)
        })
        .unwrap();
        let pitch = param("body_pitch").unwrap();
        let leaned = geometry(&model, &[(&pitch, 2.0)], [&face_id]).unwrap();
        assert!(leaned[&face_id][1].x < leaned[&face_id][0].x);
        for release in [false, true] {
            assert_eq!(rows(&model, &face, release), [Folds::default()]);
        }
    }

    #[test]
    fn a_fold_a_spring_makes_on_a_clean_pose_is_counted() {
        let model = hair(1.4, 0.3).unwrap();
        let fringe = hair_parts(&model);
        let mut faces = BTreeSet::new();
        let rows = inspect_hair_folds(&model, &fringe, false, |part, face| {
            assert!(fringe.contains(part));
            faces.insert(face);
        })
        .unwrap();
        assert_eq!(faces, (0..72).collect());
        let row = rows.values().next().unwrap();
        assert_eq!((row.flipped, row.squeezed), (72, 72));
        assert!(row.frames_flipped > 0);
    }

    fn halved_by_turning(model: &mut Model) {
        let squeeze = deform("head_yaw", "mg-hair").unwrap();
        bend(model, &squeeze, &[0.0, 0.5, 1.0], |x, p| {
            dvec2(0.0, if x == 1 { 0.0 } else { -0.5 * p.y })
        })
        .unwrap();
    }

    #[test]
    fn springs_are_judged_against_the_area_the_pose_leaves() {
        let judged = |posed, pose| spring_fold(posed, pose).map(|f| (f.flipped, f.squeezed));
        assert_eq!(judged(0.11, 0.5), Some((false, false)));
        assert_eq!(judged(0.09, 0.5), Some((false, true)));
        assert_eq!(judged(0.19, 1.0), Some((false, true)));
        assert_eq!(judged(-0.1, 0.5), Some((true, true)));
        assert_eq!(judged(-1.0, 0.19), None);
        assert_eq!(judged(0.01, -0.5), None);

        let mut idle = hair(1.4, 0.0).unwrap();
        halved_by_turning(&mut idle);
        let fringe = hair_parts(&idle);
        assert_eq!(rows(&idle, &fringe, false), [Folds::default()]);

        let mut folding = hair(1.4, 0.3).unwrap();
        halved_by_turning(&mut folding);
        let row = rows(&folding, &fringe, false)[0];
        assert!(row.flipped > 0 && row.squeezed >= row.flipped, "{row:?}");
    }

    #[test]
    fn hair_is_whatever_hangs_below_a_driven_mesh() {
        let mut model = hair(0.1, 0.02).unwrap();
        let outputs: Vec<String> = hair_responses(&model)
            .into_iter()
            .map(|(_, output, _)| output.to_string())
            .collect();
        assert_eq!(outputs, ["front_hair_lift", "front_hair_strand"]);
        assert_eq!(
            hair_parts(&model),
            BTreeSet::from([node("fringe").unwrap()])
        );
        for output in outputs {
            model
                .delete_node(&node(&format!("motion/{output}")).unwrap())
                .unwrap();
        }
        assert!(hair_parts(&model).is_empty());
    }

    #[test]
    fn only_a_mesh_can_be_measured() {
        let mut model = head().unwrap();
        let [face, root] = [node("face").unwrap(), model.roots()[0].clone()];
        let rest = geometry(&model, &[], [&face]).unwrap();
        assert_eq!(Rect::of(&rest[&face]), Rect::new(-50.0, -60.0, 50.0, 60.0));
        assert_eq!(textured(&model, &face).unwrap().1.shape(), (24, 24));
        assert!(geometry(&model, &[], [&root]).is_err());
        assert!(mesh(&model, &root).is_err());
        model.set_part_albedo(&face, None).unwrap();
        assert!(textured(&model, &face).is_err());
    }
}
