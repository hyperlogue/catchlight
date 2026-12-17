//! Checked edits a tool makes on a person's behalf. [`Animations::insert`]
//! and [`Animations::remove`] take anything; these refuse a clip that cannot
//! play or a lane on a param the model lacks, and a live input that names
//! what the model cannot play.

use catchlight_core::extension::{Extension, ExtensionError};
use catchlight_core::{Model, ParamId};
use catchlight_extension_expressions::{Expressions, Group};
use catchlight_extension_humanoid::{Humanoid, control};

use crate::{Animations, Clip, LiveInputs};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthoringError {
    /// What the clip needs that it lacks, such as "a non-empty name".
    #[error("a clip needs {0}")]
    Unplayable(String),
    #[error("the model has no param {0:?}")]
    NoParam(ParamId),
    #[error("there is no clip {0:?}")]
    NoClip(String),
    /// The data under the key cannot be decoded as this build's type, so it
    /// is kept rather than overwritten.
    #[error("the animations data cannot be edited: {0}")]
    Unreadable(ExtensionError),
}

/// Whether `clip` can play at all, on any model.
pub fn check(clip: &Clip) -> Result<(), AuthoringError> {
    let lacks = |what: String| Err(AuthoringError::Unplayable(what));
    if clip.name.is_empty() {
        return lacks("a non-empty name".into());
    }
    if !(clip.timestep.is_finite() && clip.timestep > 0.0) {
        return lacks("a timestep, in seconds per frame, above zero".into());
    }
    if clip.length == 0 {
        return lacks("a length of at least one frame".into());
    }
    for lane in &clip.lanes {
        if lane.keyframes().is_empty() {
            return lacks(format!("a keyframe on the lane of {}", lane.target));
        }
        if lane.keyframes().iter().any(|k| !k.value.is_finite()) {
            return lacks(format!("finite values on the lane of {}", lane.target));
        }
    }
    Ok(())
}

/// Adds `clip`, or replaces the clip of the same name in place and returns
/// it. A lane on a control, expression or viseme the model lacks is kept and
/// warned about; one on a param it lacks is refused.
pub fn set(model: &mut Model, clip: Clip) -> Result<Option<Clip>, AuthoringError> {
    check(&clip)?;
    for lane in &clip.lanes {
        if let Some(param) = lane.param()
            && !model.param_ids().contains(param)
        {
            return Err(AuthoringError::NoParam(param.clone()));
        }
    }
    Ok(model
        .extension_or_default::<Animations>()
        .map_err(AuthoringError::Unreadable)?
        .insert(clip))
}

/// Removing the last clip removes the extension.
pub fn remove(model: &mut Model, name: &str) -> Result<Clip, AuthoringError> {
    let no_clip = || AuthoringError::NoClip(name.to_string());
    let animations = match model.extension_mut::<Animations>() {
        Ok(animations) => animations,
        Err(ExtensionError::Missing) => return Err(no_clip()),
        Err(e) => return Err(AuthoringError::Unreadable(e)),
    };
    let removed = animations.remove(name).ok_or_else(no_clip)?;
    if animations.is_empty() {
        model.remove_extension::<Animations>();
    }
    Ok(removed)
}

/// Why a live input cannot play on a model: a control it does not map, or
/// an expression or viseme it lacks, moves nothing, so naming one is a
/// mistake.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum InputError {
    #[error(
        "controls need the model's {} control mappings, and it has none",
        Humanoid::KEY
    )]
    NoMappings,
    #[error("the model's control mappings cannot be read: {0}")]
    MappingsUnreadable(ExtensionError),
    #[error("control {name} is not mapped by the model; it maps: {}", .mapped.join(", "))]
    NotMapped { name: String, mapped: Vec<String> },
    #[error("control {name} must be finite in {min}..{max}")]
    ControlValue { name: String, min: f32, max: f32 },
    #[error("{}s need the model's {} extension, and it has none", .0.noun(), Expressions::KEY)]
    NoMembers(Group),
    #[error("the model's {key} data cannot be read: {0}", key = Expressions::KEY)]
    MembersUnreadable(ExtensionError),
    #[error("unknown {} {name}; the model has: {}", .group.noun(), .known.join(", "))]
    NoMember {
        group: Group,
        name: String,
        known: Vec<String>,
    },
    #[error("{} {name} weight must be finite in 0..1", .group.noun())]
    Weight { group: Group, name: String },
}

impl LiveInputs {
    /// Whether every control, expression and viseme named plays on `model`
    /// at the value given.
    pub fn check(&self, model: &Model) -> Result<(), InputError> {
        check_controls(model, self.controls.iter())?;
        check_weights(model, Group::Expression, self.expressions.iter())?;
        check_weights(model, Group::Viseme, self.visemes.iter())
    }
}

/// Each control must be mapped by `model` and its value in the control's
/// range.
pub fn check_controls<'a>(
    model: &Model,
    controls: impl IntoIterator<Item = (&'a str, f32)>,
) -> Result<(), InputError> {
    let mut controls = controls.into_iter().peekable();
    if controls.peek().is_none() {
        return Ok(());
    }
    let humanoid = match model.extension::<Humanoid>() {
        Ok(humanoid) => humanoid,
        Err(ExtensionError::Missing) => return Err(InputError::NoMappings),
        Err(e) => return Err(InputError::MappingsUnreadable(e)),
    };
    for (name, value) in controls {
        if humanoid.mapping(name).is_none() {
            return Err(InputError::NotMapped {
                name: name.to_string(),
                mapped: humanoid.mappings().map(|(n, _)| n.to_string()).collect(),
            });
        }
        let (min, max) = control(name).map_or((-1.0, 1.0), |c| (c.min(), c.max()));
        if !value.is_finite() || value < min || value > max {
            return Err(InputError::ControlValue {
                name: name.to_string(),
                min,
                max,
            });
        }
    }
    Ok(())
}

/// Each name must be one of `model`'s expressions or visemes, as `group`
/// says, and its weight in 0..1.
pub fn check_weights<'a>(
    model: &Model,
    group: Group,
    weights: impl IntoIterator<Item = (&'a str, f32)>,
) -> Result<(), InputError> {
    let mut weights = weights.into_iter().peekable();
    if weights.peek().is_none() {
        return Ok(());
    }
    let available = match model.extension::<Expressions>() {
        Ok(available) => available,
        Err(ExtensionError::Missing) => return Err(InputError::NoMembers(group)),
        Err(e) => return Err(InputError::MembersUnreadable(e)),
    };
    for (name, weight) in weights {
        if !available.contains(group, name) {
            return Err(InputError::NoMember {
                group,
                name: name.to_string(),
                known: available.names(group).map(str::to_string).collect(),
            });
        }
        if !(weight.is_finite() && (0.0..=1.0).contains(&weight)) {
            return Err(InputError::Weight {
                group,
                name: name.to_string(),
            });
        }
    }
    Ok(())
}
