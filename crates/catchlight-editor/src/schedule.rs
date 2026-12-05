//! When the render thread draws: on demand, continuously only while the
//! puppet moves, and not at all while the viewport cannot take a frame.

use std::time::{Duration, Instant};

/// The shortest time between two frames. Mailbox presents do not wait for
/// the display, so this keeps input bursts and motion from drawing faster
/// than any display shows.
pub const FRAME: Duration = Duration::from_micros(8_333);

/// How long an idle render thread sleeps before it looks again whether the
/// viewport changed under it, and how often it looks whether a viewport
/// that could not take a frame can now.
pub const IDLE: Duration = Duration::from_millis(100);

/// What the render thread does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Draw,
    /// Sleep until then, or until poked.
    Wait(Instant),
}

/// Why a frame may be needed now, as the render thread learns it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Asked {
    /// The scene asked for a frame, or the scene shown changed.
    pub scene: bool,
    /// The viewport's size or surface changed, or the last frame could not
    /// be presented but the next may be.
    pub surface: bool,
}

impl Asked {
    const fn any(self) -> bool {
        self.scene || self.surface
    }
}

/// The scheduling rule, with what it remembers of the frames drawn.
#[derive(Debug, Default)]
pub struct Pacing {
    last: Option<Instant>,
    /// The last frame left the puppet moving.
    moving: bool,
    /// When the thread last found the viewport unable to take a frame, if
    /// it has not drawn since.
    unable: Option<Instant>,
}

impl Pacing {
    /// A frame that was asked for, or that keeps a moving puppet moving,
    /// is drawn at once unless one was drawn less than [`FRAME`] ago. With
    /// nothing asked and nothing moving the thread sleeps until poked,
    /// looking again after [`IDLE`].
    ///
    /// While the viewport cannot take a frame, neither the scene nor a
    /// moving puppet draws: only a change of the viewport does, and else
    /// the thread looks again [`IDLE`] after it last looked.
    #[must_use]
    pub fn next(&self, asked: Asked, now: Instant) -> Next {
        if let Some(looked) = self.unable
            && !asked.surface
        {
            let due = looked + IDLE;
            return if due > now {
                Next::Wait(due)
            } else {
                Next::Draw
            };
        }
        if !asked.any() && !self.moving {
            return Next::Wait(now + IDLE);
        }
        match self.last.map(|last| last + FRAME) {
            Some(due) if due > now => Next::Wait(due),
            _ => Next::Draw,
        }
    }

    /// A frame begun at `at` was drawn, leaving the puppet `moving` or not.
    /// Frames are spaced from start to start, so the time one takes to draw
    /// counts toward [`FRAME`].
    pub const fn drawn(&mut self, at: Instant, moving: bool) {
        self.last = Some(at);
        self.moving = moving;
        self.unable = None;
    }

    /// The viewport could not take a frame when the thread looked at `at`,
    /// and will not until it changes or is uncovered. Whether the puppet
    /// moves is kept for when it can.
    pub const fn unable(&mut self, at: Instant) {
        self.unable = Some(at);
    }

    /// Whether the viewport could not take the last frame, so what the
    /// scene asks does not matter until it can.
    #[must_use]
    pub const fn hidden(&self) -> bool {
        self.unable.is_some()
    }

    /// Whether frames come one after another without being asked for, so the
    /// UI thread should hear of each to refresh what it shows live.
    #[must_use]
    pub const fn continuous(&self) -> bool {
        self.moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASKED: Asked = Asked {
        scene: true,
        surface: false,
    };

    #[test]
    fn an_idle_thread_sleeps_until_asked() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        assert_eq!(pacing.next(Asked::default(), now), Next::Wait(now + IDLE));
        assert_eq!(pacing.next(ASKED, now), Next::Draw);
        pacing.drawn(now, false);
        let later = now + Duration::from_secs(1);
        assert_eq!(
            pacing.next(Asked::default(), later),
            Next::Wait(later + IDLE)
        );
        assert!(!pacing.continuous());
    }

    #[test]
    fn a_resize_or_a_missed_frame_draws_too() {
        let now = Instant::now();
        let surface = Asked {
            scene: false,
            surface: true,
        };
        assert_eq!(Pacing::default().next(surface, now), Next::Draw);
    }

    #[test]
    fn a_moving_puppet_draws_every_frame_without_being_asked() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        pacing.drawn(now, true);
        assert!(pacing.continuous());
        assert_eq!(pacing.next(Asked::default(), now), Next::Wait(now + FRAME));
        let due = now + FRAME;
        assert_eq!(pacing.next(Asked::default(), due), Next::Draw);
        pacing.drawn(due, false);
        assert_eq!(
            pacing.next(Asked::default(), due + FRAME),
            Next::Wait(due + FRAME + IDLE)
        );
    }

    const SURFACE: Asked = Asked {
        scene: false,
        surface: true,
    };

    #[test]
    fn a_viewport_unable_to_take_a_frame_is_looked_at_each_idle() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        pacing.drawn(now, true);
        let looked = now + FRAME;
        pacing.unable(looked);
        assert!(pacing.hidden());
        let both = Asked {
            scene: true,
            surface: false,
        };
        for asked in [Asked::default(), both] {
            assert_eq!(pacing.next(asked, looked), Next::Wait(looked + IDLE));
            assert_eq!(
                pacing.next(asked, looked + FRAME),
                Next::Wait(looked + IDLE)
            );
        }
        assert_eq!(pacing.next(Asked::default(), looked + IDLE), Next::Draw);
        let again = looked + IDLE;
        pacing.unable(again);
        assert_eq!(pacing.next(ASKED, again), Next::Wait(again + IDLE));
    }

    #[test]
    fn a_viewport_that_changes_while_unable_draws_at_once() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        pacing.unable(now);
        assert_eq!(pacing.next(SURFACE, now + FRAME), Next::Draw);
        pacing.drawn(now, false);
        pacing.unable(now);
        assert_eq!(pacing.next(SURFACE, now), Next::Wait(now + FRAME));
    }

    #[test]
    fn a_moving_puppet_resumes_once_the_viewport_takes_a_frame() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        pacing.drawn(now, true);
        pacing.unable(now + FRAME);
        let shown = now + FRAME + IDLE;
        assert_eq!(pacing.next(Asked::default(), shown), Next::Draw);
        pacing.drawn(shown, true);
        assert!(!pacing.hidden());
        assert!(pacing.continuous());
        assert_eq!(pacing.next(Asked::default(), shown + FRAME), Next::Draw);
    }

    #[test]
    fn a_frame_to_try_again_is_tried_each_frame() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        pacing.drawn(now, false);
        assert_eq!(pacing.next(SURFACE, now), Next::Wait(now + FRAME));
        assert_eq!(pacing.next(SURFACE, now + FRAME), Next::Draw);
    }

    #[test]
    fn requests_closer_than_a_frame_wait_for_it() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        pacing.drawn(now, false);
        let soon = now + Duration::from_millis(2);
        assert_eq!(pacing.next(ASKED, soon), Next::Wait(now + FRAME));
        assert_eq!(pacing.next(ASKED, now + FRAME), Next::Draw);
    }
}
