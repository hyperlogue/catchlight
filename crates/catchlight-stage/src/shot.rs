//! The shot: the size of the frames the show hands to streaming software,
//! and how its camera frames the puppet in them.

use std::collections::BTreeMap;
use std::sync::Arc;

use catchlight_core::Model;
use catchlight_core::geometry::{Bounds2, EvaluatedGeometry, GeometryError};
use catchlight_extension_humanoid::{Body, Humanoid, Landmark, Zone, is_custom_key};
use catchlight_wgpu::Framing;
use glam::Vec2;

/// A frame size streaming software commonly takes, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolution {
    pub name: &'static str,
    pub width: u32,
    pub height: u32,
}

pub const RESOLUTIONS: [Resolution; 4] = [
    Resolution {
        name: "1920×1080",
        width: 1920,
        height: 1080,
    },
    Resolution {
        name: "1280×720",
        width: 1280,
        height: 720,
    },
    Resolution {
        name: "1080×1920 portrait",
        width: 1080,
        height: 1920,
    },
    Resolution {
        name: "1080×1080 square",
        width: 1080,
        height: 1080,
    },
];

const ZOOM_RANGE: (f32, f32) = (0.25, 8.0);

/// What a shot frames, from the model's marked zones and landmarks.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Subject {
    /// The marked head.
    Head,
    /// From the crown down to the chest landmark.
    Bust,
    /// From the crown down to the waist landmark.
    WaistUp,
    /// The marked full body, or every part.
    FullBody,
    /// A zone under the author's own key.
    Custom(Arc<str>),
}

impl Subject {
    /// Every subject a model can have without an author's own zones.
    pub const STANDARD: [Self; 4] = [Self::Head, Self::Bust, Self::WaistUp, Self::FullBody];
}

/// Where each subject lies in one pose; `None` for one the model does not
/// mark enough to find.
#[derive(Debug, Clone, PartialEq)]
pub struct Subjects {
    pub head: Option<Bounds2>,
    pub bust: Option<Bounds2>,
    pub waist_up: Option<Bounds2>,
    pub full_body: Option<Bounds2>,
    /// The author's own zones that draw something, by key.
    pub custom: BTreeMap<Arc<str>, Bounds2>,
}

impl Subjects {
    pub fn measure(model: &Model, geometry: &EvaluatedGeometry) -> Result<Self, GeometryError> {
        let mut custom = BTreeMap::new();
        if let Ok(humanoid) = model.extension::<Humanoid>() {
            for (key, _) in humanoid.zones().filter(|(key, _)| is_custom_key(key)) {
                if let Some(bounds) = Body::zone_named(model, geometry, key)? {
                    custom.insert(key.into(), bounds);
                }
            }
        }
        Ok(Self {
            custom,
            head: Self::measure_one(model, geometry, &Subject::Head)?,
            bust: Self::measure_one(model, geometry, &Subject::Bust)?,
            waist_up: Self::measure_one(model, geometry, &Subject::WaistUp)?,
            full_body: Self::measure_one(model, geometry, &Subject::FullBody)?,
        })
    }

    /// Measures only `subject`, for a camera that follows it every frame.
    pub fn measure_one(
        model: &Model,
        geometry: &EvaluatedGeometry,
        subject: &Subject,
    ) -> Result<Option<Bounds2>, GeometryError> {
        match subject {
            Subject::Head => Body::zone(model, geometry, Zone::Head),
            Subject::Bust => Body::head_down_to(model, geometry, Landmark::Chest),
            Subject::WaistUp => Body::head_down_to(model, geometry, Landmark::Waist),
            Subject::FullBody => Body::zone(model, geometry, Zone::FullBody),
            Subject::Custom(key) => Body::zone_named(model, geometry, key),
        }
    }

    pub fn at_rest(model: &Model) -> Result<Self, GeometryError> {
        let mut puppet = catchlight_core::Puppet::new(model);
        puppet.tick(model, 0.0);
        let geometry = EvaluatedGeometry::new(model, &puppet)?;
        Self::measure(model, &geometry)
    }

