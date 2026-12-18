//! A tracked face as the humanoid standard's controls.

use catchlight_extension_humanoid::{ARKIT_BLEND_SHAPES, ControlValues, controls_from_arkit};
use glam::{Vec2, Vec3};

use crate::Face;

/// The head turn, in radians, that a head control reads as its full ±1.
pub const FULL_HEAD_TURN: f32 = std::f32::consts::FRAC_PI_6;
/// The head's travel, in centimetres, that a body move control reads as its
/// full ±1.
pub const FULL_BODY_MOVE: f32 = 15.0;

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

/// The body's move from the head's travel, in centimetres from where it
/// rests by the performer's own sides: x toward their left, y up. A face
/// tracker sees no torso, so the sway the head shows is the body's.
/// `mirrored` as for [`performer_controls`].
#[must_use]
pub fn body_controls(travel: Vec2, mirrored: bool) -> ControlValues {
    let side = if mirrored { -1.0 } else { 1.0 };
    let mut controls = ControlValues::new();
    controls.set("body_move_x", side * travel.x / FULL_BODY_MOVE);
    controls.set("body_move_y", travel.y / FULL_BODY_MOVE);
    controls
}

/// What tracking saw of a face in one frame, by the performer's own sides,
/// without its landmarks: what a recording of the performance keeps.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackedFace {
    /// Coefficients 0..1 in the order of [`ARKIT_BLEND_SHAPES`].
    pub blend_shapes: [f32; ARKIT_BLEND_SHAPES.len()],
    pub head: Option<HeadTurn>,
    /// Where the head is, in centimetres from the camera: x toward the
    /// performer's left, y up, z toward the camera.
    pub position: Option<Vec3>,
}

impl TrackedFace {
    /// The coefficient of the blend shape with this `ARKit` name; 0 for any
    /// other name.
    #[must_use]
    pub fn blend_shape(&self, name: &str) -> f32 {
        ARKIT_BLEND_SHAPES
            .iter()
            .position(|&shape| shape == name)
            .map_or(0.0, |i| self.blend_shapes[i])
    }

    /// The controls this face holds, by [`performer_controls`].
    #[must_use]
    pub fn controls(&self, mirrored: bool) -> ControlValues {
        performer_controls(|name| self.blend_shape(name), self.head, mirrored)
    }
}

impl Face {
    /// What a recording keeps of this face.
    #[must_use]
    pub fn tracked(&self) -> TrackedFace {
        // The camera sees the performer's left on the image's right, and
        // their tilt to the left as clockwise.
        TrackedFace {
            blend_shapes: self.blend_shapes,
            head: self.head.map(|head| HeadTurn {
                yaw: head.yaw(),
                pitch: head.pitch(),
                roll: -head.roll(),
            }),
            position: self.head.map(|head| head.translation),
        }
    }

    /// The controls this face holds, by [`performer_controls`].
    #[must_use]
    pub fn controls(&self, mirrored: bool) -> ControlValues {
        self.tracked().controls(mirrored)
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
                translation: Vec3::ZERO,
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

    #[test]
    fn a_head_that_travels_moves_the_body_and_its_reflection_the_other_way() {
        let travel = Vec2::new(FULL_BODY_MOVE / 2.0, -FULL_BODY_MOVE);
        let own = body_controls(travel, false);
        assert_eq!(own.get("body_move_x"), Some(0.5));
        assert_eq!(own.get("body_move_y"), Some(-1.0));
        let reflection = body_controls(travel * 3.0, true);
        assert_eq!(reflection.get("body_move_x"), Some(-1.0));
        assert_eq!(reflection.get("body_move_y"), Some(-1.0));
    }

    #[test]
    fn a_recorded_face_holds_the_controls_its_face_held() {
        let performer = face(
            &[("jawOpen", 0.6)],
            Mat3::from_rotation_y(FULL_HEAD_TURN / 4.0),
        );
        let kept = performer.tracked();
        assert_eq!(kept.blend_shape("jawOpen"), 0.6);
        assert_eq!(kept.position, Some(Vec3::ZERO));
        assert_eq!(kept.controls(false), performer.controls(false));
        assert!((kept.controls(false).get("head_yaw").unwrap() - 0.25).abs() < 1e-5);
    }
}
