//! What the model that [`Rig::model`] draws still lacks.
//! [`Character::build_project`](crate::Character::build_project) takes these
//! steps in the order they are listed here, and each also works without the
//! ones before it.

use catchlight_core::Model;
use catchlight_project::ProjectModel;

use crate::rig::{mouth_follow as follow, speech, thin as meshes};
use crate::{Result, Rig, standard, tuning as choices};

/// Moves the mouth in a turn of the head as far as it should go against the
/// eyes.
pub fn mouth_follow(model: &mut Model) -> Result<()> {
    follow::calibrate(model)?;
    Ok(())
}

/// Writes the shapes a mouth speaks with, if the rig has art for them.
pub fn visemes(model: &mut Model, rig: &Rig) -> Result<()> {
    if let Some(mouth) = &rig.mouth
        && let Some(guide) = mouth.drawn()
    {
        speech::write(model, guide, &mouth.hole)?;
    }
    standard::move_to_controls(model)
}

/// Maps the standard humanoid controls to the params of the rig, and marks the
/// zones and landmarks of the body.
pub fn controls(model: &mut Model, rig: &Rig) -> Result<()> {
    standard::mark_body(model, &standard::Waypoints::of(rig))?;
    standard::name_arm_copies(model)?;
    standard::map_controls(model)?;
    standard::move_to_controls(model)
}

/// Writes the standard emotions, as far as [`controls`] mapped what they set.
pub fn emotions(model: &mut Model) -> Result<()> {
    standard::write_emotions(model)
}

/// Thins the meshes to the vertices their motion needs.
pub fn thin(model: &mut Model) -> Result<()> {
    meshes::meshes(model)
}

/// Adds what a person can choose in a Project: how the hair swings, how far
/// the mouth leads in a turn, and whether clothes keep their drawn shading.
pub fn tuning(held: &mut ProjectModel, rig: &Rig) -> Result<()> {
    choices::add(held, &rig.clothing)
}
