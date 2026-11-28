//! Which of the sender's buffers a receiver may still be reading.
//!
//! Sequences count every present, across pools, from 1. A receiver holds
//! every buffer whose last present is at or after the oldest sequence it
//! may still read; a buffer nobody holds may be written again.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hold {
    /// The oldest sequence this receiver may still read.
    from: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LatchError {
    #[error("latched sequence {latched}, which was never presented (newest is {newest})")]
    Future { latched: u64, newest: u64 },
    #[error("latched sequence {latched} after already latching {earlier}")]
    Backwards { latched: u64, earlier: u64 },
}

#[derive(Debug)]
pub struct Holds {
    /// The sequence each buffer of the current pool last carried.
    carried: Vec<Option<u64>>,
    newest: u64,
}

impl Holds {
    pub fn new(buffers: usize) -> Self {
        Self {
            carried: vec![None; buffers],
            newest: 0,
        }
    }

    /// Starts a new pool of `buffers`; sequences carry on.
    pub fn replace_pool(&mut self, buffers: usize) {
        self.carried = vec![None; buffers];
    }

    /// A receiver that joins now holds nothing presented before it.
    pub const fn join(&self) -> Hold {
        Hold {
            from: self.newest + 1,
        }
    }

    /// Records that `hold`'s receiver will no longer read anything older
    /// than `sequence`.
    pub const fn latch(&self, hold: &mut Hold, sequence: u64) -> Result<(), LatchError> {
        if sequence > self.newest {
            return Err(LatchError::Future {
                latched: sequence,
                newest: self.newest,
            });
        }
        // A receiver is only shown presents from `from` on, so it cannot
        // honestly latch anything older.
        if sequence < hold.from {
            return Err(LatchError::Backwards {
                latched: sequence,
                earlier: hold.from,
            });
        }
        hold.from = sequence;
        Ok(())
    }

    /// A buffer no receiver in `holds` may be reading: one never presented
    /// in this pool first, then the one presented longest ago.
    pub fn free<'a>(&self, holds: impl IntoIterator<Item = &'a Hold>) -> Option<usize> {
        let oldest_held = holds.into_iter().map(|hold| hold.from).min();
        let mut best: Option<(usize, Option<u64>)> = None;
        for (buffer, &carried) in self.carried.iter().enumerate() {
            let free = match (carried, oldest_held) {
                (None, _) | (Some(_), None) => true,
                (Some(sequence), Some(oldest)) => sequence < oldest,
            };
            let better = match best {
                None => true,
                Some((_, best_carried)) => carried < best_carried,
            };
            if free && better {
                best = Some((buffer, carried));
            }
        }
        best.map(|(buffer, _)| buffer)
    }

    /// Marks `buffer` as presented and returns its sequence.
    pub fn present(&mut self, buffer: usize) -> Option<u64> {
        let slot = self.carried.get_mut(buffer)?;
        self.newest += 1;
        *slot = Some(self.newest);
        Some(self.newest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receiver_that_stops_latching_holds_everything_it_was_shown() {
        let mut holds = Holds::new(4);
        let stuck = holds.join();
        let mut written = Vec::new();
        while let Some(buffer) = holds.free([&stuck]) {
            written.push(buffer);
            holds.present(buffer);
        }
        written.sort_unstable();
        assert_eq!(written, [0, 1, 2, 3]);
        assert_eq!(holds.free([&stuck]), None);
    }

    #[test]
    fn latching_releases_only_older_buffers() {
        let mut holds = Holds::new(4);
        let mut hold = holds.join();
        for _ in 0..4 {
            let buffer = holds.free([&hold]).unwrap();
            holds.present(buffer);
        }
        // Still reading sequence 3: sequences 1 and 2 are released.
        holds.latch(&mut hold, 3).unwrap();
        let first = holds.free([&hold]).unwrap();
        assert_eq!(holds.carried[first], Some(1));
        holds.present(first);
        let second = holds.free([&hold]).unwrap();
        assert_eq!(holds.carried[second], Some(2));
        holds.present(second);
        assert_eq!(holds.free([&hold]), None);
    }

    #[test]
    fn the_slowest_receiver_decides() {
        let mut holds = Holds::new(4);
        let mut fast = holds.join();
        let mut slow = holds.join();
        for _ in 0..4 {
            let buffer = holds.free([&fast, &slow]).unwrap();
            holds.present(buffer);
        }
        holds.latch(&mut fast, 4).unwrap();
        holds.latch(&mut slow, 2).unwrap();
        let buffer = holds.free([&fast, &slow]).unwrap();
        assert_eq!(holds.carried[buffer], Some(1));
        holds.present(buffer);
        assert_eq!(holds.free([&fast, &slow]), None);
        // Once the slow one is gone, only the fast one's hold counts.
        assert!(holds.free([&fast]).is_some());
    }

    #[test]
    fn a_late_joiner_holds_nothing_from_before() {
        let mut holds = Holds::new(2);
        for _ in 0..2 {
            let buffer = holds.free([]).unwrap();
            holds.present(buffer);
        }
        let late = holds.join();
        assert!(holds.free([&late]).is_some());
    }

    #[test]
    fn impossible_latches_are_errors() {
        let mut holds = Holds::new(2);
        let mut hold = holds.join();
        assert!(holds.latch(&mut hold, 1).is_err());
        let buffer = holds.free([&hold]).unwrap();
        holds.present(buffer);
        let buffer = holds.free([&hold]).unwrap();
        holds.present(buffer);
        holds.latch(&mut hold, 2).unwrap();
        assert!(holds.latch(&mut hold, 1).is_err());
    }
}
