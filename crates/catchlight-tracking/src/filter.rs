/// A One Euro filter: a low-pass whose cutoff rises with the signal's speed,
/// so a still value is steady and a moving one does not lag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OneEuro {
    /// Hz, the cutoff at rest.
    pub min_cutoff: f32,
    /// How fast the cutoff rises with speed, in Hz per unit per second.
    pub beta: f32,
    /// Hz, the cutoff the speed estimate itself is smoothed at.
    pub derivative_cutoff: f32,
    last: Option<Last>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Last {
    raw: f32,
    value: f32,
    speed: f32,
}

fn alpha(cutoff: f32, dt: f32) -> f32 {
    1.0 / (1.0 + 1.0 / (std::f32::consts::TAU * cutoff * dt))
}

impl OneEuro {
    #[must_use]
    pub const fn new(min_cutoff: f32, beta: f32) -> Self {
        Self {
            min_cutoff,
            beta,
            derivative_cutoff: 1.0,
            last: None,
        }
    }

    /// The filtered `value`, `dt` seconds after the previous one. The first
    /// value, and one at no positive `dt`, passes through.
    pub fn filter(&mut self, value: f32, dt: f32) -> f32 {
        self.filter_scaled(value, dt, 1.0)
    }

    /// [`Self::filter`] measuring speed in `value * scale` units, for a
    /// signal whose size depends on something else, such as a point's
    /// distance from a camera.
    pub fn filter_scaled(&mut self, value: f32, dt: f32, scale: f32) -> f32 {
        if !value.is_finite() {
            return self.last.map_or(value, |last| last.value);
        }
        let next = match self.last {
            Some(last) if dt > 0.0 && dt.is_finite() => {
                let raw_speed = (value - last.raw) * scale / dt;
                let speed =
                    last.speed + alpha(self.derivative_cutoff, dt) * (raw_speed - last.speed);
                let cutoff = self.min_cutoff + self.beta * speed.abs();
                Last {
                    raw: value,
                    value: last.value + alpha(cutoff, dt) * (value - last.value),
                    speed,
                }
            }
            _ => Last {
                raw: value,
                value,
                speed: 0.0,
            },
        };
        self.last = Some(next);
        next.value
    }

    /// Forgets the signal, so the next value passes through.
    pub const fn reset(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jitter_is_damped_and_a_sweep_is_followed() {
        let mut still = OneEuro::new(1.0, 0.0);
        let mut worst = 0.0f32;
        for i in 0..120 {
            let noisy = if i % 2 == 0 { 0.1 } else { -0.1 };
            let out = still.filter(noisy, 1.0 / 60.0);
            if i > 30 {
                worst = worst.max(out.abs());
            }
        }
        assert!(worst < 0.03, "jitter of 0.1 left {worst}");

        let mut moving = OneEuro::new(1.0, 1.0);
        let mut out = 0.0;
        for i in 0..60 {
            out = moving.filter(i as f32 * 0.5, 1.0 / 60.0);
        }
        assert!((out - 29.5).abs() < 0.5, "a sweep to 29.5 read {out}");
    }
}
