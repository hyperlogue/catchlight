#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

use std::path::Path;

use catchlight_core::{InterpolateMode, Model, ModelFormat, Puppet, load_model};
use catchlight_extension_animations::{Clip, Keyframe, Lane, LaneTarget};
use catchlight_extension_humanoid::Humanoid;
use catchlight_player::{ClipSeek, Voice, read_wav, write_wav};

fn lan() -> Model {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan.clm");
    load_model(&std::fs::read(path).unwrap(), ModelFormat::Clm).unwrap()
}

/// Three seconds at 60 frames a second, turning the head and back.
fn head_turn() -> Clip {
    let key = |frame, value| Keyframe { frame, value };
    Clip {
        name: "head turn".into(),
        timestep: 1.0 / 60.0,
        length: 180,
        lead_in: None,
        lead_out: None,
        lanes: vec![Lane::new(
            LaneTarget::Control("head_yaw".into()),
            InterpolateMode::Linear,
            vec![key(0, 0.0), key(40, 1.0), key(100, -1.0), key(179, 0.0)],
        )],
    }
}

/// Everything a render reads off the puppet, bit for bit.
fn state(puppet: &Puppet) -> Vec<u32> {
    let mut out = Vec::new();
    for id in puppet.param_ids() {
        out.push(puppet.param_value(id).map_or(u32::MAX, f32::to_bits));
    }
    for (idx, _) in puppet.iter() {
        if let Some(deform) = puppet.combined_deform(idx) {
            out.extend(deform.iter().flat_map(|v| [v.x.to_bits(), v.y.to_bits()]));
        }
        out.extend(
            puppet
                .transforms()
                .get(idx)
                .to_cols_array()
                .map(f32::to_bits),
        );
    }
    out
}

#[test]
fn a_frame_is_the_same_however_it_is_reached() {
    let model = lan();
    assert!(
        model
            .extension::<Humanoid>()
            .unwrap()
            .mapping("head_yaw")
            .is_some(),
        "the fixture turns its head"
    );
    let fresh = || ClipSeek::new(&model, head_turn(), None);

    let straight = state(fresh().seek(&model, 150));

    let mut wandering = fresh();
    wandering.seek(&model, 170);
    wandering.seek(&model, 20);
    assert_eq!(
        state(wandering.seek(&model, 150)),
        straight,
        "from the state kept at two seconds, after other frames"
    );
    assert_eq!(state(wandering.seek(&model, 150)), straight, "again");

    let mut onward = fresh();
    onward.seek(&model, 130);
    assert_eq!(
        state(onward.seek(&model, 150)),
        straight,
        "from an earlier frame onward"
    );

    let rest = state(fresh().puppet());
    assert_ne!(straight, rest, "the head moved");
    assert_eq!(fresh().frame_at(2.5), 150);
    assert_eq!(fresh().frame_at(99.0), 179, "clamped to the clip");
    assert_eq!(fresh().frame_at(-1.0), 0);
}

/// A vowel at 120 Hz with its first formants where "ah" has them.
fn vowel(rate: u32, seconds: f32) -> Vec<f32> {
    let fs = rate as f32;
    let (mut phase, mut source) = (0.0f32, 0.0f32);
    let mut voice: Vec<f32> = (0..(seconds * fs) as usize)
        .map(|_| {
            phase += 120.0 / fs;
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
    for (hz, bandwidth) in [(750.0f32, 80.0f32), (1200.0, 100.0), (2600.0, 120.0)] {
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
    voice.iter().map(|s| 0.3 * s / peak).collect()
}

#[test]
fn a_voice_moves_the_mouth_while_it_sounds() {
    let model = lan();
    let rate = 16_000;
    // Silence, a second of vowel, silence.
    let mut samples = vec![0.0; rate as usize];
    samples.extend(vowel(rate, 1.0));
    samples.extend(vec![0.0; rate as usize]);
    let voice: Voice = read_wav(&write_wav(&samples, rate, 2)).unwrap();
    let mut talking = ClipSeek::new(&model, head_turn(), Some(voice.clone()));
    let mut silent = ClipSeek::new(&model, head_turn(), None);

    talking.seek(&model, 30);
    assert!(
        talking.heard_visemes().iter().all(|(_, w)| w < 0.05),
        "quiet before the voice: {:?}",
        talking.heard_visemes()
    );
    let speaking = state(talking.seek(&model, 90));
    let open = talking
        .heard_visemes()
        .iter()
        .fold(0.0f32, |most, (_, w)| most.max(w));
    assert!(
        open > 0.3,
        "the vowel opens the mouth: {:?}",
        talking.heard_visemes()
    );
    assert_ne!(speaking, state(silent.seek(&model, 90)));

    let mut again = ClipSeek::new(&model, head_turn(), Some(voice));
    again.seek(&model, 170);
    assert_eq!(
        state(again.seek(&model, 90)),
        speaking,
        "the voice is heard the same after a seek back"
    );
}
