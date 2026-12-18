use std::time::Duration;

/// `height` is in world units; width follows the target's aspect. Distinct
/// from the wire camera because this crate must not depend on the protocol.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Framing {
    pub center: glam::Vec2,
    pub height: f32,
}

impl Framing {
    #[must_use]
    pub const fn centered(height: f32) -> Self {
        Self {
            center: glam::Vec2::ZERO,
            height,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraEasing {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
}

impl CameraEasing {
    const fn progress(self, t: f64) -> f64 {
        match self {
            Self::Linear => t,
            Self::EaseIn => t * t,
            Self::EaseOut => t * (2.0 - t),
            Self::EaseInOut => t * t * (3.0 - 2.0 * t),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CameraTransition {
    pub duration: Duration,
    pub easing: CameraEasing,
}

#[derive(Debug, Clone, Copy)]
enum Path {
    World,
    Fit,
}

impl Default for CameraTransition {
    fn default() -> Self {
        Self {
            duration: Duration::from_millis(1200),
            easing: CameraEasing::EaseInOut,
        }
    }
}

impl CameraTransition {
    pub const CUT: Self = Self {
        duration: Duration::ZERO,
        easing: CameraEasing::Linear,
    };

    /// Eased fraction shared by framing and scene camera controls.
    #[must_use]
    pub fn progress(self, elapsed: f64) -> f64 {
        if self.duration.is_zero() || self.duration.as_secs_f64() - elapsed < 0.5e-9 {
            return 1.;
        }
        self.easing
            .progress((elapsed / self.duration.as_secs_f64()).max(0.))
    }

    /// The framing at an elapsed time in seconds. Both heights must be positive.
    /// Interpolate in log space so doubling and halving take the same time.
    #[must_use]
    pub fn sample(self, from: Framing, to: Framing, elapsed: f64) -> Framing {
        self.interpolate(from, to, elapsed, Path::World)
    }

    /// For subject shots, keep everything visible at both endpoints in view
    /// throughout the move, assuming a fixed aspect ratio.
    #[must_use]
    pub fn sample_fit(self, from: Framing, to: Framing, elapsed: f64) -> Framing {
        self.interpolate(from, to, elapsed, Path::Fit)
    }

    fn interpolate(self, from: Framing, to: Framing, elapsed: f64, path: Path) -> Framing {
        let t = self.progress(elapsed);
        if t >= 1. {
            return to;
        }
        if t <= 0.0 {
            return from;
        }
        let ratio = f64::from(to.height) / f64::from(from.height);
        let scale = ratio.powf(t);
        // On a fit, interpolate all four frame edges by the same fraction
        // as height. A slower pan can crop the subject mid-zoom.
        let pan = match path {
            Path::Fit if from.height != to.height => (scale - 1.0) / (ratio - 1.0),
            _ => t,
        };
        Framing {
            center: from
                .center
                .as_dvec2()
                .lerp(to.center.as_dvec2(), pan)
                .as_vec2(),
            height: (f64::from(from.height) * scale) as f32,
        }
    }
}

/// A single view's framing, independent of the puppet's clock.
#[derive(Debug, Clone)]
pub struct CameraMotion {
    current: Framing,
    active: Option<Move>,
}

#[derive(Debug, Clone)]
struct Move {
    from: Framing,
    to: Framing,
    transition: CameraTransition,
    path: Path,
    elapsed: f64,
}

impl CameraMotion {
    #[must_use]
    pub const fn new(framing: Framing) -> Self {
        Self {
            current: framing,
            active: None,
        }
    }

    #[must_use]
    pub const fn framing(&self) -> Framing {
        self.current
    }

    #[must_use]
    pub const fn moving(&self) -> bool {
        self.active.is_some()
    }

    /// Retarget from the last displayed framing, including during another move.
    /// An invalid destination leaves the current move untouched.
    pub fn move_to(&mut self, to: Framing, transition: CameraTransition) -> bool {
        self.start(to, transition, Path::World)
    }

    /// Like [`Self::move_to`], with the framing guarantee of
    /// [`CameraTransition::sample_fit`].
    pub fn move_to_fit(&mut self, to: Framing, transition: CameraTransition) -> bool {
        self.start(to, transition, Path::Fit)
    }

    fn start(&mut self, to: Framing, transition: CameraTransition, path: Path) -> bool {
        if !to.center.is_finite() || !to.height.is_finite() || to.height <= 0.0 {
            return false;
        }
        if transition.duration.is_zero() || self.current == to {
            *self = Self::new(to);
        } else {
            self.active = Some(Move {
                from: self.current,
                to,
                transition,
                path,
                elapsed: 0.0,
            });
        }
        true
    }

    /// Advances by seconds. Returns whether another frame is needed.
    pub fn advance(&mut self, dt: f64) -> bool {
        let Some(active) = &mut self.active else {
            return false;
        };
        active.elapsed += dt.max(0.0);
        // Frame intervals rarely divide a second exactly. Round to the
        // transition's nanosecond precision at the endpoint.
        if active.transition.duration.as_secs_f64() - active.elapsed < 0.5e-9 {
            self.current = active.to;
            self.active = None;
        } else {
            self.current =
                active
                    .transition
                    .interpolate(active.from, active.to, active.elapsed, active.path);
        }
        self.moving()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec2;

    const WIDE: Framing = Framing::centered(16.0);
    const CLOSE: Framing = Framing {
        center: Vec2::new(16.0, -8.0),
        height: 4.0,
    };
    const LINEAR: CameraTransition = CameraTransition {
        duration: Duration::from_secs(1),
        easing: CameraEasing::Linear,
    };

    #[test]
    fn pan_and_zoom_share_progress_and_zoom_is_geometric() {
        for (easing, t) in [
            (CameraEasing::Linear, 0.25),
            (CameraEasing::EaseIn, 0.0625),
            (CameraEasing::EaseOut, 0.4375),
            (CameraEasing::EaseInOut, 0.15625),
        ] {
            let transition = CameraTransition { easing, ..LINEAR };
            let quarter = transition.sample(WIDE, CLOSE, 0.25);
            assert_eq!(quarter.center, CLOSE.center * t);
            assert!((quarter.height - 16.0 * 0.25f32.powf(t)).abs() < 1e-5);
            assert_eq!(transition.sample(WIDE, CLOSE, 0.0), WIDE);
            assert_eq!(transition.sample(WIDE, CLOSE, 1.0), CLOSE);
        }
        assert_eq!(LINEAR.sample(WIDE, CLOSE, 0.5).height, 8.0);
    }

    #[test]
    fn fitting_a_corner_keeps_it_visible_throughout_a_zoom_in_or_out() {
        let close = Framing {
            center: Vec2::new(-6.0, 6.0),
            height: 4.0,
        };
        for (from, to) in [(WIDE, close), (close, WIDE)] {
            let mut camera = CameraMotion::new(from);
            assert!(camera.move_to_fit(to, LINEAR));
            for i in 1..=60 {
                camera.advance(1.0 / 60.0);
                let frame = camera.framing();
                let t = f64::from(i) / 60.0;
                assert_eq!(frame.height, LINEAR.sample(from, to, t).height);
                assert!((frame.center.x - frame.height / 2.0 + 8.0).abs() < 1e-5);
                assert!((frame.center.y + frame.height / 2.0 - 8.0).abs() < 1e-5);
            }
        }
        let pan = Framing {
            height: WIDE.height,
            ..close
        };
        assert_eq!(
            LINEAR.sample_fit(WIDE, pan, 0.5),
            LINEAR.sample(WIDE, pan, 0.5)
        );
    }

    #[test]
    fn retargeting_preserves_the_displayed_frame_and_bad_targets_leave_motion_alone() {
        let mut camera = CameraMotion::new(WIDE);
        assert!(camera.move_to(CLOSE, LINEAR));
        assert!(camera.advance(0.5));
        let mid = camera.framing();
        assert!(camera.move_to(WIDE, LINEAR));
        assert!(camera.advance(0.0));
        assert_eq!(camera.framing(), mid);
        assert!(!camera.move_to(Framing::centered(0.0), CameraTransition::CUT));
        assert!(!camera.move_to(
            Framing {
                center: Vec2::NAN,
                ..CLOSE
            },
            LINEAR
        ));
        assert!(camera.advance(0.5));
        assert_eq!(camera.framing(), LINEAR.sample(mid, WIDE, 0.5));
        assert!(camera.move_to(CLOSE, CameraTransition::CUT));
        assert!(!camera.advance(0.1));
        assert_eq!(camera.framing(), CLOSE);
    }

    #[test]
    fn sampling_is_independent_of_frame_rate_and_stops_at_the_destination() {
        for easing in [
            CameraEasing::Linear,
            CameraEasing::EaseIn,
            CameraEasing::EaseOut,
            CameraEasing::EaseInOut,
        ] {
            let transition = CameraTransition {
                easing,
                ..CameraTransition::default()
            };
            for to in [
                CLOSE,
                Framing::centered(CLOSE.height),
                Framing {
                    height: WIDE.height,
                    ..CLOSE
                },
            ] {
                for fps in [30, 60, 120] {
                    let mut camera = CameraMotion::new(WIDE);
                    assert!(camera.move_to(to, transition));
                    let steps = fps * 6 / 5;
                    for step in 1..=steps {
                        let moving = camera.advance(1.0 / f64::from(fps));
                        assert_eq!(moving, step < steps);
                        let expected =
                            transition.sample(WIDE, to, f64::from(step) / f64::from(fps));
                        assert!(camera.framing().center.distance(expected.center) < 1e-5);
                        assert!((camera.framing().height - expected.height).abs() < 1e-5);
                    }
                    assert_eq!(camera.framing(), to);
                    assert!(!camera.advance(1.0));
                }
            }
        }
    }
}