    #[must_use]
    pub fn get(&self, subject: &Subject) -> Option<Bounds2> {
        match subject {
            Subject::Head => self.head,
            Subject::Bust => self.bust,
            Subject::WaistUp => self.waist_up,
            Subject::FullBody => self.full_body,
            Subject::Custom(key) => self.custom.get(key).copied(),
        }
    }
}

/// Seconds a following camera takes to close all but 1/e of the distance to
/// where its subject has moved.
pub const FOLLOW_TIME: f32 = 0.3;

/// What the camera frames: a subject of the body, sized as it lies at rest,
/// then the performer's own zoom and pan from there.
#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    pub subject: Subject,
    /// How many times closer than the subject's own framing.
    pub zoom: f32,
    /// How far the puppet is moved in the frame, in heights of the subject's
    /// own framing, Y up.
    pub pan: Vec2,
    /// Whether the camera follows the subject as the puppet moves, rather
    /// than holding where it lies at rest.
    pub follow: bool,
}

impl Default for Shot {
    fn default() -> Self {
        Self::of(Subject::FullBody)
    }
}

impl Shot {
    #[must_use]
    pub const fn of(subject: Subject) -> Self {
        Self {
            subject,
            zoom: 1.0,
            pan: Vec2::ZERO,
            follow: true,
        }
    }

    /// The same shot of `subject`, from its own framing.
    #[must_use]
    pub fn of_subject(&self, subject: Subject) -> Self {
        Self {
            follow: self.follow,
            ..Self::of(subject)
        }
    }

    /// The subject the shot frames in `subjects`: its own, or the full body
    /// when the model gives no way to find it.
    #[must_use]
    pub fn framed<'a>(&'a self, subjects: &Subjects) -> &'a Subject {
        match subjects.get(&self.subject) {
            Some(_) => &self.subject,
            None => &Subject::FullBody,
        }
    }

    /// `factor` times closer, about the frame's centre.
    #[must_use]
    pub fn zoomed(&self, factor: f32) -> Self {
        // Interrupting a move from a much wider or tighter subject can
        // start outside the range. Let the user zoom back without a jump.
        let min = ZOOM_RANGE.0.min(self.zoom);
        let max = ZOOM_RANGE.1.max(self.zoom);
        Self {
            zoom: (self.zoom * factor).clamp(min, max),
            ..self.clone()
        }
    }

    /// Express the displayed frame in the destination shot's coordinates
    /// so a gesture can take over mid-move. Inverts [`Self::placed`].
    pub(crate) fn at_framing(&self, destination: Framing, shown: Framing) -> Self {
        let base_height = destination.height * self.zoom;
        Self {
            zoom: base_height / shown.height,
            pan: self.pan + (destination.center - shown.center) / base_height,
            ..self.clone()
        }
    }

    /// Moves the puppet by `by`, in heights of the frame as it now shows,
    /// Y up.
    #[must_use]
    pub fn panned(&self, by: Vec2) -> Self {
        Self {
            pan: self.pan + by / self.zoom,
            ..self.clone()
        }
    }

    /// The camera for a frame `aspect` wide per unit of height, framing the
    /// subject where it lies in `rest`. A subject the model gives no way to
    /// find falls back to the full body.
    #[must_use]
    pub fn framing(&self, rest: &Subjects, aspect: f32) -> Framing {
        self.placed(self.base(rest, aspect), None)
    }

    /// As [`Self::framing`], with the subject centred on `centre` instead of
    /// where it lies at rest. The size still comes from the rest pose: a
    /// box measured live widens as the head turns, and a shot sized by it
    /// would pump in and out.
    #[must_use]
    pub fn following(&self, rest: &Subjects, centre: Vec2, aspect: f32) -> Framing {
        self.placed(self.base(rest, aspect), Some(centre))
    }

    fn base(&self, rest: &Subjects, aspect: f32) -> Framing {
        let subject = self.framed(rest);
        rest.get(subject).map_or(Framing::centered(1.0), |bounds| {
            fit(bounds, aspect, margin(subject))
        })
    }

    fn placed(&self, base: Framing, centre: Option<Vec2>) -> Framing {
        Framing {
            center: centre.unwrap_or(base.center) - self.pan * base.height,
            height: base.height / self.zoom,
        }
    }
}

