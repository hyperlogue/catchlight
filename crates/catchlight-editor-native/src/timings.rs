//! Where the render thread's time goes, logged every few seconds at debug
//! level: sleeping until a frame is asked for, waiting for the display to
//! hand over a drawable, waiting for a scene's lock, holding it to prepare a
//! frame, and drawing and presenting without it.

use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(3);

#[derive(Debug, Default)]
pub struct Timings {
    on: bool,
    since: Option<Instant>,
    slept: Vec<Duration>,
    waited: Vec<Duration>,
    locked: Vec<Duration>,
    acquired: Vec<Duration>,
    drawn: Vec<Duration>,
    /// Frames the scene asked for; the others kept a moving puppet moving
    /// or followed the viewport.
    asked: usize,
}

impl Timings {
    #[must_use]
    pub fn new() -> Self {
        Self {
            on: tracing::enabled!(tracing::Level::DEBUG),
            ..Self::default()
        }
    }

    /// The thread slept `slept` before this frame, with nothing to draw.
    pub fn slept(&mut self, slept: Duration) {
        if self.on {
            self.slept.push(slept);
        }
    }

    /// The scene's lock took `waited` to take, and was held for `held` to
    /// prepare a frame, which the scene asked for or not.
    pub fn locked(&mut self, waited: Duration, held: Duration, asked: bool) {
        if self.on {
            self.waited.push(waited);
            self.locked.push(held);
            self.asked += usize::from(asked);
        }
    }

    /// Acquiring a frame from the display took `acquired`, and drawing and
    /// presenting it took `took`, both unlocked.
    pub fn drawn(&mut self, acquired: Duration, took: Duration) {
        if !self.on {
            return;
        }
        self.acquired.push(acquired);
        self.drawn.push(took);
        let now = Instant::now();
        let since = *self.since.get_or_insert(now);
        if now - since < EVERY {
            return;
        }
        tracing::debug!(
            "{} frames in {:.1} s, {} asked for by the scene; slept before each {}; \
             waited for the display {}; lock waited for {}; scene locked {}; \
             drawn and presented unlocked {}",
            self.drawn.len(),
            (now - since).as_secs_f64(),
            self.asked,
            summary(&mut self.slept),
            summary(&mut self.acquired),
            summary(&mut self.waited),
            summary(&mut self.locked),
            summary(&mut self.drawn),
        );
        self.slept.clear();
        self.waited.clear();
        self.locked.clear();
        self.acquired.clear();
        self.drawn.clear();
        self.asked = 0;
        self.since = Some(now);
    }
}

fn summary(times: &mut [Duration]) -> String {
    if times.is_empty() {
        return "never".into();
    }
    times.sort_unstable();
    let at = |fraction: f64| {
        let index = ((times.len() - 1) as f64 * fraction).round() as usize;
        times[index].as_secs_f64() * 1000.0
    };
    format!(
        "p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms",
        at(0.5),
        at(0.95),
        at(1.0)
    )
}
