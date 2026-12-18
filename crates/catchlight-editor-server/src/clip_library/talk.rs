//! Talking to a sound: lip sync reads the visemes from it, frame by frame
//! as a review clip plays it, and they are written as lanes the agent can
//! edit.

use catchlight_editor_protocol::ExpressionCue;
use catchlight_extension_expressions::{LIP_SYNC_VISEMES, LipSync};
use catchlight_player::Voice;

use super::score::{Score, Target, frames, time};
use super::standard::life;
use super::{Cast, Made, RATE, Shot, note};
use crate::EditorError;

/// How far a written viseme lane may stray from what lip sync heard.
const TOLERANCE: f32 = 0.02;
/// A viseme lip sync never raised past this is left out.
const HEARD: f32 = 0.01;
/// Seconds an expression takes to fade in or out.
const FADE: f32 = 0.25;
/// Seconds past the sound's end.
pub const TAIL: f32 = 0.5;
/// The most moments of the mouth open widest a talk clip marks.
const SPOKEN: usize = 8;
/// The visemes' summed weight a marked moment reaches.
const OPEN: f32 = 0.3;
/// Seconds either side of a marked moment in which the mouth opens less.
const APART: f32 = 0.25;

fn bad(why: impl Into<String>) -> EditorError {
    EditorError::BadRequest(why.into())
}

/// What lip sync gives each of [`LIP_SYNC_VISEMES`] at each of `count`
/// frames, as a review clip's seek hears the voice: its latency early.
fn heard(voice: &Voice, count: u32) -> Vec<[f32; LIP_SYNC_VISEMES.len()]> {
    let mut sync = LipSync::new(voice.sample_rate);
    let latency = LipSync::latency(voice.sample_rate);
    let rate = voice.sample_rate as f32;
    let mut pushed = 0;
    (0..count)
        .map(|frame| {
            let until = ((frame as f32 / RATE + latency) * rate).max(0.0) as usize;
            let until = until.min(voice.samples.len());
            if until > pushed {
                sync.push(&voice.samples[pushed..until]);
                pushed = until;
            }
            let mut weights = [0.0; LIP_SYNC_VISEMES.len()];
            for (slot, (_, weight)) in weights.iter_mut().zip(sync.visemes()) {
                *slot = weight;
            }
            weights
        })
        .collect()
}

/// The frames of `values` that keep it within `tolerance` when read
/// linearly between them, the first and last always.
pub fn simplify(values: &[f32], tolerance: f32) -> Vec<(u32, f32)> {
    let Some(last) = values.len().checked_sub(1) else {
        return Vec::new();
    };
    let mut keep = vec![false; values.len()];
    keep[0] = true;
    keep[last] = true;
    let mut spans = vec![(0, last)];
    while let Some((a, b)) = spans.pop() {
        let mut worst = (0.0, a);
        for (i, &value) in values.iter().enumerate().take(b).skip(a + 1) {
            let t = (i - a) as f32 / (b - a) as f32;
            let off = (value - (values[a] + (values[b] - values[a]) * t)).abs();
            if off > worst.0 {
                worst = (off, i);
            }
        }
        if worst.0 > tolerance {
            keep[worst.1] = true;
            spans.push((a, worst.1));
            spans.push((worst.1, b));
        }
    }
    keep.iter()
        .enumerate()
        .filter(|(_, kept)| **kept)
        .map(|(i, _)| (i as u32, values[i]))
        .collect()
}

/// The frames where the mouth opens widest, each with the viseme strongest
/// there, at most [`SPOKEN`] spread over the sound.
fn widest(heard: &[[f32; LIP_SYNC_VISEMES.len()]], written: &[usize]) -> Vec<(u32, usize)> {
    let open: Vec<f32> = heard
        .iter()
        .map(|w| written.iter().map(|&i| w[i]).sum())
        .collect();
    let apart = frames(APART) as usize;
    let peaks: Vec<usize> = (0..open.len())
        .filter(|&i| {
            let (before, after) = (i.saturating_sub(apart), (i + apart + 1).min(open.len()));
            open[i] >= OPEN
                && open[before..i].iter().all(|&o| o < open[i])
                && open[i + 1..after].iter().all(|&o| o <= open[i])
        })
        .collect();
    let kept = peaks.len().min(SPOKEN);
    (0..kept)
        .map(|k| peaks[k * peaks.len() / kept])
        .map(|frame| {
            let strongest = written
                .iter()
                .copied()
                .max_by(|&a, &b| heard[frame][a].total_cmp(&heard[frame][b]))
                .unwrap_or_default();
            (frame as u32, strongest)
        })
        .collect()
}

