//! When the render thread draws: on demand, and continuously only while the
//! puppet moves.

use std::time::{Duration, Instant};

/// The shortest time between two frames. Mailbox presents do not wait for
/// the display, so this keeps input bursts and motion from drawing faster
/// than any display shows.
pub const FRAME: Duration = Duration::from_micros(8_333);

/// How long an idle render thread sleeps before it looks again whether the
/// viewport changed under it, or a frame it could not present can go now.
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
    /// be presented.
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
}

impl Pacing {
    /// A frame that was asked for, or that keeps a moving puppet moving,
    /// is drawn at once unless one was drawn less than [`FRAME`] ago. With
    /// nothing asked and nothing moving the thread sleeps until poked,
    /// looking again after [`IDLE`].
    #[must_use]
    pub fn next(&self, asked: Asked, now: Instant) -> Next {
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
