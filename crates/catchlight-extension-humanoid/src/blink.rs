//! Eyes that blink by themselves: [`Blink`].

use crate::ControlValues;

/// Seconds for the lids to close, to stay shut, and to open again, which is the
/// slowest.
const CLOSING: f32 = 0.09;
const SHUT: f32 = 0.04;
const OPENING: f32 = 0.24;
/// Seconds between one blink's end and the next one's start.
const SHORTEST_WAIT: f32 = 1.5;
const LONGEST_WAIT: f32 = 6.0;

const EYES: [&str; 2] = ["eye_left_open", "eye_right_open"];

/// Blinks at uneven intervals, both eyes together. Never written to the
/// model: [`Self::pose`] gives a frame's controls its values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Blink {
    /// Xorshift state; never zero.
    random: u32,
    /// Seconds until the next blink starts; while one runs, the seconds it
    /// has run, negated.
    wait: f32,
}

impl Blink {
    /// How long one takes.
    pub const SECONDS: f32 = CLOSING + SHUT + OPENING;

    /// How far the lids are shut `into` seconds after it starts: 0 open, 1 shut.
    #[must_use]
    pub fn shut_after(into: f32) -> f32 {
        if !(0.0..Self::SECONDS).contains(&into) {
            0.0
        } else if into < CLOSING {
            let t = into / CLOSING;
            t * t * (3.0 - 2.0 * t)
        } else if into < CLOSING + SHUT {
            1.0
        } else {
            let s = ((into - CLOSING - SHUT) / OPENING).clamp(0.0, 1.0);
            // Starts at once and slows down toward the end.
            1.0 - (s + s * s - s * s * s)
        }
    }

    /// `seed` picks the intervals, so that two characters on one page need
    /// not blink together.
    #[must_use]
    pub fn new(seed: u32) -> Self {
        // Seeds that count up from one, as model identities do, would
        // otherwise share their low bits and their first waits.
        let mut mixed = seed.wrapping_add(0x9E37_79B9);
        mixed ^= mixed >> 16;
        mixed = mixed.wrapping_mul(0x85EB_CA6B);
        mixed ^= mixed >> 13;
        mixed = mixed.wrapping_mul(0xC2B2_AE35);
        mixed ^= mixed >> 16;
        let mut blink = Self {
            random: mixed.max(1),
            wait: 0.0,
        };
        blink.wait = blink.next_wait();
        blink
    }

    /// Moves time on by `dt` seconds.
    pub fn step(&mut self, dt: f32) {
        if dt.is_nan() || dt <= 0.0 {
            return;
        }
        self.wait -= dt;
        if self.wait <= -Self::SECONDS {
            self.wait = self.next_wait();
        }
    }

    /// How far the lids are shut now: 0 open, 1 shut.
    #[must_use]
    pub fn closure(&self) -> f32 {
        Self::shut_after(-self.wait)
    }

    /// Shuts both eyes in `controls` as far as the blink has them, each only
    /// where it has no value yet: tracking, or a program's own value, wins.
    pub fn pose(&self, controls: &mut ControlValues) {
        let closure = self.closure();
        if closure <= 0.0 {
            return;
        }
        for eye in EYES {
            if controls.get(eye).is_none() {
                controls.set(eye, -closure);
            }
        }
    }

    fn next_wait(&mut self) -> f32 {
        let mut x = self.random;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.random = x;
        let unit = (x >> 8) as f32 / (1 << 24) as f32;
        SHORTEST_WAIT + (LONGEST_WAIT - SHORTEST_WAIT) * unit
    }
}
