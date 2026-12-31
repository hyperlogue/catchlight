//! Lip sync: visemes that follow a voice as it is heard, read from its
//! spectrum in overlapping windows of about 40 ms.

mod fft;
mod fitted;
mod formants;

use fft::Fft;
use fitted::Fitted;
use formants::Formants;

use crate::Weights;

const SHAPES: usize = 4;
const OPEN: usize = 0;
const WIDE: usize = 1;
const ROUND: usize = 2;
const FRICATIVE: usize = 3;

/// The standard visemes lip sync plays, one for each shape it hears: open,
/// wide, round and a fricative's.
pub const LIP_SYNC_VISEMES: [&str; SHAPES] = ["ae", "iy", "uw", "ss"];

/// Power above this is hiss, not voice, in Hz.
const HIGH_HZ: f32 = 3000.0;
/// Mean square below which a window is silence, whatever its shape.
const SILENT: f32 = 1e-8;
/// Share of the power in one place above which the shape is read from that
/// place alone: hiss above 3 kHz, or a pure tone.
const PURE: f32 = 0.98;
/// The mean square of the Hann window.
const HANN_POWER: f32 = 0.375;

/// How lip sync reads the mouth's shape, open, wide, round or a fricative's,
/// from a moment of voice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ShapeReader {
    /// A small network fitted to synthesized speech aligned with its
    /// visemes, reading the spectral envelope over the last 85 ms.
    #[default]
    Fitted,
    /// Rules on the vowel's first two formants, with no fitted data.
    Formants,
}

/// One spectrum's measures, as a reader hears them.
#[derive(Debug, Clone, Copy)]
struct Heard<'a> {
    /// Power by bin, from bin 0 to half the window.
    power: &'a [f32],
    /// Mean square of the window's samples.
    energy: f32,
    /// The share of the power past bin 0 that lies above 3 kHz.
    hiss: f32,
    /// As [`LipSync::level`] gives it for this hop.
    level: f32,
}

#[derive(Debug, Clone)]
enum Reader {
    /// Boxed: its history outweighs the rest of the voice.
    Fitted(Box<Fitted>),
    Formants(Formants),
}

impl Reader {
    fn hear(&mut self, heard: Heard<'_>) -> [f32; SHAPES] {
        match self {
            Self::Fitted(fitted) => fitted.hear(heard),
            Self::Formants(formants) => formants.hear(heard),
        }
    }
}

/// How fast the mouth moves, as first-order time constants in seconds.
mod smoothing {
    /// From a closed mouth, so a vowel onset lands within its own syllable.
    pub(super) const ATTACK: f32 = 0.02;
    /// Toward a closed mouth, so it shuts in the gap between two words.
    pub(super) const RELEASE: f32 = 0.015;
    /// Wider or less wide open while speaking on: a jaw does not follow every
    /// ripple in how loud a voice is.
    pub(super) const OPENING: f32 = 0.14;
    /// From shape to shape while speaking, so hop-to-hop doubt and short
    /// consonants do not make the mouth buzz.
    pub(super) const BLEND: f32 = 0.08;
    /// All of these once more, so that no move starts or stops at once.
    pub(super) const EASE: f32 = 0.02;
    /// How far open a mouth counts as closed.
    pub(super) const REST: f32 = 0.08;
    /// The seconds in which [`ATTACK`] and [`EASE`] open the mouth halfway.
    pub(super) const HALFWAY: f32 = 0.034;
}

