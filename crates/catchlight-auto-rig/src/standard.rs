//! The humanoid control map and the standard emotions every rig is built
//! with, authored through the same calls `catchlight-editor-cli humanoid map`
//! and `expression set` make.
//!
//! The rig names its params after the controls they drive, so each standard
//! control maps onto the param of the same name. A model that lacks one (no
//! mouth rig without a mouth sheet, say) leaves that control unmapped, and an
//! emotion only sets mapped controls: a setting on an unmapped control would
//! be dead data and warn on every load.
//!
//! The visemes are written as param settings first. Each param whose every
//! setting its control can take moves to that control, which plays the same;
//! a param with one value out of the control's reach stays a param entirely.

use std::collections::{BTreeMap, BTreeSet};

use catchlight_core::geometry::{Bounds2, EvaluatedGeometry};
use catchlight_core::{Model, ModelNode, ModelNodeKind, Name, NodeId, ParamId, Puppet, Vec2};
use catchlight_extension_expressions::{
    Expressions, Group, Setting, Target, authoring as expressions, standard_emotions,
};
use catchlight_extension_humanoid::authoring::{self as humanoid, ControlNames, MarkKeys};
use catchlight_extension_humanoid::{CONTROLS, HeadGaze, Humanoid, Landmark, Zone};
use glam::{DVec2, dvec2};

use crate::error::{Result, RigError};
use crate::rig::arm_front;
use crate::rig::body::{SHOULDER_DROPS, SHOULDER_RISES};
use crate::rig::build::{BODY_PITCH, BODY_ROLL, BODY_YAW, HEAD_ROLL, Rig};
use crate::rig::layers::HairPiece;
use crate::rig::tree::{Param, to_world};
use crate::rig::{hair_gloss, limbs};

fn authoring(error: impl std::fmt::Display) -> RigError {
    RigError::Expression(error.to_string())
}

/// These grow toward the viewer's left or forward, and their controls toward the
/// character's own left or up.
const BACKWARD: [Param; 3] = [HEAD_ROLL, BODY_ROLL, BODY_PITCH];

/// How far the default motion of `rig` takes each control, in the control's unit.
fn travels(rig: &Rig) -> BTreeMap<String, [f64; 2]> {
    let HeadGaze { yaw, pitch } = rig.head_gaze();
    let head = [yaw, pitch].map(|ends| ends.map(|end| f64::from(end * HeadGaze::FULL)));
    let (tuning, body) = (&rig.tuning, &rig.body);
    let face = rig.anchors.face.h().max(1.0);
    let even = |end: f64| [-end, end];
    let lift = [-SHOULDER_DROPS, SHOULDER_RISES];
    let own = [
        ("head_yaw", head[0]),
        ("head_pitch", head[1]),
        ("head_roll", even(tuning.roll_degrees)),
        (
            "body_yaw",
            even(BODY_YAW.max / 30.0 * tuning.body_turn_degrees),
        ),
        ("body_pitch", [-BODY_PITCH.max, -BODY_PITCH.min]),
        ("body_roll", even(tuning.body_roll_degrees)),
        ("body_move_x", even(body.translation(1.0).x / face)),
        ("body_move_y", [0.0, body.breath_lift() / face]),
        ("shoulder_left_lift", lift),
        ("shoulder_right_lift", lift),
    ];
    let limbs = limbs::turns(&rig.stack).map(|(control, degrees)| (control, even(degrees)));
    let own = own.map(|(control, ends)| (control.to_owned(), ends));
    own.into_iter().chain(limbs).collect()
}

/// Maps each standard control that has a param of its name onto that param, and
/// says how far `rig` moves by it.
pub fn map_controls(model: &mut Model, rig: &Rig) -> Result<()> {
    let travels = travels(rig);
    for control in &CONTROLS {
        let param = ParamId::new(control.name).map_err(authoring)?;
        if let Some(limits) = model.param(&param) {
            let stops = BACKWARD
                .iter()
                .any(|param| param.id == control.name)
                .then_some([limits.max, limits.default, limits.min]);
            let names = ControlNames::StandardOnly;
            let travel = travels.get(control.name).map(|t| t.map(|end| end as f32));
            humanoid::map(model, control.name, &param, stops, travel, names).map_err(authoring)?;
        }
    }
    Ok(())
}

/// Marks where the head points, on a model whose eyes look around.
pub fn mark_gaze(model: &mut Model, head: HeadGaze) {
    if let Ok(humanoid) = model.extension_mut::<Humanoid>()
        && humanoid.mappings().any(|(name, _)| name.contains("_gaze_"))
    {
        humanoid.set_head_gaze(Some(head));
    }
}

