//! Eyes and a head that turn to look at something: [`Gaze`].

use catchlight_core::Vec2;
use serde::{Deserialize, Serialize};

use crate::{ControlValues, Humanoid};

/// Seconds for the eyes to close two thirds of the way to where they look.
const EYES_SECONDS: f32 = 0.06;
/// The head follows the eyes, and more slowly.
const HEAD_SECONDS: f32 = 0.25;
/// How far the head turns when the eyes are turned all the way, as a share
/// of its control's range: the eyes do most of the looking.
const HEAD_YAW: f32 = 0.45;
const HEAD_PITCH: f32 = 0.3;
/// Closer than this to where it is going, a turn has arrived.
const ARRIVED: f32 = 1e-3;

const EYES: [(&str, &str); 2] = [
    ("eye_left_gaze_x", "eye_left_gaze_y"),
    ("eye_right_gaze_x", "eye_right_gaze_y"),
];

/// Where the head points with its yaw and with its pitch at -1 and at +1, by
/// the gaze that looks the same way. A model whose eyes hold their aim as its
/// head turns has it: with a gaze of 0 they look on where the drawing does. The
/// eyes of any other model are set in its head, and a gaze counts from there.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeadGaze {
    pub yaw: [f32; 2],
    pub pitch: [f32; 2],
}

impl HeadGaze {
    /// How far a gaze of 1 looks from where the drawing does, in degrees.
    pub const FULL: f32 = 45.0;
    /// The gaze of 30 degrees, which a tracker and [`Gaze::look`] count as 1.
    pub(crate) const LOOK: f32 = 30.0 / Self::FULL;

    pub(crate) fn is_finite(&self) -> bool {
        self.yaw.iter().chain(&self.pitch).all(|v| v.is_finite())
    }
}

/// Makes a tracked gaze, which counts from the head, one that counts from where
/// the drawing looks.
pub fn add_head(controls: &mut ControlValues) {
    let [yaw, pitch] = ["head_yaw", "head_pitch"].map(|name| controls.get(name).unwrap_or(0.0));
    for (x, y) in EYES {
        for (name, turn) in [(x, yaw), (y, pitch)] {
            if let Some(gaze) = controls.get(name) {
                controls.set(name, (gaze + turn) * HeadGaze::LOOK);
            }
        }
    }
}

/// Where a character looks, eased so that the eyes dart and the head
/// follows. Never written to the model: [`Self::pose`] gives a frame's
/// controls its values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gaze {
    toward: Option<Vec2>,
    eyes: Vec2,
    head: Vec2,
    head_turn: f32,
}

impl Default for Gaze {
    fn default() -> Self {
        Self {
            toward: None,
            eyes: Vec2::ZERO,
            head: Vec2::ZERO,
            head_turn: 1.0,
        }
    }
}

impl Gaze {
    /// How far the head turns after the eyes, against how far it turns by
    /// itself: 1 until set, and 0 leaves the looking to the eyes. A NaN is
    /// taken as 1 and a negative amount as 0.
    pub const fn set_head_turn(&mut self, amount: f32) {
        self.head_turn = if amount.is_nan() {
            1.0
        } else {
            amount.max(0.0)
        };
    }

    /// Looks toward `offset` from straight ahead: x toward the character's
    /// left and y up, each -1..1, where 1 is as far as the eyes turn, or 30
    /// degrees where they hold their aim. `None` looks ahead again. A NaN is
    /// taken as straight ahead.
    pub fn look(&mut self, offset: Option<Vec2>) {
        self.toward = offset.map(|offset| {
            let axis = |v: f32| if v.is_nan() { 0.0 } else { v.clamp(-1.0, 1.0) };
            Vec2::new(axis(offset.x), axis(offset.y))
        });
    }

    /// Moves the eyes and the head on by `dt` seconds. Returns whether
    /// either has further to turn.
    pub fn step(&mut self, dt: f32) -> bool {
        let goal = self.toward.unwrap_or(Vec2::ZERO);
        let mut moving = false;
        for (at, seconds) in [
            (&mut self.eyes, EYES_SECONDS),
            (&mut self.head, HEAD_SECONDS),
        ] {
            if dt > 0.0 {
                *at += (goal - *at) * (1.0 - (-dt / seconds).exp());
            }
            if (goal - *at).abs().max_element() < ARRIVED {
                *at = goal;
            } else {
                moving = true;
            }
        }
        moving
    }

    /// Whether it looks straight ahead and has finished turning there, so
    /// that [`Self::pose`] gives nothing.
    #[must_use]
    pub fn is_ahead(&self) -> bool {
        self.toward.is_none() && self.eyes == Vec2::ZERO && self.head == Vec2::ZERO
    }

    /// Gives `controls` the gaze of both eyes and the head's yaw and pitch,
    /// each as `humanoid` takes it and only where it has no value yet:
    /// tracking, or a program's own value, wins.
    pub fn pose(&self, humanoid: &Humanoid, controls: &mut ControlValues) {
        if self.is_ahead() {
            return;
        }
        let mut give = |name: &str, value: f32| {
            if controls.get(name).is_none() {
                controls.set(name, value);
            }
        };
        let eyes = self.eyes * humanoid.full_look();
        for (x, y) in EYES {
            give(x, eyes.x);
            give(y, eyes.y);
        }
        let turn = |share: f32| (share * self.head_turn).clamp(-1.0, 1.0);
        give("head_yaw", turn(self.head.x * HEAD_YAW));
        give("head_pitch", turn(self.head.y * HEAD_PITCH));
    }
}
