//! Face tracking from camera frames: `ARKit` blend shapes and head pose, by
//! Google's `MediaPipe` face landmarker models run through ONNX Runtime.
//! [`phone`] reads the same from tracking apps on a phone.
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
mod detect;
mod filter;
pub mod phone;
mod pose;
mod roi;

pub use controls::{FULL_HEAD_TURN, HeadTurn, performer_controls};
pub use filter::OneEuro;
pub use pose::HeadPose;

use std::sync::OnceLock;

use catchlight_extension_humanoid::ARKIT_BLEND_SHAPES;
use glam::{Vec2, Vec3};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::TensorRef;

use roi::{Border, Roi};

/// How many landmarks a tracked face has: 468 on its surface, then five
/// around each iris.
pub const LANDMARKS: usize = 478;

/// The landmark model's square input, in pixels.
const CROP: usize = 256;
/// The landmarks the blend shape model reads, in its input order.
const BLEND_SHAPE_LANDMARKS: [usize; 146] = [
    0, 1, 4, 5, 6, 7, 8, 10, 13, 14, 17, 21, 33, 37, 39, 40, 46, 52, 53, 54, 55, 58, 61, 63, 65,
    66, 67, 70, 78, 80, 81, 82, 84, 87, 88, 91, 93, 95, 103, 105, 107, 109, 127, 132, 133, 136,
    144, 145, 146, 148, 149, 150, 152, 153, 154, 155, 157, 158, 159, 160, 161, 162, 163, 168, 172,
    173, 176, 178, 181, 185, 191, 195, 197, 234, 246, 249, 251, 263, 267, 269, 270, 276, 282, 283,
    284, 285, 288, 291, 293, 295, 296, 297, 300, 308, 310, 311, 312, 314, 317, 318, 321, 323, 324,
    332, 334, 336, 338, 356, 361, 362, 365, 373, 374, 375, 377, 378, 379, 380, 381, 382, 384, 385,
    386, 387, 388, 389, 390, 397, 398, 400, 402, 405, 409, 415, 454, 466, 468, 469, 470, 471, 472,
    473, 474, 475, 476, 477,
];
/// The outer corners of the face's right and left eyes, which level the crop.
const EYE_CORNERS: (usize, usize) = (33, 263);
/// `MediaPipe`'s landmark smoothing for a single face in a video.
const LANDMARK_SMOOTHING: OneEuro = {
    let mut filter = OneEuro::new(0.05, 80.0);
    filter.derivative_cutoff = 1.0;
    filter
};

static DETECTOR: &[u8] = include_bytes!("../models/face_detector.onnx");
static LANDMARKER: &[u8] = include_bytes!("../models/face_landmarks_detector.onnx");
static BLEND_SHAPES: &[u8] = include_bytes!("../models/face_blendshapes.onnx");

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

