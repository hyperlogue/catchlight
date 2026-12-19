//! The standard poses seams are checked in when no clip is given, held
//! still as a person's review evidence holds them: each control the model
//! maps out to its ends and halfway, the head turned and nodded together,
//! both arms raised and bent, a blink and the mouth open. A model that maps
//! no control has each param at its ends instead.

use std::collections::HashSet;

use catchlight_core::{Model, Pose, Puppet};
use catchlight_editor_protocol::{LiveInput, ParamPose};
use catchlight_extension_animations::{AnimationPlayer, LiveInputs, Rig};
use catchlight_extension_humanoid::{ControlValues, Humanoid, control};

/// One pose: controls through the model's mappings, else params.
#[derive(Debug, Clone, PartialEq)]
pub struct StandardPose {
    pub controls: Vec<LiveInput>,
    pub params: Vec<ParamPose>,
}

impl StandardPose {
    /// Every param at its default.
    pub const fn rest() -> Self {
        Self {
            controls: Vec::new(),
            params: Vec::new(),
        }
    }

    pub fn of_controls(controls: &[(&str, f32)]) -> Self {
        Self {
            controls: controls
                .iter()
                .map(|&(name, value)| LiveInput {
                    name: name.to_owned(),
                    value,
                })
                .collect(),
            params: Vec::new(),
        }
    }

    /// `puppet`, of `model`, held in this pose with motion responses still.
    pub fn pose(&self, model: &Model, puppet: &mut Puppet) {
        puppet.set_motion_responses_enabled(false);
        let pose: Pose = self
            .params
            .iter()
            .map(|p| (p.param.clone(), p.value))
            .collect();
        puppet.apply_pose(&pose);
        let inputs = LiveInputs {
            controls: self
                .controls
                .iter()
                .map(|c| (c.name.as_str(), c.value))
                .collect::<ControlValues>(),
            ..LiveInputs::default()
        };
        AnimationPlayer::default().advance_with(puppet, 0.0, Rig::of(model), &inputs);
        puppet.tick(model, 0.0);
    }

    /// As a person reads it: `head_yaw -1, head_pitch +0.5`.
    pub fn label(&self) -> String {
        if self.controls.is_empty() && self.params.is_empty() {
            return "rest".to_owned();
        }
        let controls = self
            .controls
            .iter()
            .map(|c| format!("{} {:+}", c.name, c.value));
        let params = self
            .params
            .iter()
            .map(|p| format!("{} {:+}", p.param, p.value));
        controls.chain(params).collect::<Vec<_>>().join(", ")
    }
}

/// The face's own controls, posed only by the few face poses.
fn on_the_face(name: &str) -> bool {
    [
        "eye_", "brow_", "mouth_", "cheek_", "teeth_", "lip_", "tongue_", "blush",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

/// The model's standard poses, each posing something the others do not,
/// rest first.
pub fn standard_poses(model: &Model) -> Vec<StandardPose> {
    let mapped: Vec<String> = model.extension::<Humanoid>().map_or_else(
        |_| Vec::new(),
        |humanoid| {
            humanoid
                .mappings()
                .map(|(name, _)| name.to_owned())
                .collect()
        },
    );
    let has = |name: &str| mapped.iter().any(|m| m == name);
    let mut poses = Vec::new();
    if mapped.is_empty() {
        for id in model.param_ids() {
            let Some(param) = model.param(id) else {
                continue;
            };
            for value in [param.min, param.max] {
                if value != param.default {
                    poses.push(StandardPose {
                        controls: Vec::new(),
                        params: vec![ParamPose {
                            param: id.clone(),
                            value,
                        }],
                    });
                }
            }
        }
        return std::iter::once(StandardPose::rest())
            .chain(distinct(model, poses))
            .collect();
    }
    for name in mapped.iter().filter(|name| !on_the_face(name)) {
        let one_sided = control(name).is_some_and(|c| c.one_sided);
        let values: &[f32] = if one_sided {
            &[0.5, 1.0]
        } else {
            &[-1.0, -0.5, 0.5, 1.0]
        };
        for &value in values {
            poses.push(StandardPose::of_controls(&[(name, value)]));
        }
    }
    if has("head_yaw") && has("head_pitch") {
        for (yaw, pitch) in [
            (-1.0, -1.0),
            (-1.0, 1.0),
            (1.0, -1.0),
            (1.0, 1.0),
            (-0.5, -0.5),
            (-0.5, 0.5),
            (0.5, -0.5),
            (0.5, 0.5),
        ] {
            poses.push(StandardPose::of_controls(&[
                ("head_yaw", yaw),
                ("head_pitch", pitch),
            ]));
        }
    }
    let arms: Vec<(&str, f32)> = [
        "shoulder_left_swing",
        "shoulder_right_swing",
        "elbow_left_bend",
        "elbow_right_bend",
    ]
    .into_iter()
    .filter(|name| has(name))
    .map(|name| (name, 1.0))
    .collect();
    if arms.len() > 1 {
        poses.push(StandardPose::of_controls(&arms));
    }
    let face: [(&[&str], f32); 6] = [
        (&["eye_left_open", "eye_right_open"], -1.0),
        (&["eye_left_gaze_x", "eye_right_gaze_x"], -1.0),
        (&["eye_left_gaze_x", "eye_right_gaze_x"], 1.0),
        (&["eye_left_gaze_y", "eye_right_gaze_y"], -1.0),
        (&["eye_left_gaze_y", "eye_right_gaze_y"], 1.0),
        (&["mouth_open"], 1.0),
    ];
    for (names, value) in face {
        let controls: Vec<(&str, f32)> = names
            .iter()
            .filter(|name| has(name))
            .map(|&name| (name, value))
            .collect();
        if !controls.is_empty() {
            poses.push(StandardPose::of_controls(&controls));
        }
    }
    std::iter::once(StandardPose::rest())
        .chain(distinct(model, poses))
        .collect()
}

/// `poses` without those that leave every param as rest or an earlier pose
/// does, as a control past the end its mapping covers does.
fn distinct(model: &Model, poses: Vec<StandardPose>) -> Vec<StandardPose> {
    let params = model.param_ids().to_vec();
    let mut puppet = Puppet::new(model);
    let mut seen: HashSet<Vec<u32>> = HashSet::new();
    let held = |puppet: &Puppet| -> Vec<u32> {
        params
            .iter()
            .map(|p| puppet.param_value(p).unwrap_or(0.0).to_bits())
            .collect()
    };
    StandardPose::rest().pose(model, &mut puppet);
    seen.insert(held(&puppet));
    poses
        .into_iter()
        .filter(|pose| {
            let mut puppet = Puppet::new(model);
            pose.pose(model, &mut puppet);
            seen.insert(held(&puppet))
        })
        .collect()
}
