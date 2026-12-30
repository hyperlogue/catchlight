use std::borrow::Cow;
use std::collections::BTreeMap;

/// One of the standard humanoid controls. Left and right are the character's
/// own; positive x is toward the character's left, positive y up. A yaw or a
/// roll is positive turning or tilting toward the character's left, a pitch
/// positive looking up. A gaze counts from the head, or on a model that has a
/// [`HeadGaze`](crate::HeadGaze), from where the drawing looks, by
/// [`HeadGaze::FULL`](crate::HeadGaze::FULL) degrees at 1. A leg's swing is
/// positive moving its foot toward the character's left. The arm and leg joints
/// mirror instead: at +1 a shoulder swings its arm in across the body, and an
/// elbow, a wrist, a knee or an ankle turns the piece below it toward the body's
/// middle; at -1 each turns out, away from it. A shoulder's lift is positive
/// raising it, and the arm with it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Control {
    pub name: &'static str,
    /// Uses only 0..1 rather than -1..1.
    pub one_sided: bool,
    /// Set for a control that moves the head, the body or a limb.
    pub travel: Option<Travel>,
}

/// What a control's travel counts in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TravelUnit {
    Degrees,
    /// The height of the drawn face, its forehead included, so that a length
    /// means the same on a drawing of any size.
    FaceHeights,
}

impl TravelUnit {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Degrees => "degrees",
            Self::FaceHeights => "face_heights",
        }
    }
}

/// How the standard counts the travel of a control. Each
/// [`ControlMapping`](crate::ControlMapping) says how far its own model goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Travel {
    pub unit: TravelUnit,
    /// Where -1 and +1 take a character from the auto-rig. A mapping that does
    /// not say its own takes this.
    pub usual: [f32; 2],
}

impl Control {
    #[must_use]
    pub const fn min(&self) -> f32 {
        if self.one_sided { 0.0 } else { -1.0 }
    }

    #[must_use]
    pub const fn max(&self) -> f32 {
        1.0
    }

    #[must_use]
    pub const fn clamp(&self, value: f32) -> f32 {
        value.clamp(self.min(), self.max())
    }
}

const fn two(name: &'static str) -> Control {
    Control {
        name,
        one_sided: false,
        travel: None,
    }
}

const fn turns(name: &'static str, [low, high]: [f32; 2]) -> Control {
    let travel = Travel {
        unit: TravelUnit::Degrees,
        usual: [low, high],
    };
    Control {
        travel: Some(travel),
        ..two(name)
    }
}

const fn shifts(name: &'static str, [low, high]: [f32; 2]) -> Control {
    let travel = Travel {
        unit: TravelUnit::FaceHeights,
        usual: [low, high],
    };
    Control {
        travel: Some(travel),
        ..two(name)
    }
}

const fn one(name: &'static str) -> Control {
    Control {
        name,
        one_sided: true,
        travel: None,
    }
}

