//! Face tracking from camera frames: `ARKit` blend shapes and head pose, by
//! Google's `MediaPipe` face landmarker models run through ONNX Runtime.
//! [`phone`] reads the same from tracking apps on a phone. What follows a
//! face from frame to frame, [`performer_controls`] and [`Steady`], needs no
//! model, so it builds without the `models` feature and for the browser.
//!
//! ```no_run
//! # use catchlight_tracking::{FaceTracker, Frame};
//! # fn frames() -> impl Iterator<Item = (Vec<u8>, f64)> { std::iter::empty() }
//! # fn main() -> Result<(), catchlight_tracking::TrackingError> {
//! let mut tracker = FaceTracker::new()?;
//! for (rgb, seconds) in frames() {
//!     if let Some(face) = tracker.track(&Frame::new(1280, 720, &rgb)?, seconds)? {
//!         let jaw = face.blend_shape("jawOpen");
//!         let yaw = face.head.map(|head| head.yaw());
//!     }
//! }
//! # Ok(())
//! # }
//! ```

mod canonical;
mod controls;
#[cfg(all(feature = "models", not(target_arch = "wasm32")))]
mod detect;
mod filter;
pub mod phone;
mod pose;
#[cfg(all(feature = "models", not(target_arch = "wasm32")))]
mod roi;
mod steady;
#[cfg(all(feature = "models", not(target_arch = "wasm32")))]
mod tracker;

pub use controls::{
    FULL_BODY_MOVE, FULL_HEAD_TURN, HeadTurn, TrackedFace, body_controls, performer_controls,
};
pub use filter::OneEuro;
pub use pose::HeadPose;
pub use steady::Steady;
#[cfg(all(feature = "models", not(target_arch = "wasm32")))]
pub use tracker::FaceTracker;

use catchlight_extension_humanoid::ARKIT_BLEND_SHAPES;
use glam::Vec3;

/// How many landmarks a tracked face has: 468 on its surface, then five
/// around each iris.
pub const LANDMARKS: usize = 478;

#[derive(Debug, thiserror::Error)]
pub enum TrackingError {
    #[error("a {width}x{height} frame needs {expected} bytes of RGB, not {got}")]
    FrameSize {
        width: u32,
        height: u32,
        expected: usize,
        got: usize,
    },
    #[error("face tracking could not run its models: {0}")]
    Inference(String),
}

/// One camera image: tightly packed RGB rows, the top row first.
#[derive(Debug, Clone, Copy)]
pub struct Frame<'a> {
    width: u32,
    height: u32,
    rgb: &'a [u8],
}

impl<'a> Frame<'a> {
    pub const fn new(width: u32, height: u32, rgb: &'a [u8]) -> Result<Self, TrackingError> {
        let expected = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(3);
        if rgb.len() != expected || expected == 0 {
            return Err(TrackingError::FrameSize {
                width,
                height,
                expected,
                got: rgb.len(),
            });
        }
        Ok(Self { width, height, rgb })
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    #[must_use]
    pub const fn rgb(&self) -> &'a [u8] {
        self.rgb
    }
}

/// A face found in one frame. Left and right are the face's own.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    /// [`LANDMARKS`] points in frame pixels, x right and y down; z is depth
    /// in the same unit, relative to the face and smaller toward the camera.
    pub landmarks: Vec<Vec3>,
    /// Coefficients 0..1 in the order of
    /// [`ARKIT_BLEND_SHAPES`].
    /// The models do not see the tongue, so `tongueOut` stays 0.
    pub blend_shapes: [f32; ARKIT_BLEND_SHAPES.len()],
    /// `None` when the landmarks are too distorted to fit a head to.
    pub head: Option<HeadPose>,
}

impl Face {
    /// The coefficient of the blend shape with this `ARKit` name; 0 for any
    /// other name.
    #[must_use]
    pub fn blend_shape(&self, name: &str) -> f32 {
        ARKIT_BLEND_SHAPES
            .iter()
            .position(|&shape| shape == name)
            .map_or(0.0, |i| self.blend_shapes[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_too_large_to_address_is_a_size_error() {
        assert!(matches!(
            Frame::new(u32::MAX, u32::MAX, &[]),
            Err(TrackingError::FrameSize { .. })
        ));
    }
}
