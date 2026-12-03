//! How often each view renders, logged every few seconds at debug level.

use std::cell::RefCell;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(3);

#[derive(Default)]
struct Counts {
    since: Option<Instant>,
    views: Vec<(&'static str, u32)>,
}

thread_local! {
    static COUNTS: RefCell<Option<Counts>> = RefCell::new(
        tracing::enabled!(tracing::Level::DEBUG).then(Counts::default),
    );
}

/// `view` is rendering.
pub fn note(view: &'static str) {
    COUNTS.with_borrow_mut(|counts| {
        let Some(counts) = counts else {
            return;
        };
        match counts.views.iter_mut().find(|(name, _)| *name == view) {
            Some((_, count)) => *count += 1,
            None => counts.views.push((view, 1)),
        }
        let now = Instant::now();
        let since = *counts.since.get_or_insert(now);
        let took = now - since;
        if took < EVERY {
            return;
        }
        let each: Vec<String> = counts
            .views
            .iter()
            .map(|(name, count)| format!("{name} {:.1}", f64::from(*count) / took.as_secs_f64()))
            .collect();
        tracing::debug!("renders per second: {}", each.join(", "));
        counts.views.clear();
        counts.since = Some(now);
    });
}
