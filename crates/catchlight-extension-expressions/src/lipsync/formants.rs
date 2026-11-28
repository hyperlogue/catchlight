//! The mouth's shape from the voice's first two formants, with no fitted
//! data. The formants are peaks of a linear-prediction envelope of the
//! spectrum below 4 kHz; the first tells how open the vowel is, the second
//! whether a closed one spreads or rounds. Each is read against the
//! speaker's own average, scaled to the neutral vowel's, since a shorter
//! vocal tract raises every formant of every vowel.

use std::f64::consts::{PI, TAU};

use super::{Heard, SHAPES};

/// Formants are looked for below this, in Hz.
const TOP_HZ: f32 = 4000.0;
/// Poles of the envelope: two for each of four formants below 4 kHz, and two
/// for the slope of the voice's source.
const ORDER: usize = 10;
/// The pre-emphasis zero, at the envelope's rate, which flattens the voice's
/// falling slope so the formants above the first stand out.
const EMPHASIS: f64 = 0.94;
/// Gaussian lag window, as a bandwidth in Hz: it widens every peak so one
/// strong harmonic does not pass for a formant.
const LAG_HZ: f64 = 60.0;
/// Below this, in Hz, a peak is the voice's pitch, not a formant.
const LOWEST_HZ: f32 = 200.0;
/// Spacing of the envelope's points, in Hz.
const GRID_HZ: f32 = 20.0;
/// The neutral vowel's first two formants, in Hz: an even 17.5 cm tube's.
/// Speech averages about it, and a hop with no peaks to read is it.
const NEUTRAL: [f32; 2] = [500.0, 1500.0];
/// Above this level a hop with little hiss counts toward the speaker's
/// average.
const SPEAKING: f32 = 0.3;
/// Seconds of speech the speaker's average reaches back over.
const SPEAKER_SECONDS: f32 = 4.0;
/// How far, as a factor, the speaker's formants may sit from the neutral
/// vowel's: from a large adult's to a child's.
const SPEAKER_SCALE: (f32, f32) = (0.7, 1.5);
/// The first formant, in Hz, over which the mouth goes from closed to open.
/// Among adult men's vowels, whose averages sit about the neutral vowel's,
/// the closed ones (as in "heed", "who'd", "hoed") stay near 500 Hz or below
/// and the open ones ("had", "hod", "hud") reach 600 to 800.
const OPEN_HZ: (f32, f32) = (480.0, 660.0);
/// The second formant, in Hz, over which a closed vowel goes from rounded to
/// spread: below about 1100 for "who'd" or "hoed", 1800 and up for "head" or
/// "heed".
const FRONT_HZ: (f32, f32) = (1300.0, 1800.0);
/// The share of power above 3 kHz over which the shape goes from a vowel's to
/// a fricative's.
const HISS: (f32, f32) = (0.25, 0.6);

#[derive(Debug, Clone)]
pub(super) struct Formants {
    /// Per bin up to the top: its part in each autocorrelation lag, with the
    /// pre-emphasis and lag window folded in.
    lags: Vec<[f64; ORDER + 1]>,
    /// Per envelope point: its Hz, and the cosine and sine of its angle at
    /// each lag from 1.
    grid: Vec<(f32, [(f64, f64); ORDER])>,
    /// The speaker's first two formants, averaged as logs of Hz.
    speaker: [f32; 2],
    /// How far the speaker's average moves toward each hop heard while
    /// speaking.
    speaker_step: f32,
}

impl Formants {
    pub(super) fn new(sample_rate: f32, window: usize, hop_seconds: f32) -> Self {
        let bin_hz = sample_rate / window as f32;
        // The bins up to `top` are read as the whole spectrum of the voice
        // resampled to twice the top's frequency.
        let top = ((TOP_HZ / bin_hz) as usize).clamp(1, window / 2 - 1);
        let rate = 2.0 * top as f64 * f64::from(bin_hz);
        let lag_window = |k: usize| (-0.5 * (TAU * LAG_HZ * k as f64 / rate).powi(2)).exp();
        let lags = (0..=top)
            .map(|bin| {
                let angle = PI * bin as f64 / top as f64;
                let ends = if bin == 0 || bin == top { 0.5 } else { 1.0 };
                let emphasis = 1.0 + EMPHASIS * EMPHASIS - 2.0 * EMPHASIS * angle.cos();
                std::array::from_fn(|k| ends * emphasis * (angle * k as f64).cos() * lag_window(k))
            })
            .collect();
        let top_hz = top as f32 * bin_hz;
        let grid = (0..)
            .map(|i| LOWEST_HZ + i as f32 * GRID_HZ)
            .take_while(|&hz| hz < top_hz)
            .map(|hz| {
                let angle = TAU * f64::from(hz) / rate;
                let at = std::array::from_fn(|k| {
                    let lag = angle * (k + 1) as f64;
                    (lag.cos(), lag.sin())
                });
                (hz, at)
            })
            .collect();
        Self {
            lags,
            grid,
            speaker: NEUTRAL.map(f32::ln),
            speaker_step: 1.0 - (-hop_seconds / SPEAKER_SECONDS).exp(),
        }
    }