/// Writes the visemes lip sync hears in `voice` from the clip's start, and
/// marks where the mouth opens widest; the visemes written.
pub fn lip_sync(score: &mut Score, voice: &Voice) -> Vec<&'static str> {
    let count = frames(voice.duration()) + 1;
    let heard = heard(voice, count);
    let mut written = Vec::new();
    let mut slots = Vec::new();
    for (i, viseme) in LIP_SYNC_VISEMES.into_iter().enumerate() {
        let values: Vec<f32> = heard.iter().map(|w| w[i]).collect();
        if values.iter().all(|v| *v < HEARD) {
            continue;
        }
        if score.key(
            &Target::Viseme(viseme.to_owned()),
            &simplify(&values, TOLERANCE),
        ) {
            written.push(viseme);
            slots.push(i);
        }
    }
    for (frame, slot) in widest(&heard, &slots) {
        score.mark_at(time(frame), format!("says {}", LIP_SYNC_VISEMES[slot]));
    }
    written
}

/// Fades each of `cues` in and out over the clip, refusing an expression
/// the model lacks or a time or weight out of range.
pub fn cue(
    score: &mut Score,
    cast: &Cast,
    cues: &[ExpressionCue],
    end: f32,
) -> Result<(), EditorError> {
    for cue in cues {
        if !cast.has_expression(&cue.name) {
            return Err(bad(format!(
                "the model has no expression {:?}; it has {}",
                cue.name,
                if cast.expressions.is_empty() {
                    "none".to_owned()
                } else {
                    cast.expressions.join(", ")
                }
            )));
        }
        let to = cue.to.unwrap_or(end);
        let weight = cue.weight.unwrap_or(1.0);
        if !(cue.from.is_finite() && cue.from >= 0.0 && to.is_finite() && to > cue.from) {
            return Err(bad(format!(
                "expression {:?} runs from a time at or after 0 to a later one",
                cue.name
            )));
        }
        if !(weight.is_finite() && weight > 0.0 && weight <= 1.0) {
            return Err(bad(format!(
                "expression {:?}'s weight is above 0 and at most 1",
                cue.name
            )));
        }
        let target = Target::Expression(cue.name.clone());
        score.swell(&target, cue.from, to.min(end), weight, FADE);
        score.mark_at(cue.from + FADE, format!("{} {weight}", cue.name));
    }
    Ok(())
}

/// A clip that talks to `voice`, the face alive around the mouth, with
/// `cues`' expressions.
pub fn talk(
    cast: &Cast,
    voice: &Voice,
    title: Option<&str>,
    text: Option<&str>,
    cues: &[ExpressionCue],
) -> Result<Made, EditorError> {
    if cast.visemes.is_empty() {
        return Err(bad("the model has no visemes for lip sync to play"));
    }
    let seconds = voice.duration();
    let mut score = Score::new(cast);
    let spoken = lip_sync(&mut score, voice);
    if spoken.is_empty() {
        return Err(bad(format!(
            "lip sync heard none of {} in the sound, or the model has none of them",
            LIP_SYNC_VISEMES.join(", ")
        )));
    }
    life(&mut score, 0.0, seconds + TAIL);
    cue(&mut score, cast, cues, seconds + TAIL)?;
    score.hold(seconds + TAIL);
    let (lanes, length, marks) = score.finish(0.0);
    let title = title
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("Talking");
    Ok(Made {
        name: "talk".to_owned(),
        title: title.to_owned(),
        timestep: 1.0 / RATE,
        length,
        lanes,
        camera: cast.camera(Shot::Head),
        cell: cast.cell(Shot::Head),
        note: Some(note(&match text.map(str::trim).filter(|t| !t.is_empty()) {
            Some(text) => format!("Says: {text}"),
            None => format!(
                "Talking to its sound: lip sync plays {}.",
                spoken.join(", ")
            ),
        })),
        marks,
    })
}
