//! Frame times for the scale section, printed when `GALLERY_TIMING` is set:
//! from the window's render to its last paint, which leaves out the GPU.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use catchlight_ui::gpui::{IntoElement, Styled as _, canvas};

/// Frames counted before each line printed.
const BATCH: usize = 60;

#[derive(Default)]
pub struct Timing {
    on: bool,
    started: Rc<Cell<Option<Instant>>>,
    frames: Rc<RefCell<Vec<Duration>>>,
}

impl Timing {
    pub fn from_env() -> Self {
        Self {
            on: std::env::var_os("GALLERY_TIMING").is_some(),
            ..Self::default()
        }
    }

    pub fn start(&self) {
        if self.on {
            self.started.set(Some(Instant::now()));
        }
    }

    /// An empty element, painted last, that records the frame's time.
    pub fn end(&self) -> impl IntoElement + use<> {
        let (on, started, frames) = (self.on, self.started.clone(), self.frames.clone());
        canvas(
            |_, _, _| {},
            move |_, (), _, _| {
                let Some(start) = started.take().filter(|_| on) else {
                    return;
                };
                let mut frames = frames.borrow_mut();
                frames.push(start.elapsed());
                if frames.len() == BATCH {
                    frames.sort();
                    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
                    eprintln!(
                        "frames: {BATCH}, p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms",
                        ms(frames[BATCH / 2]),
                        ms(frames[BATCH * 95 / 100]),
                        ms(frames[BATCH - 1]),
                    );
                    frames.clear();
                }
            },
        )
        .absolute()
        .size_0()
    }
}