/// The centre of `bounds`.
#[must_use]
pub fn centre(bounds: Bounds2) -> Vec2 {
    (bounds.min + bounds.max) / 2.0
}

/// Moves a camera at `from` toward `to` over `dt` seconds, closing all but
/// 1/e of the distance every [`FOLLOW_TIME`]. Several short steps land where
/// one long step does, so the camera moves alike at any frame rate, and it
/// never passes `to`.
#[must_use]
pub fn approach(from: Vec2, to: Vec2, dt: f32) -> Vec2 {
    let closed = -(-dt.max(0.0) / FOLLOW_TIME).exp_m1();
    from + (to - from) * closed
}

/// How much of the frame's height a subject leaves empty. A close-up of the
/// head leaves room above the hair and below the chin.
const fn margin(subject: &Subject) -> f32 {
    match subject {
        Subject::Head => 0.25,
        Subject::Bust => 0.12,
        Subject::WaistUp => 0.08,
        Subject::FullBody => 0.05,
        Subject::Custom(_) => 0.15,
    }
}

fn fit(bounds: Bounds2, aspect: f32, margin: f32) -> Framing {
    let size = bounds.max - bounds.min;
    Framing {
        center: centre(bounds),
        height: size.y.max(size.x / aspect.max(f32::EPSILON)) / (1.0 - margin),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subjects() -> Subjects {
        Subjects {
            head: Some(Bounds2 {
                min: Vec2::new(-1.0, 8.0),
                max: Vec2::new(1.0, 10.0),
            }),
            bust: None,
            waist_up: None,
            full_body: Some(Bounds2 {
                min: Vec2::new(-2.0, 0.0),
                max: Vec2::new(2.0, 10.0),
            }),
            custom: BTreeMap::from([(
                "mystudio.tail".into(),
                Bounds2 {
                    min: Vec2::new(2.0, 1.0),
                    max: Vec2::new(4.0, 3.0),
                },
            )]),
        }
    }

    #[test]
    fn a_subject_fills_the_frame_less_its_margin() {
        let head = Shot::of(Subject::Head).framing(&subjects(), 16.0 / 9.0);
        assert_eq!(head.center, Vec2::new(0.0, 9.0));
        assert!((head.height - 2.0 / 0.75).abs() < 1e-5);
        // Too wide for a narrow frame: the width decides.
        let full = Shot::of(Subject::FullBody).framing(&subjects(), 0.25);
        assert!((full.height - 16.0 / 0.95).abs() < 1e-4);
    }

    #[test]
    fn a_subject_the_model_lacks_frames_the_full_body() {
        let shot = Shot::of(Subject::Bust);
        assert_eq!(
            shot.framing(&subjects(), 1.0),
            Shot::of(Subject::FullBody).framing(&subjects(), 1.0)
        );
    }

    #[test]
    fn a_custom_zone_is_framed_and_one_the_model_lacks_is_the_full_body() {
        let tail = Shot::of(Subject::Custom("mystudio.tail".into()));
        assert_eq!(tail.framing(&subjects(), 1.0).center, Vec2::new(3.0, 2.0));
        let wings = Shot::of(Subject::Custom("mystudio.wings".into()));
        assert_eq!(wings.framed(&subjects()), &Subject::FullBody);
    }

    #[test]
    fn panning_moves_the_puppet_by_the_shown_frame() {
        let shot = Shot::of(Subject::Head).zoomed(2.0);
        let before = shot.framing(&subjects(), 1.0);
        let after = shot.panned(Vec2::new(0.5, 0.0)).framing(&subjects(), 1.0);
        // Half the shown frame to the right moves the camera half of it left.
        assert!((before.center.x - after.center.x - before.height / 2.0).abs() < 1e-5);
        assert_eq!(after.height, before.height);
    }

    #[test]
    fn a_gesture_interrupts_a_move_at_the_shown_scale_and_position() {
        let shot = Shot::of(Subject::Head)
            .zoomed(1.5)
            .panned(Vec2::new(0.15, 0.1));
        let frame = |s: &Shot| s.following(&subjects(), Vec2::new(1.0, 9.0), 1.0);
        let shown = Framing {
            center: Vec2::new(0.5, 5.0),
            height: 16.0,
        };
        let interrupted = shot.at_framing(frame(&shot), shown);
        let dragged = frame(&interrupted.panned(Vec2::new(0.25, 0.0)));
        assert_eq!(dragged.height, shown.height);
        assert!(dragged.center.distance(shown.center - Vec2::new(4.0, 0.0)) < 1e-5);
        let zoomed = frame(&interrupted.zoomed(1.1));
        assert!(zoomed.center.distance(shown.center) < 1e-5);
        assert!((zoomed.height - shown.height / 1.1).abs() < 1e-5);
    }

    #[test]
    fn a_followed_subject_moves_the_frame_but_keeps_its_rest_size() {
        let shot = Shot::of(Subject::Head)
            .zoomed(1.5)
            .panned(Vec2::new(0.1, 0.0));
        let still = shot.framing(&subjects(), 1.0);
        let moved = shot.following(&subjects(), Vec2::new(0.5, 9.25), 1.0);
        assert!((moved.center - still.center - Vec2::new(0.5, 0.25)).length() < 1e-5);
        assert_eq!(moved.height, still.height);
    }

    #[test]
    fn a_shot_of_a_subject_the_model_lacks_follows_the_full_body() {
        let shot = Shot::of(Subject::Bust);
        assert_eq!(shot.framed(&subjects()), &Subject::FullBody);
        assert_eq!(
            shot.following(&subjects(), Vec2::new(1.0, 5.0), 1.0),
            Shot::of(Subject::FullBody).following(&subjects(), Vec2::new(1.0, 5.0), 1.0)
        );
    }

    #[test]
    fn following_closes_on_the_subject_without_passing_it() {
        let to = Vec2::new(1.0, -2.0);
        let mut at = Vec2::ZERO;
        let mut last = at.distance(to);
        for _ in 0..120 {
            at = approach(at, to, 1.0 / 60.0);
            let left = at.distance(to);
            assert!(left < last);
            // Never past the subject: still on the near side of it.
            assert!(at.dot(to) <= to.dot(to) + 1e-6);
            last = left;
        }
        assert!(last < 2e-3 * to.length(), "{last} left after two seconds");
        // One time constant closes all but 1/e of the way.
        let one = approach(Vec2::ZERO, to, FOLLOW_TIME);
        assert!((one.distance(to) - to.length() / std::f32::consts::E).abs() < 1e-5);
    }

    #[test]
    fn following_moves_alike_at_any_frame_rate() {
        let to = Vec2::new(3.0, 1.0);
        let step =
            |rate: u32| (0..rate / 4).fold(Vec2::ZERO, |at, _| approach(at, to, 1.0 / rate as f32));
        let quarter = approach(Vec2::ZERO, to, 0.25);
        for rate in [24, 60, 144, 240] {
            assert!(
                step(rate).distance(quarter) < 1e-4,
                "{rate} fps: {} against {quarter}",
                step(rate)
            );
        }
        assert_eq!(approach(Vec2::ONE, to, 0.0), Vec2::ONE);
    }

    #[test]
    fn zoom_keeps_the_centre_and_stays_in_range() {
        let shot = Shot::of(Subject::Head).panned(Vec2::new(0.1, 0.2));
        let near = shot.zoomed(2.0).framing(&subjects(), 1.0);
        let far = shot.framing(&subjects(), 1.0);
        assert_eq!(near.center, far.center);
        assert!((near.height * 2.0 - far.height).abs() < 1e-5);
        assert_eq!(shot.zoomed(1000.0).zoom, ZOOM_RANGE.1);
    }
}