/// Follows one mono voice, its samples pushed as they are heard, and gives
/// the weights of [`LIP_SYNC_VISEMES`] that show it. The shape comes from
/// the spectrum alone, as its [`ShapeReader`] reads it, so it does not
/// depend on how loud the voice is; how far the mouth opens comes from its
/// loudness against the room's noise floor and the speaker's recent level, so
/// no calibration is needed.
/// Everything runs on the audio's own clock: the result does not depend on
/// how the samples are split into pushes.
///
/// ```no_run
/// # use catchlight_extension_expressions::{LipSync, Weights};
/// # fn frame(sync: &mut LipSync, heard: &[f32], visemes: &mut Weights) {
/// // `sync` is `LipSync::new(sample_rate)`, kept from frame to frame, and
/// // `heard` the mono samples played since the last frame.
/// sync.push(heard);
/// sync.raise_visemes(visemes);
/// # }
/// ```
#[derive(Clone)]
pub struct LipSync {
    sample_rate: u32,
    /// Samples not yet past a hop, with the window's overlap in front.
    pending: Vec<f32>,
    /// Hann; a hop is half of it.
    window: Vec<f32>,
    hop_seconds: f32,
    /// The first bin above 3 kHz.
    high_bin: usize,
    fft: Fft,
    re: Vec<f32>,
    im: Vec<f32>,
    /// Bin k holds `k * sample_rate / window` Hz, up to half the window.
    power: Vec<f32>,
    reader: Reader,
    loudness: Loudness,
    level: f32,
    /// How far the mouth opens and the shape it has, which sums to 1, before
    /// they are eased into `weights`.
    open: f32,
    shape: [f32; SHAPES],
    /// Smoothed, in the order of [`LIP_SYNC_VISEMES`].
    weights: [f32; SHAPES],
}

impl std::fmt::Debug for LipSync {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LipSync")
            .field("sample_rate", &self.sample_rate)
            .field("reader", &self.reader())
            .field("window", &self.window.len())
            .field("level", &self.level)
            .field("weights", &self.weights)
            .finish_non_exhaustive()
    }
}

impl LipSync {
    /// A voice sampled at `sample_rate` Hz, its shapes read by the default
    /// [`ShapeReader`]. The shapes are read below 4 kHz, so a rate under
    /// 8 kHz misreads them.
    #[must_use]
    pub fn new(sample_rate: u32) -> Self {
        Self::with_reader(sample_rate, ShapeReader::default())
    }