    /// How much of each shape, open, wide, round and fricative, summing to 1.
    pub(super) fn hear(&mut self, heard: Heard<'_>) -> [f32; SHAPES] {
        let mut lags = [0.0; ORDER + 1];
        for (parts, &power) in self.lags.iter().zip(heard.power) {
            for (lag, part) in lags.iter_mut().zip(parts) {
                *lag += f64::from(power) * part;
            }
        }
        // A noise floor 40 dB down keeps the recursion stable.
        lags[0] *= 1.0 + 1e-4;
        let ramp = |x: f32, (from, to): (f32, f32)| ((x - from) / (to - from)).clamp(0.0, 1.0);
        let hiss = ramp(heard.high / heard.total.max(1e-12), HISS);
        let found = predictor(&lags).and_then(|a| self.formants(&a));
        if let Some(found) = found
            && heard.level > SPEAKING
            && hiss < 0.5
        {
            for (average, hz) in self.speaker.iter_mut().zip(found) {
                *average += (hz.ln() - *average) * self.speaker_step;
            }
        }
        let [first, second] = found.map_or(NEUTRAL, |found| {
            std::array::from_fn(|i| {
                let scale = NEUTRAL[i].ln() - self.speaker[i];
                let (low, high) = SPEAKER_SCALE;
                found[i] * scale.exp().clamp(1.0 / high, 1.0 / low)
            })
        });
        let open = ramp(first, OPEN_HZ);
        let front = ramp(second, FRONT_HZ);
        let vowel = 1.0 - hiss;
        [
            vowel * open,
            vowel * (1.0 - open) * front,
            vowel * (1.0 - open) * (1.0 - front),
            hiss,
        ]
    }

    /// The first two peaks of the envelope `1 / |A|²`, in Hz.
    fn formants(&self, a: &[f64; ORDER + 1]) -> Option<[f32; 2]> {
        let mut peaks = [0.0; 2];
        let mut found = 0;
        // Squared magnitude of A at the last two points; a peak of the
        // envelope is a dip of A, with a point on either side.
        let (mut before, mut last) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        let mut last_hz = 0.0;
        for (hz, at) in &self.grid {
            let (re, im) = at
                .iter()
                .zip(&a[1..])
                .fold((1.0, 0.0), |(re, im), (&(cos, sin), &a)| {
                    (re + a * cos, im - a * sin)
                });
            let depth = re * re + im * im;
            if last < before && last <= depth {
                peaks[found] = last_hz;
                found += 1;
                if found == peaks.len() {
                    return Some(peaks);
                }
            }
            (before, last, last_hz) = (last, depth, *hz);
        }
        None
    }
}

/// The prediction polynomial `A`, `a[0] = 1`, for autocorrelation `r` by the
/// Levinson–Durbin recursion; `None` for silence or a lost recursion.
fn predictor(r: &[f64; ORDER + 1]) -> Option<[f64; ORDER + 1]> {
    if r[0].is_nan() || r[0] <= 0.0 {
        return None;
    }
    let mut a = [0.0; ORDER + 1];
    a[0] = 1.0;
    let mut error = r[0];
    for i in 1..=ORDER {
        let reflection = -(r[i] + (1..i).map(|j| a[j] * r[i - j]).sum::<f64>()) / error;
        let previous = a;
        for j in 1..i {
            a[j] = previous[j] + reflection * previous[i - j];
        }
        a[i] = reflection;
        error *= 1.0 - reflection * reflection;
        if error.is_nan() || error <= 0.0 {
            return None;
        }
    }
    Some(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The envelope of two resonances peaks at each.
    #[test]
    fn the_envelope_peaks_at_its_resonances() {
        let formants = Formants::new(16_000.0, 512, 0.016);
        // A(z) for poles of radius 0.95 at each Hz, at the envelope's 8 kHz.
        let mut a = [0.0; ORDER + 1];
        a[0] = 1.0;
        for hz in [700.0, 1900.0] {
            let angle = TAU * hz / 8000.0;
            let (b1, b2) = (-2.0 * 0.95 * f64::cos(angle), 0.95 * 0.95);
            for k in (1..=ORDER).rev() {
                a[k] += b1 * a[k - 1] + if k >= 2 { b2 * a[k - 2] } else { 0.0 };
            }
        }
        let peaks = formants.formants(&a).unwrap();
        for (found, hz) in peaks.into_iter().zip([700.0, 1900.0]) {
            assert!((found - hz).abs() <= GRID_HZ, "{peaks:?}");
        }
    }
}
