use catchlight_extension_expressions::{LIP_SYNC_VISEMES, LipSync, ShapeReader, Weights};

const RATES: [u32; 5] = [8000, 16_000, 24_000, 44_100, 48_000];
const READERS: [ShapeReader; 2] = [ShapeReader::Fitted, ShapeReader::Formants];

fn tone(rate: u32, hz: f32, amplitude: f32, seconds: f32) -> Vec<f32> {
    (0..(seconds * rate as f32) as usize)
        .map(|i| amplitude * (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin())
        .collect()
}

/// Partials on 200 Hz falling in level, as a voiced vowel's would.
fn chord(rate: u32, gain: f32, dc: f32, seconds: f32) -> Vec<f32> {
    (0..(seconds * rate as f32) as usize)
        .map(|i| {
            let t = i as f32 / rate as f32;
            let partial = |hz: f32, level: f32| level * (std::f32::consts::TAU * hz * t).sin();
            gain * (partial(200.0, 1.0)
                + partial(600.0, 0.8)
                + partial(1200.0, 0.6)
                + partial(2400.0, 0.4))
                + dc
        })
        .collect()
}

/// A vowel at pitch `f0` Hz with its first three formants at `formants` Hz:
/// a softened pulse train through one resonance for each.
fn vowel(rate: u32, f0: f32, formants: [f32; 3], seconds: f32) -> Vec<f32> {
    let fs = rate as f32;
    let (mut phase, mut source) = (0.0, 0.0);
    let mut voice: Vec<f32> = (0..(seconds * fs) as usize)
        .map(|_| {
            phase += f0 / fs;
            let pulse = if phase >= 1.0 {
                phase -= 1.0;
                1.0
            } else {
                0.0
            };
            source = 0.9 * source + pulse;
            source
        })
        .collect();
    for (hz, bandwidth) in formants.into_iter().zip([80.0, 100.0, 120.0]) {
        let radius = (-std::f32::consts::PI * bandwidth / fs).exp();
        let pull = 2.0 * radius * (std::f32::consts::TAU * hz / fs).cos();
        let (mut last, mut before) = (0.0, 0.0);
        for sample in &mut voice {
            let out = *sample + pull * last - radius * radius * before;
            (before, last) = (last, out);
            *sample = out;
        }
    }
    let peak = voice.iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
    voice.iter().map(|s| 0.2 * s / peak).collect()
}

/// An adult man's vowels, as their first three formants in Hz, with the
/// viseme each should read as.
const VOWELS: [(&str, [f32; 3]); 5] = [
    ("iy", [300.0, 2300.0, 3000.0]),
    ("iy", [450.0, 2000.0, 2600.0]),
    ("ae", [750.0, 1200.0, 2600.0]),
    ("uw", [480.0, 900.0, 2500.0]),
    ("uw", [320.0, 850.0, 2300.0]),
];

fn heard(rate: u32, voice: &[f32]) -> LipSync {
    heard_by(ShapeReader::default(), rate, voice)
}

fn heard_by(reader: ShapeReader, rate: u32, voice: &[f32]) -> LipSync {
    let mut sync = LipSync::with_reader(rate, reader);
    sync.push(voice);
    sync
}

fn weights(sync: &LipSync) -> Vec<f32> {
    sync.visemes().map(|(_, w)| w).collect()
}

/// Each weight's share of their sum: the shape, whatever its loudness.
fn shares(sync: &LipSync) -> Vec<f32> {
    let w = weights(sync);
    let total: f32 = w.iter().sum();
    w.into_iter().map(|x| x / total).collect()
}

fn every_reader_and_rate() -> impl Iterator<Item = (ShapeReader, u32)> {
    READERS
        .into_iter()
        .flat_map(|r| RATES.map(|rate| (r, rate)))
}

/// The viseme holding the most weight.
fn strongest(sync: &LipSync) -> &'static str {
    sync.visemes()
        .fold(
            ("", 0.0),
            |best, (name, w)| if w > best.1 { (name, w) } else { best },
        )
        .0
}

#[test]
fn a_low_tone_is_round_a_high_one_wide_and_hiss_a_fricative() {
    for (reader, rate) in every_reader_and_rate() {
        let mut sync = LipSync::with_reader(rate, reader);
        sync.push(&tone(rate, 300.0, 0.3, 0.4));
        assert_eq!(strongest(&sync), "uw", "{reader:?} {rate} Hz");
        sync.push(&tone(rate, 2400.0, 0.3, 0.4));
        assert_eq!(strongest(&sync), "iy", "{reader:?} {rate} Hz");
        if rate >= 16_000 {
            sync.push(&tone(rate, 3600.0, 0.3, 0.4));
            assert_eq!(strongest(&sync), "ss", "{reader:?} {rate} Hz");
        }
    }
}

#[test]
fn the_formants_read_a_vowel_open_wide_or_round_at_any_pitch() {
    for rate in RATES {
        for f0 in [110.0, 220.0] {
            for (viseme, formants) in VOWELS {
                let sync = heard_by(ShapeReader::Formants, rate, &vowel(rate, f0, formants, 0.5));
                assert_eq!(strongest(&sync), viseme, "{rate} Hz, {f0} Hz {formants:?}");
            }
        }
    }
}

