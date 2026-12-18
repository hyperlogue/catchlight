//! Following a person in a reference video: the face tracking saw in each
//! frame mapped to controls and steadied as Stage maps and steadies a
//! camera's, then written on the clip clock with as few keys as keep it.
#![cfg_attr(
    not(any(test, all(feature = "tracking", not(target_arch = "wasm32")))),
    expect(
        dead_code,
        reason = "a host without the tracker has no frames to follow until its client tracks them"
    )
)]

use std::collections::BTreeSet;

use catchlight_extension_humanoid::ControlValues;
use catchlight_player::Voice;
use catchlight_tracking::{HeadTurn, Steady, TrackedFace, body_controls};

use super::score::{Score, Target, frames, time};
use super::talk::{lip_sync, simplify};
use super::{Cast, Made, RATE, Shot, note};
use crate::EditorError;

/// The least share of frames a face must be tracked in.
const MIN_TRACKED: f32 = 0.5;
/// Seconds of lost frames the clip carries the face across, as tracking
/// drops a frame or two in a turn or a blink; a longer loss eases to rest
/// as Stage does.
const BRIDGE: f32 = 0.25;
/// How far a written lane may stray from the steadied performance.
const TOLERANCE: f32 = 0.02;
/// A control that never strays further from rest is left out.
const STILL: f32 = 0.03;
/// The most moments of a control at its farthest the clip marks.
const MARKS: usize = 8;
/// A marked control moves at least this far over the clip.
const MARKED: f32 = 0.25;
/// Seconds between marked moments.
const APART: f32 = 0.4;

fn bad(why: impl Into<String>) -> EditorError {
    EditorError::BadRequest(why.into())
}

/// One frame of a video as tracking saw it.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    /// From the clip's start.
    pub seconds: f32,
    /// `None` where no face was found.
    pub face: Option<TrackedFace>,
}

/// What of the person a clip follows: the face and the head's turn, and
/// the body's move as the head shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts {
    pub face: bool,
    pub body: bool,
}

impl Parts {
    fn wants(self, control: &str) -> bool {
        if control.starts_with("body_") {
            self.body
        } else {
            self.face
        }
    }
}

/// Where the video's span lies in it, in seconds, for the note.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub from: f32,
    pub to: f32,
}

/// The middle value of `values`; 0 when there are none.
fn median(mut values: Vec<f32>) -> f32 {
    values.sort_by(f32::total_cmp);
    values.get(values.len() / 2).copied().unwrap_or_default()
}

/// The controls each frame's face holds, as the character's own sides take
/// them, `None` where no face was found. The head turns, and the body moves
/// with the head's travel, from where the person holds them most: a camera
/// rarely faces them squarely, and a drawn face reads as turned.
fn held(seen: &[Seen], parts: Parts) -> Vec<Option<ControlValues>> {
    let faces = || seen.iter().filter_map(|s| s.face.as_ref());
    let positions: Vec<_> = faces().filter_map(|f| f.position).collect();
    let rest = glam::Vec2::new(
        median(positions.iter().map(|p| p.x).collect()),
        median(positions.iter().map(|p| p.y).collect()),
    );
    let turns: Vec<HeadTurn> = faces().filter_map(|f| f.head).collect();
    let facing = HeadTurn {
        yaw: median(turns.iter().map(|t| t.yaw).collect()),
        pitch: median(turns.iter().map(|t| t.pitch).collect()),
        roll: median(turns.iter().map(|t| t.roll).collect()),
    };
    seen.iter()
        .map(|s| {
            let mut face = s.face.clone()?;
            face.head = face.head.map(|turn| HeadTurn {
                yaw: turn.yaw - facing.yaw,
                pitch: turn.pitch - facing.pitch,
                roll: turn.roll - facing.roll,
            });
            let mut all = face.controls(false);
            if let Some(position) = face.position {
                for (name, value) in body_controls(position.truncate() - rest, false).iter() {
                    all.set(name, value);
                }
            }
            let mut wanted = ControlValues::new();
            for (name, value) in all.iter().filter(|(name, _)| parts.wants(name)) {
                wanted.set(name, value);
            }
            Some(wanted)
        })
        .collect()
}

/// Carries the face across each run of lost frames at most [`BRIDGE`]
/// long with a face on both sides, straight from one to the other.
fn bridge(seen: &[Seen], held: &mut [Option<ControlValues>]) {
    let mut i = 0;
    while i < held.len() {
        if held[i].is_some() {
            i += 1;
            continue;
        }
        let gap = i;
        while i < held.len() && held[i].is_none() {
            i += 1;
        }
        let (Some(before), true) = (gap.checked_sub(1), i < held.len()) else {
            continue;
        };
        let span = seen[i].seconds - seen[before].seconds;
        if !(span > 0.0 && span <= BRIDGE) {
            continue;
        }
        let (Some(from), Some(to)) = (held[before].clone(), held[i].clone()) else {
            continue;
        };
        for (k, slot) in held.iter_mut().enumerate().take(i).skip(gap) {
            let t = (seen[k].seconds - seen[before].seconds) / span;
            let mut between = ControlValues::new();
            for (name, a) in from.iter() {
                let b = to.get(name).unwrap_or(a);
                between.set(name, a + (b - a) * t);
            }
            *slot = Some(between);
        }
    }
}

