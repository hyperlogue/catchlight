//! A tracked face as the humanoid standard's controls.

use catchlight_extension_humanoid::{ARKIT_BLEND_SHAPES, ControlValues, controls_from_arkit};

use crate::Face;

/// The head turn, in radians, that a head control reads as its full ±1.
pub const FULL_HEAD_TURN: f32 = std::f32::consts::FRAC_PI_6;

/// The blend shape on the face's other side; `name` itself for one that has
/// no side.
fn across(name: &str) -> &str {
    let other = |side: &str, to: &str| {
        let stem = name.strip_suffix(side)?;
        ARKIT_BLEND_SHAPES
            .iter()
            .copied()
            .find(|shape| shape.strip_suffix(to) == Some(stem))
    };
    other("Left", "Right")
        .or_else(|| other("Right", "Left"))
        .unwrap_or(name)
}

/// A head's turn, in radians, by the performer's own sides: yaw and roll
/// positive turning or tilting toward their left, pitch positive looking up.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HeadTurn {
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
}

/// The controls a tracked performer holds: their blend shapes, which `shape`
/// looks up by `ARKit` name, through [`controls_from_arkit`], and their head
/// turn as the three head controls, full at [`FULL_HEAD_TURN`]. `mirrored`
/// poses the character as the performer's reflection, their left its right,
/// the way a performer watching their own character expects.
pub fn performer_controls(
    shape: impl Fn(&str) -> f32,
    head: Option<HeadTurn>,
    mirrored: bool,
) -> ControlValues {
    let mut controls =
        controls_from_arkit(|name| shape(if mirrored { across(name) } else { name }));
    if let Some(head) = head {
        let side = if mirrored { -1.0 } else { 1.0 };
        controls.set("head_yaw", side * head.yaw / FULL_HEAD_TURN);
        controls.set("head_pitch", head.pitch / FULL_HEAD_TURN);
        controls.set("head_roll", side * head.roll / FULL_HEAD_TURN);
    }
    controls
}

impl Face {
    /// The controls this face holds, by [`performer_controls`].
    #[must_use]
    pub fn controls(&self, mirrored: bool) -> ControlValues {
        // The camera sees the performer's left on the image's right, and
        // their tilt to the left as clockwise.
        let head = self.head.map(|head| HeadTurn {
            yaw: head.yaw(),
            pitch: head.pitch(),
            roll: -head.roll(),
        });
        performer_controls(|name| self.blend_shape(name), head, mirrored)
    }
}

#[cfg(test)]
mod tests {
    use glam::Mat3;

    use super::*;
    use crate::HeadPose;

    fn face(shapes: &[(&str, f32)], rotation: Mat3) -> Face {
        let mut blend_shapes = [0.0; ARKIT_BLEND_SHAPES.len()];
        for &(name, value) in shapes {
            let i = ARKIT_BLEND_SHAPES.iter().position(|&s| s == name).unwrap();
            blend_shapes[i] = value;
        }
        Face {
            landmarks: Vec::new(),
            blend_shapes,
            head: Some(HeadPose {
                rotation,
                translation: glam::Vec3::ZERO,
            }),
        }
    }

    #[test]
    fn every_sided_shape_has_one_across_and_unsided_ones_stay() {
        for shape in ARKIT_BLEND_SHAPES {
            let other = across(shape);
            assert_eq!(across(other), shape);
            assert_eq!(
                other == shape,
                !shape.ends_with("Left") && !shape.ends_with("Right")
            );
        }
    }

    #[test]
    fn a_mirrored_face_swaps_sides_and_turns_the_other_way() {
        // The performer winks their left eye and turns to their own left,
        // which is the image's right.
        let turned = Mat3::from_rotation_y(FULL_HEAD_TURN / 2.0);
        let performer = face(&[("eyeBlinkLeft", 1.0)], turned);

        let own = performer.controls(false);
        assert_eq!(own.get("eye_left_open"), Some(-1.0));
        assert_eq!(own.get("eye_right_open"), Some(0.0));
        assert!((own.get("head_yaw").unwrap() - 0.5).abs() < 1e-5);

        let reflection = performer.controls(true);
        assert_eq!(reflection.get("eye_left_open"), Some(0.0));
        assert_eq!(reflection.get("eye_right_open"), Some(-1.0));
        assert!((reflection.get("head_yaw").unwrap() + 0.5).abs() < 1e-5);
    }
}
