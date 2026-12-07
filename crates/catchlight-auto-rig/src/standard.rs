//! The standard humanoid control mapping and the five standard emotions,
//! authored onto a built model through the same `authoring` calls the
//! `catchlight-cli humanoid map` and `expression set` commands make.
//!
//! The rig names its params after the controls they serve, so the mapping is
//! a fixed table. A model that lacks one of the params (no mouth rig without a
//! mouth sheet, say) keeps that control unmapped, and an emotion only sets the
//! controls that ended up mapped: an expression over an unmapped control
//! would be dead data and raise a warning on every load.

use catchlight_core::{Model, ParamId};
use catchlight_extension_expressions::{Group, Setting, authoring as expressions};
use catchlight_extension_humanoid::Humanoid;
use catchlight_extension_humanoid::authoring::{self as humanoid, ControlNames};

use crate::error::{Result, RigError};

/// What a build authors on top of the rig.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExpressionSet {
    /// Nothing: the model is the rig alone, byte for byte.
    #[default]
    None,
    /// The standard control mapping and the five standard emotions.
    Standard,
}

impl ExpressionSet {
    pub const NAMES: [&'static str; 2] = ["none", "standard"];

    /// The set named `name`, one of [`Self::NAMES`].
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "none" => Some(Self::None),
            "standard" => Some(Self::Standard),
            _ => None,
        }
    }

    pub(crate) fn author(self, model: &mut Model) -> Result<()> {
        match self {
            Self::None => Ok(()),
            Self::Standard => author_standard(model),
        }
    }
}

/// Standard control -> the rig param it drives. Order is the authoring order.
pub const MAPPING: [(&str, &str); 31] = [
    ("head_yaw", "head_yaw"),
    ("head_pitch", "head_pitch"),
    ("head_roll", "head_roll"),
    ("body_yaw", "body_yaw"),
    ("body_pitch", "body_pitch"),
    ("body_roll", "body_roll"),
    ("body_move_x", "body_move_x"),
    ("body_move_y", "body_move_y"),
    ("leg_left_swing", "leg_left_swing"),
    ("leg_right_swing", "leg_right_swing"),
    ("eye_left_open", "eye_left_open"),
    ("eye_right_open", "eye_right_open"),
    ("eye_left_gaze_x", "eye_left_gaze_x"),
    ("eye_right_gaze_x", "eye_right_gaze_x"),
    ("eye_left_gaze_y", "eye_left_gaze_y"),
    ("eye_right_gaze_y", "eye_right_gaze_y"),
    ("brow_left_height", "eyebrow_left_height"),
    ("brow_right_height", "eyebrow_right_height"),
    ("brow_left_inner_height", "eyebrow_left_inner_height"),
    ("brow_right_inner_height", "eyebrow_right_inner_height"),
    ("mouth_smile", "mouth_expression"),
    ("mouth_width", "mouth_width"),
    ("cheek_left_raise", "cheek_raise_left"),
    ("cheek_right_raise", "cheek_raise_right"),
    ("mouth_open", "mouth_open"),
    ("mouth_funnel", "mouth_funnel"),
    ("mouth_press", "mouth_press"),
    ("teeth_upper_raise", "teeth_upper_height"),
    ("lip_lower_drop", "lip_lower_height"),
    ("tongue_out", "tongue_out"),
    ("blush", "face_blush"),
];

/// The five standard emotions as control settings, in authoring order.
pub const EMOTIONS: [(&str, &[(&str, f32)]); 5] = [
    (
        "happy",
        &[
            ("mouth_smile", 0.9),
            ("cheek_left_raise", 0.7),
            ("cheek_right_raise", 0.7),
            ("eye_left_open", -0.25),
            ("eye_right_open", -0.25),
            ("brow_left_height", 0.3),
            ("brow_right_height", 0.3),
        ],
    ),
    (
        "angry",
        &[
            ("brow_left_inner_height", -1.0),
            ("brow_right_inner_height", -1.0),
            ("brow_left_height", -0.6),
            ("brow_right_height", -0.6),
            ("eye_left_open", -0.3),
            ("eye_right_open", -0.3),
            ("mouth_smile", -0.8),
            ("mouth_press", 0.6),
        ],
    ),
    (
        "sad",
        &[
            ("brow_left_inner_height", 1.0),
            ("brow_right_inner_height", 1.0),
            ("brow_left_height", -0.4),
            ("brow_right_height", -0.4),
            ("mouth_smile", -0.8),
            ("eye_left_open", -0.2),
            ("eye_right_open", -0.2),
        ],
    ),
    (
        "relaxed",
        &[
            ("mouth_smile", 0.4),
            ("eye_left_open", -0.4),
            ("eye_right_open", -0.4),
            ("blush", 0.4),
        ],
    ),
    (
        "surprised",
        &[
            ("brow_left_height", 1.0),
            ("brow_right_height", 1.0),
            ("brow_left_inner_height", 0.5),
            ("brow_right_inner_height", 0.5),
            ("mouth_open", 0.6),
            ("mouth_funnel", 0.4),
        ],
    ),
];

fn authoring(error: impl std::fmt::Display) -> RigError {
    RigError::Expression(error.to_string())
}

/// Maps every standard control whose param the model has, then sets each
/// emotion over the controls that got mapped.
pub fn author_standard(model: &mut Model) -> Result<()> {
    let names = ControlNames::StandardOnly;
    for (control, param) in MAPPING {
        let param = ParamId::new(param).map_err(authoring)?;
        if model.param(&param).is_some() {
            humanoid::map(model, control, &param, None, names).map_err(authoring)?;
        }
    }
    for (name, settings) in EMOTIONS {
        let mapped = |control: &str| {
            model
                .extension::<Humanoid>()
                .is_ok_and(|h| h.mapping(control).is_some())
        };
        let settings: Vec<Setting> = settings
            .iter()
            .filter(|(control, _)| mapped(control))
            .map(|&(control, value)| Setting::control(control, value))
            .collect();
        if !settings.is_empty() {
            expressions::set(model, Group::Expression, name, settings, names).map_err(authoring)?;
        }
    }
    Ok(())
}