/// `values`, one per tracked frame at `at`, read on the clip clock for
/// `count` frames: straight between tracked frames, held past either end.
fn on_clock(at: &[f32], values: &[f32], count: u32) -> Vec<f32> {
    let mut i = 0;
    (0..count)
        .map(|frame| {
            let t = frame as f32 / RATE;
            while i + 1 < at.len() && at[i + 1] <= t {
                i += 1;
            }
            match (at.get(i), at.get(i + 1)) {
                (Some(&a), Some(&b)) if t > a && b > a => {
                    values[i] + (values[i + 1] - values[i]) * (t - a) / (b - a)
                }
                _ => values.get(i).copied().unwrap_or_default(),
            }
        })
        .collect()
}

/// The moments where the controls written that move reach farthest from
/// rest, each first, at most [`MARKS`] and [`APART`] from each other, with
/// what each holds there.
fn farthest(written: &[(String, Vec<f32>)]) -> Vec<(u32, String)> {
    let mut peaks: Vec<(f32, u32, String)> = written
        .iter()
        .filter_map(|(name, values)| {
            let (low, high) = values
                .iter()
                .fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
            if high - low < MARKED {
                return None;
            }
            let mut peak: Option<(usize, f32)> = None;
            for (frame, &value) in values.iter().enumerate() {
                if peak.is_none_or(|(_, p)| value.abs() > p.abs()) {
                    peak = Some((frame, value));
                }
            }
            let (frame, value) = peak?;
            Some((value.abs(), frame as u32, format!("{name} {value:+.2}")))
        })
        .collect();
    peaks.sort_by(|a, b| b.0.total_cmp(&a.0));
    let apart = frames(APART);
    let mut kept: Vec<(u32, String)> = Vec::new();
    for (_, frame, label) in peaks {
        if kept.len() < MARKS && kept.iter().all(|(f, _)| f.abs_diff(frame) >= apart) {
            kept.push((frame, label));
        }
    }
    kept
}

/// A clip following the person `seen`, frame by frame from the clip's start
/// over `seconds`, as `parts` asks, with `voice`'s visemes; and the share of
/// frames a face was tracked in. It refuses a video whose face was tracked
/// in fewer than half its frames.
pub fn video(
    cast: &Cast,
    seen: &[Seen],
    seconds: f32,
    parts: Parts,
    voice: Option<&Voice>,
    title: Option<&str>,
    span: Span,
) -> Result<(Made, f32), EditorError> {
    if seen.is_empty() {
        return Err(bad("the video has no frames there"));
    }
    let found = seen.iter().filter(|s| s.face.is_some()).count();
    let share = found as f32 / seen.len() as f32;
    if share < MIN_TRACKED {
        return Err(bad(format!(
            "a face was tracked in {found} of the video's {} frames ({:.0}%), fewer than \
             half: it needs one face, lit and mostly toward the camera, and a drawn face \
             often fails; choose a span where it shows with from and to",
            seen.len(),
            share * 100.0
        )));
    }

    let mut held = held(seen, parts);
    bridge(seen, &mut held);
    let mut steady = Steady::new();
    let mut last = None;
    let poses: Vec<ControlValues> = seen
        .iter()
        .zip(&held)
        .map(|(s, held)| {
            let dt = last.map_or(0.0, |last| s.seconds - last);
            last = Some(s.seconds);
            match held {
                Some(controls) => steady.see(controls, dt).clone(),
                None => steady.lose(dt).clone(),
            }
        })
        .collect();

    let at: Vec<f32> = seen.iter().map(|s| s.seconds).collect();
    let count = frames(seconds) + 1;
    let names: BTreeSet<&str> = poses
        .iter()
        .flat_map(|p| p.iter().map(|(n, _)| n))
        .collect();
    let mut score = Score::new(cast);
    let mut written = Vec::new();
    for name in names {
        let tracked: Vec<f32> = poses.iter().map(|p| p.get(name).unwrap_or(0.0)).collect();
        let values = on_clock(&at, &tracked, count);
        if values.iter().all(|v| v.abs() < STILL) {
            continue;
        }
        if score.key(&Target::control(name), &simplify(&values, TOLERANCE)) {
            written.push((name.to_owned(), values));
        }
    }
    let spoken = voice.map(|voice| lip_sync(&mut score, voice));
    if written.is_empty() && spoken.as_ref().is_none_or(Vec::is_empty) {
        return Err(bad(format!(
            "the model maps none of the controls the video's {} moves",
            match (parts.face, parts.body) {
                (true, true) => "face and body",
                (false, true) => "body",
                _ => "face",
            }
        )));
    }
    for (frame, label) in farthest(&written) {
        score.mark_at(time(frame), label);
    }
    score.hold(seconds);
    let (lanes, length, marks) = score.finish(0.0);

    let mut said = format!(
        "Follows a reference video from {:.1} to {:.1} s: a face in {found} of {} frames \
         ({:.0}%).",
        span.from,
        span.to,
        seen.len(),
        share * 100.0
    );
    match spoken {
        Some(spoken) if spoken.is_empty() => said.push_str(" Lip sync heard no speech."),
        Some(spoken) => said.push_str(&format!(" Lip sync plays {}.", spoken.join(", "))),
        None => {}
    }
    let shot = if parts.body {
        Shot::WaistUp
    } else {
        Shot::Neck
    };
    let title = title
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("From a video");
    Ok((
        Made {
            name: "video".to_owned(),
            title: title.to_owned(),
            timestep: 1.0 / RATE,
            length,
            lanes,
            camera: cast.camera(shot),
            cell: cast.cell(shot),
            note: Some(note(&said)),
            marks,
        },
        share,
    ))
}

#[cfg(test)]
mod tests;
