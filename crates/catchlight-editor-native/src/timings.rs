//! How long the render thread holds a scene's lock, and how long drawing
//! and presenting take without it, printed every few seconds when
//! `CATCHLIGHT_EDITOR_TIMINGS` is set.

use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(3);

#[derive(Debug, Default)]
pub struct Timings {
    on: bool,
    since: Option<Instant>,
    locked: Vec<Duration>,
    drawn: Vec<Duration>,
}

impl Timings {
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            on: std::env::var_os("CATCHLIGHT_EDITOR_TIMINGS").is_some(),
            ..Self::default()
        }
    }

    /// The scene was locked for `held` to prepare a frame.
    pub fn locked(&mut self, held: Duration) {
        if self.on {
            self.locked.push(held);
        }
    }

    /// Acquiring, drawing and presenting a frame took `took`, unlocked.
    pub fn drawn(&mut self, took: Duration) {
        if !self.on {
            return;
        }
        self.drawn.push(took);
        let now = Instant::now();
        let since = *self.since.get_or_insert(now);
        if now - since < EVERY {
            return;
        }
        eprintln!(
            "catchlight-editor-native: {} frames in {:.1} s; scene locked {}; drawn and presented unlocked {}",
            self.drawn.len(),
            (now - since).as_secs_f64(),
            summary(&mut self.locked),
            summary(&mut self.drawn),
        );
        self.locked.clear();
        self.drawn.clear();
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
