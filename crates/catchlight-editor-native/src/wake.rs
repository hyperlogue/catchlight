//! The timer behind [`Workbench::next_wake`](catchlight_editor_workbench::Workbench::next_wake).

use std::time::Instant;

/// When the one timer that pumps the workbench for its timed work is set
/// to fire. Each pump asks the workbench for its next wake and offers it
/// here; the timer is set again only when that is sooner than the one set,
/// or when none is set.
#[derive(Debug, Default)]
pub struct WakeTimer {
    set: Option<Instant>,
}

impl WakeTimer {
    /// Takes the workbench's next wake and returns when to set the timer,
    /// if it must be set anew.
    pub fn offer(&mut self, next: Option<Instant>) -> Option<Instant> {
        let next = next?;
        if self.set.is_some_and(|set| set <= next) {
            return None;
        }
        self.set = Some(next);
        Some(next)
    }

    /// The timer fired: none is set until the next offer.
    pub const fn fired(&mut self) {
        self.set = None;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_sooner_wake_sets_the_timer_again_and_a_later_one_waits() {
        let now = Instant::now();
        let mut timer = WakeTimer::default();
        assert_eq!(timer.offer(None), None);
        let soon = now + Duration::from_millis(50);
        assert_eq!(timer.offer(Some(soon)), Some(soon));
        assert_eq!(timer.offer(Some(soon)), None);
        assert_eq!(timer.offer(Some(now + Duration::from_secs(1))), None);
        let sooner = now + Duration::from_millis(10);
        assert_eq!(timer.offer(Some(sooner)), Some(sooner));
    }

    #[test]
    fn a_fired_timer_is_set_by_the_next_wake() {
        let now = Instant::now();
        let mut timer = WakeTimer::default();
        timer.offer(Some(now));
        timer.fired();
        let later = now + Duration::from_secs(1);
        assert_eq!(timer.offer(Some(later)), Some(later));
    }
}