#[test]
fn the_formants_read_a_higher_voice_like_a_lower_one_once_heard() {
    let rate = 48_000;
    // "hoed", between round and open, after a few seconds of other vowels;
    // the higher voice's formants all sit a fifth higher.
    let read = |scale: f32, f0: f32, warm: bool| {
        let scaled = |formants: [f32; 3]| formants.map(|hz| hz * scale);
        let mut voice = Vec::new();
        while warm && voice.len() < 8 * rate as usize {
            for (_, formants) in VOWELS.iter().chain(&[("ae", [700.0, 1750.0, 2600.0])]) {
                voice.extend(vowel(rate, f0, scaled(*formants), 0.25));
            }
        }
        voice.extend(vowel(rate, f0, scaled([520.0, 950.0, 2500.0]), 0.3));
        shares(&heard_by(ShapeReader::Formants, rate, &voice))
    };
    let lower = read(1.0, 110.0, true);
    let higher = read(1.25, 220.0, true);
    let unheard = read(1.25, 220.0, false);
    let apart = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).sum::<f32>();
    assert!(
        apart(&lower, &higher) < 0.5 * apart(&lower, &unheard),
        "{lower:?} {higher:?} {unheard:?}"
    );
}

/// Seconds until the mouth is as `there` says once the voice goes on with
/// `then`. Where that starts within a hop varies the delay, so it is a mean.
fn delay(
    (reader, rate): (ShapeReader, u32),
    first: impl Fn(f32) -> Vec<f32>,
    then: &[f32],
    there: impl Fn(&[f32]) -> bool,
) -> Option<f32> {
    let step = rate as usize / 1000;
    let delays = (0..8).map(|phase| {
        let mut sync = LipSync::with_reader(rate, reader);
        sync.push(&first(0.5 + phase as f32 * 0.002));
        let heard = then.chunks(step).position(|chunk| {
            sync.push(chunk);
            there(&weights(&sync))
        });
        Some(((heard? + 1) * step) as f32 / rate as f32)
    });
    Some(delays.sum::<Option<f32>>()? / 8.0)
}

#[test]
fn the_mouth_opens_its_latency_after_a_voice_starts_and_turns_a_little_later() {
    for (reader, rate) in every_reader_and_rate() {
        let latency = LipSync::latency(rate);
        let silence = |seconds: f32| vec![0.0; (seconds * rate as f32) as usize];
        let round = |seconds: f32| tone(rate, 300.0, 0.2, seconds);
        let opens = delay((reader, rate), silence, &round(0.25), |w| {
            w.iter().sum::<f32>() > 0.5
        })
        .unwrap();
        assert!(
            (opens - latency).abs() < 0.015,
            "{reader:?} {rate} Hz: {opens} against {latency}"
        );
        let wide = tone(rate, 2400.0, 0.2, 0.25);
        let turns = delay((reader, rate), round, &wide, |w| w[1] > w[2]).unwrap();
        assert!(
            (latency..latency + 0.06).contains(&turns),
            "{reader:?} {rate} Hz: {turns} against {latency}"
        );
    }
}

#[test]
fn a_moment_of_a_softer_voice_or_another_shape_hardly_moves_the_mouth() {
    for (reader, rate) in every_reader_and_rate() {
        let round = |seconds: f32, amplitude: f32| tone(rate, 300.0, amplitude, seconds);
        let softer = round(0.05, 0.08);
        let wide = tone(rate, 2400.0, 0.2, 0.02);
        for (moment, kept) in [(softer, 0.62), (wide, 0.45)] {
            let mut sync = LipSync::with_reader(rate, reader);
            sync.push(&round(0.5, 0.2));
            let still = weights(&sync)[2];
            let voice = [moment, round(0.3, 0.2)].concat();
            for chunk in voice.chunks(rate as usize / 100) {
                sync.push(chunk);
                let share = weights(&sync)[2] / still;
                assert!(share > kept, "{reader:?} {rate} Hz: {share} of {kept}");
            }
        }
    }
}

#[test]
fn silence_closes_the_mouth_and_a_steady_offset_is_not_speech() {
    for (reader, rate) in every_reader_and_rate() {
        let mut sync = LipSync::with_reader(rate, reader);
        sync.push(&chord(rate, 0.1, 0.0, 0.5));
        assert!(
            weights(&sync).iter().sum::<f32>() > 0.8,
            "{reader:?} {rate} Hz"
        );
        sync.push(&vec![0.0; rate as usize]);
        assert!(
            weights(&sync).iter().all(|&w| w < 0.01),
            "{reader:?} {rate} Hz"
        );
        assert_eq!(sync.level(), 0.0);
        sync.push(&vec![0.25; rate as usize]);
        assert!(
            weights(&sync).iter().all(|&w| w < 0.01),
            "{reader:?} {rate} Hz"
        );
    }
}

