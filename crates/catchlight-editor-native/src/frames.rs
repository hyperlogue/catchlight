//! Where the UI thread's time goes, logged every few seconds at debug level:
//! how often each view renders and how long building its elements takes,
//! the workbench's pump, reading the views' data, and gpui's drawing and
//! presenting of the window.
//!
//! gpui reports drawing and presenting as `draw` and `present` spans only
//! when built with the `frame-spans` feature; drawing spans from rendering
//! the views to the last paint, and includes the views' own time.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use tracing::span;
use tracing::{Metadata, Subscriber};
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;

const EVERY: Duration = Duration::from_secs(3);

#[derive(Default)]
struct Times {
    since: Option<Instant>,
    /// Each name's count and total time.
    spent: Vec<(&'static str, u32, Duration)>,
}

impl Times {
    fn add(&mut self, name: &'static str, took: Duration) {
        match self.spent.iter_mut().find(|(seen, ..)| *seen == name) {
            Some((_, count, total)) => {
                *count += 1;
                *total += took;
            }
            None => self.spent.push((name, 1, took)),
        }
        let now = Instant::now();
        let since = *self.since.get_or_insert(now);
        let over = now - since;
        if over < EVERY {
            return;
        }
        let seconds = over.as_secs_f64();
        let each: Vec<String> = self
            .spent
            .iter()
            .map(|(name, count, total)| {
                let ms = total.as_secs_f64() * 1000.0;
                format!(
                    "{name} {:.1}/s {:.2} ms each {:.0} ms/s",
                    f64::from(*count) / seconds,
                    ms / f64::from(*count),
                    ms / seconds,
                )
            })
            .collect();
        tracing::debug!("UI thread over {seconds:.1} s: {}", each.join("; "));
        self.spent.clear();
        self.since = Some(now);
    }
}

thread_local! {
    static TIMES: RefCell<Option<Times>> = RefCell::new(
        tracing::enabled!(tracing::Level::DEBUG).then(Times::default),
    );
}

fn add(name: &'static str, took: Duration) {
    TIMES.with_borrow_mut(|times| {
        if let Some(times) = times {
            times.add(name, took);
        }
    });
}

/// Times what it is held over, under `name`, until dropped.
#[must_use]
pub struct Timed {
    name: &'static str,
    start: Option<Instant>,
}

impl Drop for Timed {
    fn drop(&mut self) {
        if let Some(start) = self.start {
            add(self.name, start.elapsed());
        }
    }
}

/// Times `name`, a view's render or other work on the UI thread, while
/// the result is held.
pub fn timed(name: &'static str) -> Timed {
    let on = TIMES.with_borrow(Option::is_some);
    Timed {
        name,
        start: on.then(Instant::now),
    }
}

/// Times gpui's `draw` and `present` spans on the thread that enters them.
pub struct GpuiSpans;

impl GpuiSpans {
    /// The layer, hearing only those spans.
    pub fn layer<S: Subscriber + for<'a> LookupSpan<'a>>() -> impl tracing_subscriber::Layer<S> {
        use tracing_subscriber::Layer as _;
        Self.with_filter(tracing_subscriber::filter::filter_fn(|metadata| {
            gpui(metadata).is_some()
        }))
    }
}

const GPUI: [&str; 2] = ["draw", "present"];

fn gpui(metadata: &Metadata<'_>) -> Option<&'static str> {
    if !metadata.target().starts_with("gpui") {
        return None;
    }
    GPUI.into_iter().find(|name| *name == metadata.name())
}

thread_local! {
    static ENTERED: RefCell<Vec<(span::Id, Instant)>> = const { RefCell::new(Vec::new()) };
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> tracing_subscriber::Layer<S> for GpuiSpans {
    fn on_enter(&self, id: &span::Id, _: Context<'_, S>) {
        ENTERED.with_borrow_mut(|entered| entered.push((id.clone(), Instant::now())));
    }

    fn on_exit(&self, id: &span::Id, cx: Context<'_, S>) {
        let Some(start) = ENTERED.with_borrow_mut(|entered| {
            let at = entered.iter().rposition(|(seen, _)| seen == id)?;
            Some(entered.remove(at).1)
        }) else {
            return;
        };
        if let Some(name) = cx.metadata(id).as_ref().and_then(|metadata| gpui(metadata)) {
            add(name, start.elapsed());
        }
    }
}