    /// A voice sampled at `sample_rate` Hz, its shapes read by `reader`.
    #[must_use]
    pub fn with_reader(sample_rate: u32, reader: ShapeReader) -> Self {
        let sample_rate = sample_rate.max(1);
        let rate = sample_rate as f32;
        let size = window_size(sample_rate);
        let hop_seconds = (size / 2) as f32 / rate;
        let bin_hz = rate / size as f32;
        let last = (size - 1) as f32;
        Self {
            sample_rate,
            pending: Vec::with_capacity(2 * size),
            window: (0..size)
                .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / last).cos())
                .collect(),
            hop_seconds,
            high_bin: (1..size / 2)
                .find(|&bin| bin as f32 * bin_hz > HIGH_HZ)
                .unwrap_or(size / 2),
            fft: Fft::new(size),
            re: vec![0.0; size],
            im: vec![0.0; size],
            power: vec![0.0; size / 2],
            reader: match reader {
                ShapeReader::Fitted => {
                    Reader::Fitted(Box::new(Fitted::new(rate, size, hop_seconds)))
                }
                ShapeReader::Formants => Reader::Formants(Formants::new(rate, size, hop_seconds)),
            },
            loudness: Loudness::default(),
            level: 0.0,
            open: 0.0,
            shape: [0.0; SHAPES],
            weights: [0.0; SHAPES],
        }
    }

    #[must_use]
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// How far, in seconds, the mouth runs behind a voice heard at
    /// `sample_rate` Hz: the analysis window's centre, half a hop's wait for
    /// the next on average, and the time the smoothing takes to open the mouth
    /// halfway. A host with the voice ahead of
    /// time, such as one baking a clip from a file, shows each result this
    /// much earlier; one playing the voice can delay its sound by as much.
    #[must_use]
    pub fn latency(sample_rate: u32) -> f32 {
        let sample_rate = sample_rate.max(1);
        0.75 * window_size(sample_rate) as f32 / sample_rate as f32 + smoothing::HALFWAY
    }

    #[must_use]
    pub const fn reader(&self) -> ShapeReader {
        match self.reader {
            Reader::Fitted(_) => ShapeReader::Fitted,
            Reader::Formants(_) => ShapeReader::Formants,
        }
    }

    /// Hears the voice's next `samples`, in -1..1. A sample that is not
    /// finite is heard as silence.
    pub fn push(&mut self, samples: &[f32]) {
        self.pending
            .extend(samples.iter().map(|&s| if s.is_finite() { s } else { 0.0 }));
        let size = self.window.len();
        let mut read = 0;
        while self.pending.len() - read >= size {
            self.hear(read);
            read += size / 2;
        }
        self.pending.drain(..read);
    }

    /// How loud the voice was at the last hop, 0..1: 0 at the noise floor,
    /// 1 at the speaker's recent loud moments.
    #[must_use]
    pub const fn level(&self) -> f32 {
        self.level
    }

    /// Each of [`LIP_SYNC_VISEMES`] with its weight now, 0..1.
    pub fn visemes(&self) -> impl Iterator<Item = (&'static str, f32)> + '_ {
        LIP_SYNC_VISEMES.into_iter().zip(self.weights)
    }

    /// Raises each of [`LIP_SYNC_VISEMES`] in `visemes` to at least its
    /// weight now; one with no weight is left as it was.
    pub fn raise_visemes(&self, visemes: &mut Weights) {
        for (name, weight) in self.visemes() {
            if weight > 0.0 && visemes.get(name).is_none_or(|w| w < weight) {
                visemes.set(name, weight);
            }
        }
    }

    /// Reads the window starting at `from` in `pending` and steps the weights
    /// by one hop.
    fn hear(&mut self, from: usize) {
        let size = self.window.len();
        let samples = &self.pending[from..from + size];
        let mean = samples.iter().sum::<f32>() / size as f32;
        let energy = samples.iter().map(|s| (s - mean) * (s - mean)).sum::<f32>() / size as f32;
        for (((re, im), s), w) in self
            .re
            .iter_mut()
            .zip(&mut self.im)
            .zip(samples)
            .zip(&self.window)
        {
            *re = (s - mean) * w;
            *im = 0.0;
        }
        self.fft.run(&mut self.re, &mut self.im);
        for (p, (re, im)) in self.power.iter_mut().zip(self.re.iter().zip(&self.im)) {
            *p = re * re + im * im;
        }
        let power = &self.power;
        let total = f32::max(power[1..].iter().sum(), 1e-12);
        let hiss = power[self.high_bin..].iter().sum::<f32>() / total;
        let mut peak = 1;
        for bin in 2..power.len() {
            if power[bin] > power[peak] {
                peak = bin;
            }
        }
        let around_peak: f32 = power[peak - 1..(peak + 2).min(power.len())].iter().sum();

        // Over the whole band: a fricative's own shape keeps the mouth
        // nearly shut, however loud its hiss. Weighted by the window, which
        // is the spectrum's power by Parseval, so a dip between two syllables
        // is not averaged with them. Silence leaves the mouth shut.
        let weighted = total / (HANN_POWER * (size * size / 2) as f32);
        let heard_energy = if energy < SILENT { 0.0 } else { weighted };
        self.level = self.loudness.hear(heard_energy, self.hop_seconds);

        let heard = Heard {
            power,
            energy,
            hiss,
            level: self.level,
        };
        // Read every hop, so a reader's history stays continuous.
        let likely = self.reader.hear(heard);
        let shape = if hiss > PURE {
            one(FRICATIVE)
        } else if around_peak / total > PURE {
            let bin_hz = self.sample_rate as f32 / size as f32;
            one(tone_shape(peak as f32 * bin_hz))
        } else {
            likely
        };
        // Concave, so a soft syllable still shows.
        let open = 1.0 - (1.0 - self.level) * (1.0 - self.level);
        self.step(open, shape);
    }

    /// Moves the mouth for one hop toward being `open` in a `shape`.
    fn step(&mut self, open: f32, shape: [f32; SHAPES]) {
        use smoothing::{ATTACK, BLEND, EASE, OPENING, RELEASE, REST};
        let within = |tau: f32| 1.0 - (-self.hop_seconds / tau).exp();
        // A closed mouth can take on any shape unseen.
        let [opens, turns] = if self.open < REST {
            [ATTACK; 2]
        } else {
            [OPENING, BLEND]
        }
        .map(within);
        let eased = within(EASE);
        let opens = if open < REST { within(RELEASE) } else { opens };
        self.open += (open - self.open) * opens;
        for ((own, weight), target) in self.shape.iter_mut().zip(&mut self.weights).zip(shape) {
            *own += (target - *own) * turns;
            *weight += (self.open * *own - *weight) * eased;
        }
    }
}

