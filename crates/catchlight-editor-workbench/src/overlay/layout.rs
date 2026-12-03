//! Laying out a scene's overlays as primitives.

use super::Primitive;
use crate::Scene;

/// Called by the renderer each frame after the puppet has been advanced,
/// under the scene's lock, so overlays match the frame they are drawn with.
#[expect(
    unused_variables,
    clippy::missing_const_for_fn,
    clippy::ptr_arg,
    reason = "the viewport tools step pushes the overlays"
)]
pub fn overlay(scene: &Scene, out: &mut Vec<Primitive>) {}
