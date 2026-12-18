//! Head pose from face landmarks, by `MediaPipe`'s face geometry method: lift
//! the landmarks into a metric camera space and fit the canonical face onto
//! them.
#![cfg_attr(
    not(all(feature = "models", not(target_arch = "wasm32"))),
    expect(
        dead_code,
        reason = "only the face tracker fits a head to its landmarks"
    )
)]

use glam::{DMat3, DVec3, Mat3, Vec3};

use crate::canonical::BASIS;

/// The camera `MediaPipe` assumes when none is calibrated.
const VERTICAL_FOV_DEGREES: f64 = 63.0;
const NEAR: f64 = 1.0;
/// The landmarks that carry the face surface; the rest are irises.
const SURFACE: usize = 468;

/// Where a head is and how it is turned, in camera space: x toward the
/// image's right, y up, z toward the camera, the camera at the origin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeadPose {
    /// The head's turn from facing the camera squarely.
    pub rotation: Mat3,
    /// Centimetres, for a camera with `MediaPipe`'s default field of view.
    pub translation: Vec3,
}

impl HeadPose {
    /// Radians, positive turning toward the image's right.
    #[must_use]
    pub fn yaw(&self) -> f32 {
        let forward = self.rotation.z_axis;
        forward.x.atan2(forward.z)
    }

    /// Radians, positive looking up.
    #[must_use]
    pub fn pitch(&self) -> f32 {
        let forward = self.rotation.z_axis;
        forward.y.atan2(forward.x.hypot(forward.z))
    }

    /// Radians, positive tilting counterclockwise in the image.
    #[must_use]
    pub fn roll(&self) -> f32 {
        self.rotation.x_axis.y.atan2(self.rotation.y_axis.y)
    }
}

/// A similarity transform: `scale * rotation * p + translation`.
#[derive(Debug, Clone, Copy)]
struct Fit {
    rotation: DMat3,
    scale: f64,
    translation: DVec3,
}

/// The rotation nearest `m`, its polar factor. `None` for a matrix that
/// mirrors or flattens, which no head pose produces.
fn nearest_rotation(m: DMat3) -> Option<DMat3> {
    let det = m.determinant();
    if !det.is_finite() || det <= 1e-12 {
        return None;
    }
    let mut r = m * det.cbrt().recip();
    for _ in 0..32 {
        let next = (r + r.inverse().transpose()) * 0.5;
        let moved = (next - r)
            .to_cols_array()
            .iter()
            .map(|v| v.abs())
            .sum::<f64>();
        r = next;
        if moved < 1e-12 {
            break;
        }
    }
    r.is_finite().then_some(r)
}

/// The weighted least-squares similarity carrying the canonical face's basis
/// landmarks onto `targets`, one per basis entry.
fn fit(targets: &[DVec3; BASIS.len()]) -> Option<Fit> {
    let basis = BASIS.map(|(_, weight, p)| (weight, DVec3::from_array(p)));
    let total: f64 = basis.iter().map(|(w, _)| w).sum();
    let center = basis.iter().map(|&(w, p)| p * w).sum::<DVec3>() / total;

    let mut design = DMat3::ZERO;
    for (&(w, source), &target) in basis.iter().zip(targets) {
        let d = (source - center) * w;
        design += DMat3::from_cols(target * d.x, target * d.y, target * d.z);
    }
    let rotation = nearest_rotation(design)?;

    let (mut numerator, mut denominator) = (0.0, 0.0);
    for (&(w, source), &target) in basis.iter().zip(targets) {
        numerator += w * (rotation * (source - center)).dot(target);
        denominator += w * (source - center).dot(source);
    }
    let scale = numerator / denominator;
    if !scale.is_finite() || scale <= 1e-9 {
        return None;
    }
    let translation = basis
        .iter()
        .zip(targets)
        .map(|(&(w, source), &target)| (target - rotation * source * scale) * w)
        .sum::<DVec3>()
        / total;
    Some(Fit {
        rotation,
        scale,
        translation,
    })
}

/// The pose of the face whose `landmarks` are in frame pixels, x right and y
/// down, with z in the same unit and smaller toward the camera. `None` when
/// the landmarks do not describe a face.
pub fn head_pose(landmarks: &[Vec3], width: u32, height: u32) -> Option<HeadPose> {
    if landmarks.len() < SURFACE || width == 0 || height == 0 {
        return None;
    }
    let (w, h) = (f64::from(width), f64::from(height));
    let near_height = 2.0 * NEAR * (VERTICAL_FOV_DEGREES.to_radians() / 2.0).tan();
    let near_width = near_height * w / h;
    // On the near plane, y up; depth keeps the scale of x.
    let on_near_plane = |p: Vec3| {
        DVec3::new(
            (f64::from(p.x) / w - 0.5) * near_width,
            (0.5 - f64::from(p.y) / h) * near_height,
            f64::from(p.z) / w * near_width,
        )
    };
    let depth_offset = landmarks[..SURFACE]
        .iter()
        .map(|&p| on_near_plane(p).z)
        .sum::<f64>()
        / SURFACE as f64;
    let screen = BASIS.map(|(i, ..)| on_near_plane(landmarks[i]));

    // The model's depth is relative and unscaled. A first fit against the
    // flat projection sizes the face, which places it in depth; a second,
    // after unprojecting at that depth, corrects the size.
    let unproject = |scale: f64| {
        screen.map(|p| {
            let z = (p.z - depth_offset + NEAR) / scale;
            DVec3::new(p.x * z / NEAR, p.y * z / NEAR, -z)
        })
    };
    let first = fit(&screen.map(|p| DVec3::new(p.x, p.y, -p.z)))?.scale;
    let second = fit(&unproject(first))?.scale;
    let pose = fit(&unproject(first * second))?;
    Some(HeadPose {
        rotation: pose.rotation.as_mat3(),
        translation: pose.translation.as_vec3(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fit_recovers_the_transform_that_placed_the_face() {
        let rotation = DMat3::from_euler(glam::EulerRot::YXZ, 0.4, -0.2, 0.1);
        let translation = DVec3::new(3.0, -2.0, -50.0);
        let targets = BASIS.map(|(_, _, p)| rotation * DVec3::from_array(p) * 1.3 + translation);
        let got = fit(&targets).unwrap();
        assert!((got.scale - 1.3).abs() < 1e-9);
        assert!((got.translation - translation).length() < 1e-9);
        assert!(got.rotation.abs_diff_eq(rotation, 1e-9));
    }

    #[test]
    fn a_mirrored_face_has_no_pose() {
        let targets = BASIS.map(|(_, _, p)| DVec3::new(-p[0], p[1], p[2]));
        assert!(fit(&targets).is_none());
    }
}