/// Writes the standard emotions with the settings whose controls are mapped.
pub fn write_emotions(model: &mut Model) -> Result<()> {
    let mapped: BTreeSet<String> = model.extension::<Humanoid>().map_or_default(|humanoid| {
        let names = humanoid.mappings().map(|(control, _)| control.to_owned());
        names.collect()
    });
    for emotion in standard_emotions() {
        let settings: Vec<_> = emotion
            .settings
            .into_iter()
            .filter(|s| matches!(&s.target, Target::Control(c) if mapped.contains(c)))
            .collect();
        if !settings.is_empty() {
            let names = ControlNames::StandardOnly;
            expressions::set(model, Group::Expression, &emotion.name, settings, names)
                .map_err(authoring)?;
        }
    }
    Ok(())
}

/// Moves each param's settings onto the control that maps it, where
/// [`Expressions::movable_to`] finds one, so they play the same.
pub fn move_to_controls(model: &mut Model) -> Result<()> {
    let (Ok(humanoid), Ok(data)) = (
        model.extension::<Humanoid>(),
        model.extension::<Expressions>(),
    ) else {
        return Ok(());
    };
    let moves: Vec<(ParamId, String)> = humanoid
        .mappings()
        .filter_map(|(_, m)| Some((m.param.clone(), data.movable_to(humanoid, &m.param)?)))
        .collect();
    let mut changed = Vec::new();
    for group in Group::ALL {
        for mut member in data.all(group) {
            let mut moved = false;
            for setting in &mut member.settings {
                let Target::Param(param) = &setting.target else {
                    continue;
                };
                let Some((_, control)) = moves.iter().find(|(p, _)| p == param) else {
                    continue;
                };
                if let Some(value) = humanoid.reach(control, setting.value) {
                    *setting = Setting::control(control, value);
                    moved = true;
                }
            }
            if moved {
                changed.push((group, member));
            }
        }
    }
    for (group, member) in changed {
        expressions::set(
            model,
            group,
            &member.name,
            member.settings,
            ControlNames::StandardOnly,
        )
        .map_err(authoring)?;
    }
    Ok(())
}

/// Names each split arm piece and its copies by where they are drawn, so
/// a reader of the tree can tell them apart; their ids stay the layers'.
pub fn name_arm_copies(model: &mut Model) -> Result<()> {
    for (_, piece) in limbs::arm_pieces() {
        let [front, reach] = arm_front::copies(&piece);
        let ids: Vec<NodeId> = [piece.as_str(), &front, &reach]
            .into_iter()
            .filter_map(|id| NodeId::new(id).ok())
            .filter(|id| model.node(id).is_some())
            .collect();
        if ids.len() < 3 {
            continue;
        }
        for (id, label) in ids.iter().zip(arm_front::labels(&piece)) {
            model
                .update_node(id, |node| node.name = Name::truncated(label))
                .map_err(authoring)?;
        }
    }
    Ok(())
}

/// Where the rig measured the chest and the waist on the body's middle
/// line, in world units with Y up, and the names of its parts of hair.
#[derive(Debug, Clone, PartialEq)]
pub struct Waypoints {
    pub chest: DVec2,
    pub waist: DVec2,
    pub hair: Vec<String>,
}

impl Waypoints {
    #[must_use]
    pub fn of(rig: &Rig) -> Self {
        let body = &rig.body;
        let world = rig.stack.world;
        let layers = rig.stack.layers.iter();
        let hair = layers.filter(|layer| HairPiece::of(layer).is_some() || hair_gloss::is(layer));
        Self {
            hair: hair.map(|layer| layer.name.clone()).collect(),
            chest: to_world(dvec2(body.centre, body.rib_y()), world),
            waist: to_world(dvec2(body.centre, rig.anchors.waist_y), world),
        }
    }
}

/// Hair that hangs further below the chin than this share of the face's
/// height is left out of the head zone, so a close-up stays on the head.
const HANGING: f32 = 0.5;

/// Marks the standard zones on the rig's own groups (the face, the head
/// with the hair that stays around it, and the full body) and pins the
/// chest and the waist to the torso.
pub fn mark_body(model: &mut Model, at: &Waypoints) -> Result<()> {
    let (zones, landmarks) = body_marks(model, at)?;
    let keys = MarkKeys::StandardOrCustom;
    for (zone, nodes) in zones {
        if !nodes.is_empty() {
            humanoid::mark_zone(model, zone.name(), &nodes, keys).map_err(authoring)?;
        }
    }
    for (landmark, part, vertex) in landmarks {
        humanoid::mark_landmark_at(model, landmark.name(), &part, vertex, keys)
            .map_err(authoring)?;
    }
    Ok(())
}