/// The analysis window, in samples: about 40 ms, as the shapes were fitted on.
fn window_size(sample_rate: u32) -> usize {
    (sample_rate as usize / 40).next_power_of_two().max(64)
}

/// One shape alone.
fn one(shape: usize) -> [f32; SHAPES] {
    std::array::from_fn(|i| if i == shape { 1.0 } else { 0.0 })
}

/// The shape a pure tone at `hz` makes, as its place among the formants
/// suggests: low is round, high is wide, very high is hiss.
fn tone_shape(hz: f32) -> usize {
    if hz > HIGH_HZ {
        FRICATIVE
    } else if hz > 1800.0 {
        WIDE
    } else if hz < 800.0 {
        ROUND
    } else {
        OPEN
    }
}

/// Loudness against the room and the speaker. The floor sinks to quiet
/// moments at once and creeps up through steady noise; the loud mark jumps to
/// loud moments and sinks slowly, so a quiet speaker opens the mouth as far
/// as a loud one after a few seconds. Both are in dB of mean square.
#[derive(Debug, Clone, Copy)]
struct Loudness {
    floor: f32,
    loud: f32,
}

/// Seconds for the floor to sink most of the way to a quieter moment.
const FLOOR_SINK_SECONDS: f32 = 0.1;
const FLOOR_RISE_DB_PER_SECOND: f32 = 4.0;
const LOUD_SINK_DB_PER_SECOND: f32 = 4.0;
/// Above the floor before the mouth starts to open.
const GATE_DB: f32 = 6.0;
/// Below the loud mark, where the mouth opens fully: a stressed syllable
/// reaches it and the others open less.
const FULL_BELOW_LOUD_DB: f32 = 3.0;
/// The loud mark never sits closer to the floor than this.
const RANGE_DB: f32 = 24.0;
const QUIETEST_DB: f32 = -100.0;

impl Default for Loudness {
    /// A quiet room, and ordinary speech as loud.
    fn default() -> Self {
        Self {
            floor: -70.0,
            loud: -26.0,
        }
    }
}

impl Loudness {
    /// Hears `energy`, a mean square, `seconds` after the last; returns 0..1,
    /// linear in energy between the gate and full.
    fn hear(&mut self, energy: f32, seconds: f32) -> f32 {
        let db = (10.0 * energy.max(1e-12).log10()).max(QUIETEST_DB);
        self.floor = if db < self.floor {
            self.floor + (db - self.floor) * (1.0 - (-seconds / FLOOR_SINK_SECONDS).exp())
        } else {
            (self.floor + FLOOR_RISE_DB_PER_SECOND * seconds).min(db)
        };
        self.loud = (self.loud - LOUD_SINK_DB_PER_SECOND * seconds)
            .max(db)
            .max(self.floor + RANGE_DB);
        let power = |db: f32| 10f32.powf(db / 10.0);
        let gate = power(self.floor + GATE_DB);
        let full = power(self.loud - FULL_BELOW_LOUD_DB);
        ((energy - gate) / (full - gate)).clamp(0.0, 1.0)
    }
}
