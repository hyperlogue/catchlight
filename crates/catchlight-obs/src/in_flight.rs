//! Draws the GPU may still be reading, and what that lets the source
//! release.

use std::collections::VecDeque;

/// Draws in the order they were issued, each with the sequence of the
/// frame it read and the fence placed after it, if one could be.
#[derive(Debug)]
pub struct InFlight<F> {
    draws: VecDeque<(u64, Option<F>)>,
}

impl<F> Default for InFlight<F> {
    fn default() -> Self {
        Self {
            draws: VecDeque::new(),
        }
    }
}

impl<F> InFlight<F> {
    pub fn push(&mut self, sequence: u64, fence: Option<F>) {
        self.draws.push_back((sequence, fence));
    }

    pub fn is_empty(&self) -> bool {
        self.draws.is_empty()
    }

    /// Forgets every draw up to the newest fence the GPU has passed:
    /// commands finish in the order they were issued, so the draws before
    /// it are done too, even those without a fence of their own. Released
    /// fences go to `release`.
    pub fn settle(&mut self, mut passed: impl FnMut(&F) -> bool, mut release: impl FnMut(F)) {
        let done = self
            .draws
            .iter()
            .rposition(|(_, fence)| fence.as_ref().is_some_and(&mut passed));
        if let Some(done) = done {
            for (_, fence) in self.draws.drain(..=done) {
                if let Some(fence) = fence {
                    release(fence);
                }
            }
        }
    }

    /// Every fence, for deleting when the source goes away.
    pub fn drain(&mut self) -> impl Iterator<Item = F> + '_ {
        self.draws.drain(..).filter_map(|(_, fence)| fence)
    }

    /// The oldest frame a receiver must keep, given that `newest` is the
    /// one it will draw next: older frames are neither in flight nor going
    /// to be drawn again.
    pub fn keep_from(&self, newest: Option<u64>) -> Option<u64> {
        let oldest = self.draws.iter().map(|&(sequence, _)| sequence).min();
        match (oldest, newest) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (one, other) => one.or(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_in_flight_keeps_only_the_newest() {
        let draws = InFlight::<u32>::default();
        assert_eq!(draws.keep_from(Some(9)), Some(9));
        assert_eq!(draws.keep_from(None), None);
    }

    #[test]
    fn an_unfinished_draw_holds_its_frame() {
        let mut draws = InFlight::default();
        draws.push(3, Some("fence 3"));
        draws.push(4, Some("fence 4"));
        draws.settle(|_| false, |_| panic!("nothing passed"));
        assert_eq!(draws.keep_from(Some(6)), Some(3));
    }

    #[test]
    fn a_passed_fence_releases_every_draw_before_it() {
        let mut draws = InFlight::default();
        draws.push(3, Some(3));
        draws.push(4, None);
        draws.push(5, Some(5));
        draws.push(6, Some(6));
        let mut released = Vec::new();
        draws.settle(|&fence| fence <= 5, |fence| released.push(fence));
        assert_eq!(released, [3, 5]);
        assert_eq!(draws.keep_from(Some(7)), Some(6));
        draws.settle(|_| true, |fence| released.push(fence));
        assert!(draws.is_empty());
        assert_eq!(draws.keep_from(Some(7)), Some(7));
    }

    #[test]
    fn a_draw_without_a_fence_waits_for_a_later_one() {
        let mut draws = InFlight::<u32>::default();
        draws.push(2, None);
        draws.settle(|_| true, drop);
        assert_eq!(draws.keep_from(Some(3)), Some(2));
    }

    #[test]
    fn every_fence_is_handed_back_on_drain() {
        let mut draws = InFlight::default();
        draws.push(1, Some('a'));
        draws.push(2, None);
        draws.push(3, Some('b'));
        assert_eq!(draws.drain().collect::<String>(), "ab");
        assert!(draws.is_empty());
    }
}