type Marks = (Vec<(Zone, Vec<NodeId>)>, Vec<(Landmark, NodeId, u32)>);

fn body_marks(model: &Model, at: &Waypoints) -> Result<Marks> {
    let mut zones = Vec::new();
    let everything: Vec<NodeId> = model
        .root()
        .and_then(|root| model.node(root))
        .map_or_default(|root| root.children().to_vec());
    zones.push((Zone::FullBody, everything));

    let mut puppet = Puppet::new(model);
    puppet.tick(model, 0.0);
    let geometry = EvaluatedGeometry::new(model, &puppet).map_err(authoring)?;
    let id = |name: &str| NodeId::new(name).ok();
    let groups = [HEAD, HAIR, HAIR_BEHIND].into_iter().filter_map(id);
    let groups = groups.filter_map(|group| model.node(&group));
    let mut children: Vec<NodeId> = groups.flat_map(|group| group.children().to_vec()).collect();
    let draws = |node: &ModelNode| !matches!(node.kind, ModelNodeKind::MotionResponse(_));
    children.retain(|id| id.as_str() != HAIR && model.node(id).is_some_and(draws));
    if !children.is_empty() {
        let around: Vec<NodeId> = [HEAD_SIDE, "mg-ear-l", "mg-ear-r", "mg-headwear"]
            .into_iter()
            .filter_map(id)
            .filter(|node| children.contains(node))
            .collect();
        let is_hair = |node: &NodeId| {
            let node = model.node(node);
            node.is_some_and(|node| {
                at.hair
                    .iter()
                    .any(|name| node.properties.name.as_str() == name)
            })
        };
        let hair: Vec<NodeId> = children.iter().filter(|n| is_hair(n)).cloned().collect();
        let face: Vec<NodeId> = children
            .iter()
            .filter(|n| !around.contains(n) && !is_hair(n) && n.as_str() != JAW_SHADOW)
            .cloned()
            .collect();
        let mut head = face.clone();
        head.extend(around);
        if let Some(bounds) = drawn(model, &geometry, &face) {
            let lowest = bounds.min.y - HANGING * (bounds.max.y - bounds.min.y);
            head.extend(hair.into_iter().filter(|node| {
                drawn(model, &geometry, std::slice::from_ref(node))
                    .is_some_and(|hair| hair.min.y >= lowest)
            }));
        }
        zones.push((Zone::Face, face));
        zones.push((Zone::Head, head));
    }

    let mut landmarks = Vec::new();
    if let Some(torso) = id(TORSO).filter(|torso| geometry.is_visible(torso)) {
        let mesh = geometry.mesh(&torso).map_err(authoring)?;
        for (landmark, point) in [(Landmark::Chest, at.chest), (Landmark::Waist, at.waist)] {
            let point = Vec2::new(point.x as f32, point.y as f32);
            let nearest = mesh
                .vertices()
                .map(|v| (v.index, v.world.truncate().distance_squared(point)))
                .filter(|(_, d)| d.is_finite())
                .min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((vertex, _)) = nearest {
                let vertex = u32::try_from(vertex).map_err(authoring)?;
                landmarks.push((landmark, torso.clone(), vertex));
            }
        }
    }
    Ok((zones, landmarks))
}

/// The rig's own groups and parts the zones are found from.
const HEAD: &str = "mg-head";
const HAIR: &str = "mg-hair";
const HAIR_BEHIND: &str = "mg-hair-behind";
const HEAD_SIDE: &str = "mg-head-side";
const JAW_SHADOW: &str = "mg-jaw-shadow";
const TORSO: &str = "torso";

/// The world box of what the parts at or under `nodes` draw at rest.
fn drawn(model: &Model, geometry: &EvaluatedGeometry, nodes: &[NodeId]) -> Option<Bounds2> {
    let mut stack = nodes.to_vec();
    let mut bounds: Option<Bounds2> = None;
    while let Some(id) = stack.pop() {
        let Some(node) = model.node(&id) else {
            continue;
        };
        stack.extend(node.children().iter().cloned());
        if !matches!(node.kind, ModelNodeKind::Part(_))
            || !geometry.is_visible(&id)
            || geometry.opacity(&id).is_some_and(|o| o <= 0.0)
        {
            continue;
        }
        let Ok(mesh) = geometry.mesh(&id) else {
            continue;
        };
        for v in mesh.vertices() {
            let p = v.world.truncate();
            if p.is_finite() {
                let point = Bounds2 { min: p, max: p };
                bounds = Some(bounds.map_or(point, |b| b.union(point)));
            }
        }
    }
    bounds
}