/// The standard controls: the two-sided ones, then the one-sided ones.
pub const CONTROLS: [Control; 47] = [
    turns("head_yaw", [-22.0, 22.0]),
    turns("head_pitch", [-12.0, 12.0]),
    turns("head_roll", [-15.0, 15.0]),
    turns("body_yaw", [-7.5, 7.5]),
    turns("body_pitch", [-3.6, 2.5]),
    turns("body_roll", [-10.0, 10.0]),
    shifts("body_move_x", [-0.077, 0.077]),
    shifts("body_move_y", [0.0, 0.028]),
    turns("leg_left_swing", [-4.3, 4.3]),
    turns("leg_right_swing", [-4.3, 4.3]),
    shifts("shoulder_left_lift", [-0.08, 0.16]),
    shifts("shoulder_right_lift", [-0.08, 0.16]),
    turns("shoulder_left_swing", [-20.0, 20.0]),
    turns("shoulder_right_swing", [-20.0, 20.0]),
    turns("elbow_left_bend", [-12.0, 12.0]),
    turns("elbow_right_bend", [-12.0, 12.0]),
    turns("wrist_left_bend", [-6.0, 6.0]),
    turns("wrist_right_bend", [-6.0, 6.0]),
    turns("knee_left_bend", [-20.0, 20.0]),
    turns("knee_right_bend", [-20.0, 20.0]),
    turns("ankle_left_bend", [-12.0, 12.0]),
    turns("ankle_right_bend", [-12.0, 12.0]),
    two("eye_left_open"),
    two("eye_right_open"),
    two("eye_left_gaze_x"),
    two("eye_right_gaze_x"),
    two("eye_left_gaze_y"),
    two("eye_right_gaze_y"),
    two("brow_left_height"),
    two("brow_right_height"),
    two("brow_left_inner_height"),
    two("brow_right_inner_height"),
    two("mouth_smile"),
    two("mouth_width"),
    two("mouth_x"),
    one("eye_left_squint"),
    one("eye_right_squint"),
    one("cheek_left_raise"),
    one("cheek_right_raise"),
    one("cheek_puff"),
    one("mouth_open"),
    one("mouth_funnel"),
    one("mouth_press"),
    one("teeth_upper_raise"),
    one("lip_lower_drop"),
    one("tongue_out"),
    one("blush"),
];

/// The standard control named `name`; `None` for any other name.
#[must_use]
pub fn control(name: &str) -> Option<&'static Control> {
    CONTROLS.iter().find(|c| c.name == name)
}

/// The range a value for `name` is clamped to: the standard control's, or
/// -1..1 for a name outside the standard list.
#[must_use]
pub fn control_range(name: &str) -> [f32; 2] {
    control(name).map_or([-1.0, 1.0], |c| [c.min(), c.max()])
}

/// `value` within [`control_range`].
#[must_use]
pub fn clamp_control(name: &str, value: f32) -> f32 {
    match control(name) {
        Some(c) => c.clamp(value),
        None => value.clamp(-1.0, 1.0),
    }
}

/// A sparse set of control values by name. A control without a value leaves
/// its mapped param alone.
#[derive(Debug, Default, PartialEq)]
pub struct ControlValues {
    values: BTreeMap<Cow<'static, str>, f32>,
}

impl Clone for ControlValues {
    fn clone(&self) -> Self {
        Self {
            values: self.values.clone(),
        }
    }

    /// Keeps the entries both hold, so copying the same names every frame
    /// does not allocate.
    fn clone_from(&mut self, source: &Self) {
        self.values
            .retain(|name, _| source.values.contains_key(name));
        for (name, &value) in &source.values {
            match self.values.get_mut(name) {
                Some(slot) => *slot = value,
                None => {
                    self.values.insert(name.clone(), value);
                }
            }
        }
    }
}

impl ControlValues {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Clamps `value` to the control's range. A NaN is ignored.
    pub fn set(&mut self, name: &str, value: f32) {
        if value.is_nan() {
            return;
        }
        let value = clamp_control(name, value);
        match self.values.get_mut(name) {
            Some(slot) => *slot = value,
            None => {
                let key = match control(name) {
                    Some(c) => Cow::Borrowed(c.name),
                    None => Cow::Owned(name.to_owned()),
                };
                self.values.insert(key, value);
            }
        }
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<f32> {
        self.values.get(name).copied()
    }

    pub fn remove(&mut self, name: &str) -> Option<f32> {
        self.values.remove(name)
    }

    pub fn clear(&mut self) {
        self.values.clear();
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, f32)> {
        self.values.iter().map(|(k, &v)| (k.as_ref(), v))
    }
}

impl<'a> FromIterator<(&'a str, f32)> for ControlValues {
    fn from_iter<I: IntoIterator<Item = (&'a str, f32)>>(iter: I) -> Self {
        let mut out = Self::new();
        for (name, value) in iter {
            out.set(name, value);
        }
        out
    }
}
