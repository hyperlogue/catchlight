//! What the model that [`Rig::model`] draws still lacks.
//! [`Character::build_project`](crate::Character::build_project) takes these
//! steps in the order they are listed here, and each also works without the
//! ones before it.

use catchlight_core::Model;
use catchlight_project::ProjectModel;

use crate::rig::{speech, thin as meshes};
use crate::{Clothing, Result, Rig, standard, tuning as choices};

/// Writes the shapes a mouth speaks with, if the rig has art for them.
pub fn visemes(model: &mut Model, rig: &Rig) -> Result<()> {
    if let Some(mouth) = &rig.mouth
        && let Some(guide) = mouth.drawn()
    {
        speech::write(model, guide, &mouth.hole)?;
    }
    standard::move_to_controls(model)
}

/// Maps the standard humanoid controls to the params of the rig, marks the
/// zones and landmarks of the body, and says where the head points under eyes
/// that hold their aim.
pub fn controls(model: &mut Model, rig: &Rig) -> Result<()> {
    standard::mark_body(model, &standard::Waypoints::of(rig))?;
    standard::name_arm_copies(model)?;
    standard::map_controls(model, rig)?;
    standard::mark_gaze(model, rig.head_gaze());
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
/// the mouth leads in a turn, and whether `clothing` keeps its drawn shading.
/// A rig hands on what it was given in [`Rig::clothing`].
pub fn tuning(held: &mut ProjectModel, clothing: &Clothing) -> Result<()> {
    choices::add(held, clothing)
}
