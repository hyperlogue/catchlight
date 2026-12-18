//! A performer's controls followed frame by frame into the pose a puppet
//! takes.

use std::collections::BTreeMap;

use catchlight_extension_humanoid::ControlValues;

use crate::OneEuro;

/// Head turns and the body's move are steadied hard at rest; the face
/// follows faster.
const HEAD: OneEuro = OneEuro::new(1.0, 0.6);
const FACE: OneEuro = OneEuro::new(1.5, 1.0);
/// The share of a pose kept each thirtieth of a second once the face is
/// lost, so the puppet settles to rest instead of snapping there.
const LOST_DECAY: f32 = 0.85;
/// A control eased this close to rest is let go.
const AT_REST: f32 = 0.01;

/// The pose tracking gives a puppet, from the controls seen in each frame:
/// each control steadied by a One Euro filter, all but an eye's opening,
/// since a blink is over in a few frames; and once the face is lost, eased
/// back to rest.
#[derive(Debug, Clone, Default)]
pub struct Steady {
    filters: BTreeMap<String, OneEuro>,
    pose: ControlValues,
}

impl Steady {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The pose after a face holding `seen`, `dt` seconds after the frame
    /// before.
    pub fn see(&mut self, seen: &ControlValues, dt: f32) -> &ControlValues {
        self.pose.clear();
        for (name, value) in seen.iter() {
            let value = if name.ends_with("_open") {
                value
            } else {
                let kind = if name.starts_with("head_") || name.starts_with("body_") {
                    HEAD
                } else {
                    FACE
                };
                self.filters
                    .entry(name.to_owned())
                    .or_insert(kind)
                    .filter(value, dt)
            };
            self.pose.set(name, value);
        }
        &self.pose
    }

    /// The pose after a frame with no face, `dt` seconds after the frame
    /// before: what it held eased toward rest, the smoothing forgotten.
    pub fn lose(&mut self, dt: f32) -> &ControlValues {
        let kept = LOST_DECAY.powf(dt * 30.0);
        let fading: Vec<(String, f32)> = self
            .pose
            .iter()
            .map(|(name, value)| (name.to_owned(), value * kept))
            .collect();
        self.pose.clear();
        for (name, value) in fading.iter().filter(|(_, value)| value.abs() > AT_REST) {
            self.pose.set(name, *value);
        }
        self.filters.clear();
        &self.pose
    }

    #[must_use]
    pub const fn pose(&self) -> &ControlValues {
        &self.pose
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(name: &str, value: f32) -> ControlValues {
        let mut controls = ControlValues::new();
        controls.set(name, value);
        controls
    }

    #[test]
    fn a_turn_is_steadied_and_a_blink_passes_at_once() {
        let mut steady = Steady::new();
        steady.see(&held("head_yaw", 0.0), 0.0);
        let turned = steady.see(&held("head_yaw", 1.0), 1.0 / 30.0);
        let yaw = turned.get("head_yaw").unwrap();
        assert!(yaw > 0.0 && yaw < 0.7, "a sudden turn reads {yaw}");

        steady.see(&held("eye_left_open", 0.0), 0.0);
        let shut = steady.see(&held("eye_left_open", -1.0), 1.0 / 30.0);
        assert_eq!(shut.get("eye_left_open"), Some(-1.0));
    }

    #[test]
    fn a_lost_face_settles_to_rest_and_is_followed_afresh() {
        let mut steady = Steady::new();
        steady.see(&held("mouth_smile", 0.8), 0.0);
        let fading = steady.lose(1.0 / 30.0).get("mouth_smile").unwrap();
        assert!((fading - 0.8 * LOST_DECAY).abs() < 1e-5);
        for _ in 0..60 {
            steady.lose(1.0 / 30.0);
        }
        assert!(steady.pose().is_empty());

        let found = steady.see(&held("mouth_smile", 0.5), 1.0 / 30.0);
        assert_eq!(found.get("mouth_smile"), Some(0.5));
    }
}
