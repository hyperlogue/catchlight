use catchlight_core::formats::clm::{ClmNode, ClmNodeKind, ClmSlot, ClmStructure, ClmTransform};
use catchlight_core::{
    ModelError, MotionResponse, NodeId, ParamId, ResponseInput, ResponseSource, SlotId,
};

use super::layers::{HairPiece, Stack};
use super::tree::{Model, Param, Sensor, param_id, to_world};
use crate::clm::NodeKind;
use crate::error::{Result, RigError};

pub const ROOT_Z: Param = Param::new("hair_root_z", -1.0, 1.0, 0.0);

#[must_use]
pub fn depth_param(bend: &Param, links: usize) -> Param {
    let limit = 0.12 / (links as f64).sqrt();
    Param {
        id: format!("{}_z", bend.id).into(),
        min: -limit,
        max: limit,
        default: 0.0,
    }
}

fn response(
    doc: &mut ClmStructure,
    parent: &NodeId,
    output: &Param,
    inputs: Vec<ResponseInput>,
    period: f64,
    damping: f64,
) -> Result<NodeId> {
    let id = NodeId::new(format!("motion/{}", output.id)).map_err(ModelError::from)?;
    doc.nodes.push(ClmNode {
        id: id.clone(),
        parent: Some(parent.clone()),
        name: output.id.to_string(),
        enabled: true,
        z_order: 0.0,
        transform: ClmTransform::default(),
        lock_to_root: false,
        kind: ClmNodeKind::MotionResponse(MotionResponse {
            inputs,
            period_s: period as f32,
            damping_ratio: damping as f32,
            output_param: Some(param_id(output)?),
        }),
    });
    Ok(id)
}

const fn input(source: ResponseSource, gain: f64) -> ResponseInput {
    ResponseInput {
        source,
        gain: gain as f32,
    }
}

fn pose_param(param: &str, gain: f64) -> Result<ResponseInput> {
    let param = ParamId::new(param).map_err(ModelError::from)?;
    Ok(input(ResponseSource::PoseParam { param }, gain))
}

pub fn install(doc: &mut ClmStructure, model: &Model, stack: &Stack, ppm: f64) -> Result<()> {
    for (parent, sensor) in &model.sensors {
        let (part, vertex) = nearest_hair(model, stack, sensor)
            .ok_or_else(|| RigError::Rig(format!("{} has no hair mesh to sample", sensor.name)))?;
        let slot = SlotId::new(format!("hair-root-{vertex}")).map_err(ModelError::from)?;
        if let ClmNodeKind::Part(part) = &mut doc.nodes[part].kind
            && part.slots.iter().all(|held| held.id != slot)
        {
            let vertex = Some(vertex as u32);
            let id = slot.clone();
            part.slots.push(ClmSlot { id, vertex });
        }
        let joints = &sensor.joints;
        let length: f64 = joints
            .windows(2)
            .map(|pair| pair[0].distance(pair[1]))
            .sum();
        let hang = joints[1] - joints[0];
        let angle = if sensor.lift {
            90.0
        } else {
            hang.x.atan2(hang.y).to_degrees()
        };
        let source = ResponseSource::PartSlot {
            part: doc.nodes[part].id.clone(),
            slot,
            angle_deg: angle as f32,
            reference_length: length as f32,
        };
        let parent = doc.nodes[*parent].id.clone();
        drive(doc, &parent, sensor, source, length / ppm)?;
    }
    Ok(())
}

pub(super) fn nearest_hair(
    model: &Model,
    stack: &Stack,
    sensor: &Sensor,
) -> Option<(usize, usize)> {
    let root = to_world(sensor.joints[0], stack.world);
    let mut best: Option<(f64, usize, usize)> = None;
    for (index, node) in model.nodes.iter().enumerate() {
        let named = stack.layers.iter().find(|layer| layer.name == node.name);
        let NodeKind::Part(part) = &node.kind else {
            continue;
        };
        if named.is_none_or(|layer| {
            layer.tag == "hair-shadow" || HairPiece::of(layer) != Some(sensor.layer)
        }) {
            continue;
        }
        for (vertex, p) in part.mesh.verts.iter().enumerate() {
            let gap = p.distance_squared(root);
            if best.is_none_or(|best| gap < best.0) {
                best = Some((gap, index, vertex));
            }
        }
    }
    best.map(|(_, index, vertex)| (index, vertex))
}

fn drive(
    doc: &mut ClmStructure,
    parent: &NodeId,
    sensor: &Sensor,
    source: ResponseSource,
    metres: f64,
) -> Result<()> {
    let front = sensor.layer.front();
    if sensor.lift {
        let period = if front { 0.29 } else { 0.37 };
        let inputs = vec![input(source, 0.58)];
        response(doc, parent, &sensor.bends[0], inputs, period, 0.67)?;
        return Ok(());
    }

    let links = sensor.bends.len();
    let short = links <= 2;
    let free = if short {
        0.22
    } else {
        (0.72 * metres.sqrt()).clamp(0.24, 0.58)
    };
    let period = free * 2.0 / links as f64 * if front { 1.18 } else { 1.32 };
    let (swing, turn, most) = if short {
        (0.16, 0.16, 0.76)
    } else {
        (0.66, 0.28, 0.64)
    };
    let mut across = vec![input(source, swing), pose_param("head_yaw", turn / 30.0)?];
    let mut depth = vec![
        pose_param(&ROOT_Z.id, 0.22)?,
        pose_param("head_pitch", -0.12 / 30.0)?,
        pose_param("body_pitch", 0.18 / 3.6)?,
    ];
    let mut parents = [parent.clone(), parent.clone()];
    for (link, bend) in sensor.bends.iter().enumerate() {
        let along = link as f64 / (links - 1).max(1) as f64;
        let period = period * (1.0 + 0.43 * along);
        let damping = most - 0.20 * along;
        let z = depth_param(bend, links);
        parents = [
            response(doc, &parents[0], bend, across, period, damping)?,
            response(doc, &parents[1], &z, depth, period * 1.15, damping + 0.05)?,
        ];
        [across, depth] = [(); 2].map(|()| vec![input(ResponseSource::Parent, 0.96)]);
    }
    Ok(())
}
