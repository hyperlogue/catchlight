use glam::{DVec2, dvec2};

use super::frame::Anchors;
use super::layers::Rect;
use crate::ops::math::smoothstep;

macro_rules! tuning {
    ($($(#[doc = $doc:literal])* $field:ident: $default:expr,)*) => {
        /// The numbers that shape a rig's motion. Each one can be overridden
        /// by name, as `--tune <name>=<value>` on the command line.
        #[derive(Debug, Clone, PartialEq)]
        pub struct Tuning {
            $($(#[doc = $doc])* pub $field: f64,)*
        }

        impl Default for Tuning {
            fn default() -> Self {
                Self { $($field: $default,)* }
            }
        }

        impl Tuning {
            /// The names of all of them.
            pub const KEYS: &[&str] = &[$(stringify!($field)),*];

            /// Every key with its default, its accepted range and what it
            /// means, for a person choosing overrides.
            #[must_use]
            pub fn described() -> Vec<TuningKey> {
                vec![$(TuningKey {
                    key: stringify!($field),
                    default: $default,
                    range: range(stringify!($field)),
                    doc: concat!($($doc),*).trim(),
                },)*]
            }

            pub(crate) fn slot(&mut self, key: &str) -> Option<&mut f64> {
                match key {
                    $(stringify!($field) => Some(&mut self.$field),)*
                    _ => None,
                }
            }
        }
    };
}

tuning! {
    /// How far the head turns at full yaw, in degrees. One that is drawn
    /// turned goes less far on that way and farther back.
    turn_degrees: 22.0,
    /// How far it nods at full pitch, in degrees.
    nod_degrees: 12.0,
    /// How far it tilts at full roll, in degrees.
    roll_degrees: 15.0,
    /// How far hanging hair keeps upright as the head tilts, in percent.
    hair_roll_hold: 100.0,
    iris_keep_width: 5.0,
    body_roll_degrees: 10.0,
    body_turn_degrees: 30.0,
    torso_depth: 65.0,
    turn_fade: 0.5,
    turn_camera: 2.5,
    breath_lift: 1.6,
    breath_widen: 2.0,
    /// How far an iris goes in a look 45 degrees aside, as a share of the
    /// width of the eye. It stops at the eye's corners.
    gaze_x: 0.24,
    /// How far it goes in a look 45 degrees up or down, as a share of the
    /// eye's height.
    gaze_y: 0.21,
    /// Brow travel up and down, as a share of the face's half height.
    brow_lift: 0.07,
    /// Extra travel at the brow's inner end, as a share of the face's half
    /// height.
    brow_inner: 0.12,
    /// Multiplier on both brow travels.
    brow_scale: 1.0,
    /// The share of the gap between a brow and the eye that a lowered brow
    /// always keeps.
    brow_keep: 0.5,
    /// Multiplier on how far the brow comes down and the cheek up as an eye
    /// shuts, and on how far the iris then lies up.
    lid_pull: 1.0,
    /// How far the closed mouth goes from the one that is drawn, at 0, to a picture
    /// of it, at 1. Those of a mouth sheet are too small and soft for that.
    mouth_picture: 0.8,
}

/// A tuning key as [`Tuning::described`] lists it. `doc` is empty for a key
/// that is not described.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TuningKey {
    pub key: &'static str,
    pub default: f64,
    pub range: (f64, f64),
    pub doc: &'static str,
}

fn range(key: &str) -> (f64, f64) {
    match key {
        "gaze_x" | "gaze_y" | "brow_keep" | "mouth_picture" => (0.0, 1.0),
        "turn_degrees" | "nod_degrees" => (0.0, 60.0),
        "brow_scale" | "lid_pull" => (0.0, 4.0),
        _ => (f64::MIN, f64::MAX),
    }
}

/// One value that replaces a tuning, read from `name=value`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Override {
    key: &'static str,
    value: f64,
}

impl std::str::FromStr for Override {
    type Err = String;

    fn from_str(pair: &str) -> Result<Self, String> {
        let (key, value) = pair
            .split_once('=')
            .ok_or_else(|| format!("expected name=value, got {pair:?}"))?;
        let name = key.trim().replace('-', "_");
        let value: f64 = value
            .trim()
            .parse()
            .map_err(|_| format!("{name}: {value:?} is not a number"))?;
        Self::of(&name, value)
    }
}

impl Override {
    /// `value` for the tuning `key`, refused for an unknown key or a value
    /// outside its range.
    pub fn of(key: &str, value: f64) -> Result<Self, String> {
        let key = Tuning::KEYS
            .iter()
            .find(|k| **k == key)
            .ok_or_else(|| format!("no tuning {key:?}; one of {}", Tuning::KEYS.join(", ")))?;
        let (lo, hi) = range(key);
        if !(lo..=hi).contains(&value) {
            return Err(format!("{key}={value} is outside {lo}..={hi}"));
        }
        Ok(Self { key, value })
    }
}

impl Tuning {
    /// Replaces each value that `overrides` has another one for.
    pub fn apply(&mut self, overrides: &[Override]) {
        for o in overrides {
            if let Some(slot) = self.slot(o.key) {
                *slot = o.value;
            }
        }
    }
}

/// How much farther to the side a place of an iris in `region` lies, so that it
/// keeps some of its width as the eye narrows in a turn.
#[must_use]
pub fn iris_widens(region: &Rect, x: f64, far: bool, yaw: f64, t: &Tuning) -> f64 {
    let keep = if far { 1.0 } else { 0.2 } * t.iris_keep_width / 100.0;
    (x - region.cx()) * keep * yaw.abs()
}

/// The steps back to where a tilt took something from. Each leaves less than two
/// thirds of the way.
const BEFORE: usize = 32;

/// A tilt of the head about `pivot`. What hangs below the chin turns less, the
/// lower it is, and from `reach` below by a share of `hold` less.
#[derive(Debug, Clone, Copy)]
pub struct HeadRoll {
    pub pivot: DVec2,
    pub chin_y: f64,
    pub reach: f64,
    pub degrees: f64,
    pub hold: f64,
}

impl HeadRoll {
    fn turn(&self, y: f64) -> DVec2 {
        let weight = smoothstep((y - self.chin_y) / self.reach.max(1.0)) * self.hold;
        DVec2::from_angle(-(self.degrees.to_radians() * (1.0 - weight)))
    }

    /// Where it takes `p`.
    #[must_use]
    pub fn place(&self, p: DVec2) -> DVec2 {
        self.pivot + self.turn(p.y).rotate(p - self.pivot)
    }

    /// The place that it takes to `q`.
    #[must_use]
    pub fn before(&self, q: DVec2) -> DVec2 {
        let back = |y: f64| self.turn(y) * dvec2(1.0, -1.0);
        (0..BEFORE).fold(q, |p, _| self.pivot + back(p.y).rotate(q - self.pivot))
    }
}

#[must_use]
pub fn breath(
    p: DVec2,
    a: &Anchors,
    centre_x: f64,
    half_width: f64,
    amount: f64,
    t: &Tuning,
) -> DVec2 {
    let length = a.waist_y - a.shoulder_y;
    let rise = smoothstep((a.waist_y - p.y) / length);
    let chest_y = a.shoulder_y + length * 0.3;
    let chest = rise * (-((p.y - chest_y) / (length * 0.45)).powi(2)).exp();
    let across = (p.x - centre_x).clamp(-half_width, half_width);
    let lateral = smoothstep(across.abs() / half_width.max(1.0));
    let shoulder = lateral * (-((p.y - a.shoulder_y) / (length * 0.32)).powi(2)).exp();
    p + amount / 100.0
        * dvec2(
            across * t.breath_widen * chest,
            -t.breath_lift * length * (rise + 0.25 * shoulder),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::frame::{measure, tests::portrait};

    /// With the chin at the height of `pivot`.
    fn roll(pivot: DVec2, degrees: f64, hold: f64) -> HeadRoll {
        HeadRoll {
            pivot,
            chin_y: pivot.y,
            reach: 30.0,
            degrees,
            hold,
        }
    }

    fn close(a: DVec2, b: DVec2) {
        assert!((a - b).length() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn overrides_replace_named_values_within_bounds() {
        let parse = |pair: &str| pair.parse::<Override>();
        let overrides = [
            parse("gaze-x=0.25").unwrap(),
            parse("turn_degrees = 18").unwrap(),
        ];
        let mut tuning = Tuning::default();
        tuning.apply(&overrides);
        assert_eq!((tuning.gaze_x, tuning.turn_degrees), (0.25, 18.0));
        assert_eq!(tuning.gaze_y, Tuning::default().gaze_y);
        assert!(parse("brow-keep=7").is_err());
        assert!(parse("nope=1").is_err());
        assert!(parse("gaze-y").is_err());
        assert!(parse("turn_degrees=nan").is_err());
    }

    #[test]
    fn nothing_moves_at_rest() {
        let a = measure(&portrait()).unwrap();
        let t = Tuning::default();
        for p in [dvec2(130.0, 60.0), dvec2(180.0, 140.0), dvec2(90.0, 170.0)] {
            for moved in [
                dvec2(iris_widens(&a.face, p.x, true, 0.0, &t), 0.0),
                breath(p, &a, 150.0, 40.0, 0.0, &t) - p,
                roll(dvec2(150.0, 160.0), 0.0, 0.8).place(p) - p,
            ] {
                close(moved, DVec2::ZERO);
            }
        }
    }

    #[test]
    fn a_head_rolls_about_its_chin_and_hanging_hair_stays() {
        let pivot = dvec2(10.0, 20.0);
        let up = dvec2(10.0, 0.0);
        close(roll(pivot, 90.0, 0.8).place(up), dvec2(-10.0, 20.0));
        let down = dvec2(10.0, 60.0);
        close(roll(pivot, 90.0, 1.0).place(down), down);
    }

    #[test]
    fn a_tilt_can_be_taken_back() {
        for degrees in [-15.0, 15.0] {
            let roll = roll(dvec2(150.0, 160.0), degrees, 1.0);
            for p in [dvec2(130.0, 60.0), dvec2(180.0, 175.0), dvec2(120.0, 210.0)] {
                let back = roll.before(roll.place(p));
                assert!(back.distance(p) < 1e-3, "{p} {back}");
            }
        }
    }
}