#[test]
fn the_mouth_shuts_in_the_gap_between_two_words() {
    for (reader, rate) in every_reader_and_rate() {
        let mut sync = LipSync::with_reader(rate, reader);
        sync.push(&chord(rate, 0.1, 0.0, 0.4));
        let open = weights(&sync).iter().sum::<f32>();
        sync.push(&vec![0.0; rate as usize / 10]);
        let shut = weights(&sync).iter().sum::<f32>();
        assert!(shut < 0.25 * open, "{reader:?} {rate} Hz: {shut} of {open}");
        sync.push(&chord(rate, 0.1, 0.0, 0.2));
        let again = weights(&sync).iter().sum::<f32>();
        assert!(
            again > 0.7 * open,
            "{reader:?} {rate} Hz: {again} of {open}"
        );
    }
}

#[test]
fn the_result_does_not_depend_on_how_the_samples_are_pushed() {
    for (reader, rate) in every_reader_and_rate() {
        let mut voice = chord(rate, 0.1, 0.0, 0.4);
        voice.extend(vowel(rate, 150.0, VOWELS[2].1, 0.3));
        voice.extend(tone(rate, 300.0, 0.2, 0.3));
        voice.extend(vec![0.0; rate as usize / 5]);
        let whole = heard_by(reader, rate, &voice);
        for chunk in [1, 127, 512, 4096] {
            let mut sync = LipSync::with_reader(rate, reader);
            for part in voice.chunks(chunk) {
                sync.push(part);
            }
            assert_eq!(
                weights(&sync),
                weights(&whole),
                "{reader:?} {rate} Hz in {chunk}s"
            );
            assert_eq!(sync.level(), whole.level());
        }
    }
}

#[test]
fn the_shape_survives_gain_and_offset() {
    for (reader, rate) in every_reader_and_rate() {
        let shape = |voice: &[f32]| shares(&heard_by(reader, rate, voice));
        let reference = shape(&chord(rate, 0.1, 0.0, 0.5));
        for other in [chord(rate, 0.3, 0.0, 0.5), chord(rate, 0.1, 0.1, 0.5)] {
            let other = shape(&other);
            assert!(
                reference
                    .iter()
                    .zip(&other)
                    .all(|(a, b)| (a - b).abs() < 0.05),
                "{reader:?} {rate} Hz: {reference:?} {other:?}"
            );
        }
    }
}

/// Bursts of `amplitude` for 0.2 s with 0.1 s gaps, over `seconds`.
fn syllables(rate: u32, amplitude: f32, seconds: f32) -> Vec<f32> {
    let mut voice = Vec::new();
    while (voice.len() as f32) < seconds * rate as f32 {
        voice.extend(chord(rate, amplitude, 0.0, 0.2));
        voice.extend(vec![0.0; rate as usize / 10]);
    }
    voice
}

#[test]
fn a_quiet_voice_opens_the_mouth_as_far_as_a_loud_one_within_seconds() {
    let rate = 48_000;
    let mouth = |amplitude: f32, seconds: f32| {
        let mut voice = syllables(rate, amplitude, seconds);
        voice.extend(chord(rate, amplitude, 0.0, 0.15));
        weights(&heard(rate, &voice)).iter().sum::<f32>()
    };
    let loud = mouth(0.2, 0.0);
    assert!(loud > 0.7, "{loud}");
    assert!(mouth(0.004, 0.0) < 0.5 * loud, "quiet at first");
    let adapted = mouth(0.004, 6.0);
    assert!((adapted - loud).abs() < 0.1, "{adapted} {loud}");
}

#[test]
fn steady_noise_becomes_the_floor() {
    let rate = 48_000;
    // A hum under the speech band's shapes: low, and steady.
    let mut sync = heard(rate, &tone(rate, 150.0, 0.01, 20.0));
    assert!(sync.level() < 0.05, "{}", sync.level());
    sync.push(&chord(rate, 0.2, 0.0, 0.2));
    assert!(sync.level() > 0.9, "{}", sync.level());
}

#[test]
fn raising_keeps_a_higher_weight_and_adds_none_for_a_closed_mouth() {
    let rate = 48_000;
    let closed = LipSync::new(rate);
    let mut visemes = Weights::new();
    closed.raise_visemes(&mut visemes);
    assert!(visemes.is_empty());

    let sync = heard(rate, &tone(rate, 300.0, 0.3, 0.4));
    let round = sync.visemes().find(|(n, _)| *n == "uw").unwrap().1;
    let mut visemes: Weights = [("uw", 1.0), ("pp", 0.5)].into_iter().collect();
    sync.raise_visemes(&mut visemes);
    assert_eq!(visemes.get("uw"), Some(1.0));
    assert_eq!(visemes.get("pp"), Some(0.5));

    let mut visemes = Weights::new();
    sync.raise_visemes(&mut visemes);
    assert_eq!(visemes.get("uw"), Some(round));
    assert!(visemes.iter().all(|(n, _)| LIP_SYNC_VISEMES.contains(&n)));
}

#[test]
fn samples_that_are_not_finite_are_heard_as_silence() {
    for reader in READERS {
        let sync = heard_by(reader, 48_000, &[f32::NAN; 9600]);
        assert!(weights(&sync).iter().all(|&w| w == 0.0));
        assert_eq!(sync.reader(), reader);
    }
}