fn inference(error: impl std::fmt::Display) -> TrackingError {
    TrackingError::Inference(error.to_string())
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

fn environment() -> Result<&'static Environment, TrackingError> {
    static ENVIRONMENT: OnceLock<Result<Environment, String>> = OnceLock::new();
    ENVIRONMENT
        .get_or_init(|| ort::init().build().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(inference)
}

fn session(model: &[u8]) -> Result<Session, TrackingError> {
    // One thread: the models take a few milliseconds, and the frame has a
    // renderer and an encoder to share the machine with.
    Session::builder(environment()?)
        .map_err(inference)?
        .with_intra_threads(1)
        .map_err(inference)?
        .commit_from_memory(model)
        .map_err(inference)
}

/// Follows one face through a camera's frames.
#[derive(Debug)]
pub struct FaceTracker {
    detector: Session,
    landmarker: Session,
    blend_shapes: Session,
    /// Where the face was, which is where the next frame looks first.
    roi: Option<Roi>,
    smoothing: Vec<[OneEuro; 3]>,
    last_seconds: Option<f64>,
    input: Vec<f32>,
}

impl FaceTracker {
    pub fn new() -> Result<Self, TrackingError> {
        Ok(Self {
            detector: session(DETECTOR)?,
            landmarker: session(LANDMARKER)?,
            blend_shapes: session(BLEND_SHAPES)?,
            roi: None,
            smoothing: vec![[LANDMARK_SMOOTHING; 3]; LANDMARKS],
            last_seconds: None,
            input: Vec::new(),
        })
    }

    /// Forgets the face being followed, so the next frame searches afresh.
    pub fn reset(&mut self) {
        self.roi = None;
        self.last_seconds = None;
        for filter in self.smoothing.iter_mut().flatten() {
            filter.reset();
        }
    }

    /// The face in `frame`, if there is one. `seconds` is when the frame was
    /// captured, on any clock that keeps running: it paces the smoothing.
    pub fn track(
        &mut self,
        frame: &Frame<'_>,
        seconds: f64,
    ) -> Result<Option<Face>, TrackingError> {
        let followed = match self.roi {
            Some(roi) => self.landmarks(frame, roi)?.map(|raw| (roi, raw)),
            None => None,
        };
        let found = match followed {
            Some(found) => Some(found),
            None => {
                // A face that was lost, or never seen, is searched for again.
                self.reset();
                match self.detect(frame)? {
                    Some(roi) => self.landmarks(frame, roi)?.map(|raw| (roi, raw)),
                    None => None,
                }
            }
        };
        let Some((roi, mut landmarks)) = found else {
            self.reset();
            return Ok(None);
        };
        self.roi = Some(next_roi(&landmarks));

        let dt = self
            .last_seconds
            .map_or(0.0, |last| (seconds - last) as f32);
        self.last_seconds = Some(seconds);
        // Speed is judged relative to the face's size in the frame.
        let scale = 2.0 / (roi.size.x + roi.size.y);
        for (point, filters) in landmarks.iter_mut().zip(&mut self.smoothing) {
            let [x, y, z] = filters;
            *point = Vec3::new(
                x.filter_scaled(point.x, dt, scale),
                y.filter_scaled(point.y, dt, scale),
                z.filter_scaled(point.z, dt, scale),
            );
        }

        let blend_shapes = self.blend(&landmarks)?;
        let head = pose::head_pose(&landmarks, frame.width(), frame.height());
        Ok(Some(Face {
            landmarks,
            blend_shapes,
            head,
        }))
    }

    fn detect(&mut self, frame: &Frame<'_>) -> Result<Option<Roi>, TrackingError> {
        let letterbox = Roi::letterbox(frame);
        // The detector reads -1..1, with black outside the frame.
        roi::crop(
            frame,
            letterbox,
            detect::INPUT,
            Border::Black,
            2.0,
            -1.0,
            &mut self.input,
        );
        let input =
            TensorRef::from_array_view(([1, detect::INPUT, detect::INPUT, 3], &*self.input))
                .map_err(inference)?;
        let outputs = self.detector.run(ort::inputs![input]).map_err(inference)?;
        let (_, regressors) = output(&outputs, "regressors")?;
        let (_, logits) = output(&outputs, "classificators")?;
        Ok(detect::face(regressors, logits, letterbox))
    }

    /// The face's landmarks within `roi`, unsmoothed; `None` when the model
    /// sees no face there.
    fn landmarks(
        &mut self,
        frame: &Frame<'_>,
        roi: Roi,
    ) -> Result<Option<Vec<Vec3>>, TrackingError> {
        roi::crop(frame, roi, CROP, Border::Edge, 1.0, 0.0, &mut self.input);
        let input =
            TensorRef::from_array_view(([1, CROP, CROP, 3], &*self.input)).map_err(inference)?;
        let outputs = self
            .landmarker
            .run(ort::inputs![input])
            .map_err(inference)?;
        let (_, presence) = output(&outputs, "Identity_1")?;
        if presence.first().is_none_or(|&logit| logit < 0.0) {
            return Ok(None);
        }
        let (_, points) = output(&outputs, "Identity")?;
        if points.len() != LANDMARKS * 3 {
            return Err(inference("the landmark model returned an unexpected shape"));
        }
        let unit = CROP as f32;
        Ok(Some(
            points
                .as_chunks::<3>()
                .0
                .iter()
                .map(|&[x, y, z]| {
                    let at = roi.to_frame(Vec2::new(x, y) / unit - 0.5);
                    Vec3::new(at.x, at.y, z / unit * roi.size.x)
                })
                .collect(),
        ))
    }

    fn blend(
        &mut self,
        landmarks: &[Vec3],
    ) -> Result<[f32; ARKIT_BLEND_SHAPES.len()], TrackingError> {
        self.input.clear();
        self.input.extend(
            BLEND_SHAPE_LANDMARKS
                .iter()
                .flat_map(|&i| [landmarks[i].x, landmarks[i].y]),
        );
        let input = TensorRef::from_array_view(([1, BLEND_SHAPE_LANDMARKS.len(), 2], &*self.input))
            .map_err(inference)?;
        let outputs = self
            .blend_shapes
            .run(ort::inputs![input])
            .map_err(inference)?;
        let (_, scores) = output(&outputs, "StatefulPartitionedCall:0")?;
        // The model leads with a neutral score, then every shape but the
        // tongue's, in ARKit's own order.
        let mut out = [0.0; ARKIT_BLEND_SHAPES.len()];
        for (slot, &score) in out.iter_mut().zip(scores.iter().skip(1)) {
            *slot = score.clamp(0.0, 1.0);
        }
        Ok(out)
    }
}

fn output<'o>(
    outputs: &'o ort::session::SessionOutputs<'_>,
    name: &str,
) -> Result<(&'o ort::value::Shape, &'o [f32]), TrackingError> {
    outputs
        .get(name)
        .ok_or_else(|| inference(format!("the model has no output {name:?}")))?
        .try_extract_tensor::<f32>()
        .map_err(inference)
}

/// Where to look for the face next: the square around its landmarks, half
/// again as large and turned to level the eyes.
fn next_roi(landmarks: &[Vec3]) -> Roi {
    let (mut min, mut max) = (Vec2::MAX, Vec2::MIN);
    for point in landmarks {
        min = min.min(point.truncate());
        max = max.max(point.truncate());
    }
    let size = max - min;
    let eyes = (landmarks[EYE_CORNERS.1] - landmarks[EYE_CORNERS.0]).truncate();
    Roi {
        center: (min + max) / 2.0,
        size: Vec2::splat(size.x.max(size.y) * 1.5),
        rotation: eyes.y.atan2(eyes.x),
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
