//! Unsteady motion over a clip: parts that shake back and forth from one
//! frame to the next, motion responses still moving long after the clip
//! holds still, and parts that move much further in one frame than in those
//! around it.
//!
//! Distances are in thousandths of the character's height.

use std::collections::HashMap;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{CheckLevel, CheckProblemKind, CheckedRun, MotionCheck};
use catchlight_player::{PartPoints, part_points};

use super::play::{Run, play};
use super::{Finding, MAX_PROBLEMS, Played, Subject, ordered, worst};

/// Frames on the 60 Hz clock a clip is held at its end for: long enough
/// for any response a person would call settled.
pub const HOLD: u32 = 180;
/// Vertices followed on each part.
const SAMPLES: usize = 16;

/// One part over a run's frames: its points where it was drawn.
struct Track {
    slot: u32,
    frames: Vec<Option<PartPoints>>,
}

pub fn check(subject: &Subject, runs: &mut [Played]) -> (MotionCheck, Vec<Finding>) {
    let playing = runs
        .iter_mut()
        .map(|played| Run {
            played,
            look: false,
            follow: true,
        })
        .collect();
    let followed = play(subject, None, playing)
        .into_iter()
        .map(|shown| shown.followed)
        .collect();
    judge(subject, runs, followed)
}

/// Where each part's followed points are in one posed frame.
pub fn points(subject: &Subject, puppet: &catchlight_core::Puppet) -> Vec<PartPoints> {
    part_points(&subject.model, puppet, SAMPLES)
}

/// The motion of `runs` from each run's [`points`], frame by frame.
pub fn judge(
    subject: &Subject,
    runs: &[Played],
    followed: Vec<Vec<Vec<PartPoints>>>,
) -> (MotionCheck, Vec<Finding>) {
    let unit = subject.unit();
    let mut findings = Vec::new();
    let mut checked = Vec::new();
    for (run, (played, frames)) in runs.iter().zip(followed).enumerate() {
        checked.push(CheckedRun {
            source: played.source(),
            frames: played.own_len(),
        });
        let count = frames.len();
        let mut tracks: HashMap<u32, Track> = HashMap::new();
        for (frame, parts) in frames.into_iter().enumerate() {
            for part in parts {
                let slot = part.slot;
                tracks
                    .entry(slot)
                    .or_insert_with(|| Track {
                        slot,
                        frames: vec![None; count],
                    })
                    .frames[frame] = Some(part);
            }
        }
        let mut tracks: Vec<Track> = tracks.into_values().collect();
        tracks.sort_unstable_by_key(|t| t.slot);
        let own = played.own_len() as usize;
        for track in &tracks {
            findings.extend(shaking(subject, track, run, unit));
            findings.extend(jumping(subject, track, run, own, unit));
        }
        findings.extend(unsettled(
            subject,
            &tracks,
            run,
            own,
            played.timestep(),
            unit,
        ));
    }
    let findings = ordered(findings);
    let count = |kind| findings.iter().filter(|f| f.kind == kind).count() as u32;
    let mut check = MotionCheck {
        level: worst(findings.iter().map(|f| f.level)),
        jitters: count(CheckProblemKind::Jitter),
        unsettled: count(CheckProblemKind::Unsettled),
        jumps: count(CheckProblemKind::Jump),
        runs: checked,
        problems: Vec::new(),
    };
    let findings: Vec<Finding> = findings.into_iter().take(MAX_PROBLEMS).collect();
    check.problems = findings.iter().map(|f| super::told(f, runs)).collect();
    (check, findings)
}

/// The point `k` of `track` at frames `t - 1`, `t` and `t + 1`.
fn three(track: &Track, t: usize, k: usize) -> Option<[Vec2; 3]> {
    let at = |f: usize| track.frames.get(f)?.as_ref()?.points.get(k).copied();
    Some([at(t.checked_sub(1)?)?, at(t)?, at(t + 1)?])
}

fn name_of(subject: &Subject, slot: u32) -> String {
    subject
        .names(&[slot])
        .first()
        .map_or_else(|| "a part".to_owned(), |n| format!("\"{n}\""))
}

#[expect(
    clippy::too_many_arguments,
    reason = "what was found and where, with no type that groups them"
)]
fn finding_at(
    subject: &Subject,
    track: &Track,
    kind: CheckProblemKind,
    level: CheckLevel,
    line: String,
    size: f32,
    run: usize,
    frames: (u32, u32, u32),
) -> Option<Finding> {
    let (frame, first, last) = frames;
    let at = track.frames.get(frame as usize)?.as_ref()?;
    Some(Finding {
        kind,
        level,
        line,
        parts: subject.names(&[track.slot]),
        min: at.min,
        max: at.max,
        size,
        at: Some((run, frame)),
        first,
        last,
    })
}

/// The longest spell of `track` shaking: a point whose acceleration turns
/// round about as sharply frame after frame.
fn shaking(subject: &Subject, track: &Track, run: usize, unit: f32) -> Option<Finding> {
    let frames = track.frames.len();
    let points = track
        .frames
        .iter()
        .flatten()
        .map(|p| p.points.len())
        .max()?;
    // (length, first frame, last frame, mean swing)
    let mut best: Option<(usize, usize, usize, f32)> = None;
    for k in 0..points {
        let accel = |t: usize| three(track, t, k).map(|[a, b, c]| a - 2.0 * b + c);
        let (mut spell, mut start, mut swing) = (0usize, 0usize, 0.0f32);
        let mut before: Option<Vec2> = None;
        for t in 1..frames.saturating_sub(1) {
            let now = accel(t);
            let turned = match (before, now) {
                (Some(b), Some(n)) => {
                    let (weak, sharp) = (b.length().min(n.length()), b.length().max(n.length()));
                    weak > subject.tuning.shake * unit
                        && weak >= subject.tuning.shake_even * sharp
                        && b.dot(n) < -0.5 * weak * sharp
                }
                _ => false,
            };
            if turned {
                if spell == 0 {
                    start = t;
                    swing = 0.0;
                }
                spell += 1;
                swing += now.map_or(0.0, Vec2::length);
                if best.is_none_or(|(len, ..)| spell > len) {
                    best = Some((spell, start, t, swing / spell as f32));
                }
            } else {
                spell = 0;
            }
            before = now;
        }
    }
    let least = subject.tuning.shake_frames as usize;
    let (spell, first, last, swing) = best.filter(|(spell, ..)| *spell >= least)?;
    // A point swinging ±a each frame turns with acceleration 4a.
    let amplitude = swing / 4.0;
    let level = if amplitude >= subject.tuning.shake_fail * unit {
        CheckLevel::Fail
    } else {
        CheckLevel::Warn
    };
    let line = format!(
        "{} shakes for {} frames, {amplitude:.1} each way",
        name_of(subject, track.slot),
        spell + 1
    );
    let frames = ((first + last) as u32 / 2, first as u32, last as u32);
    finding_at(
        subject,
        track,
        CheckProblemKind::Jitter,
        level,
        line,
        amplitude,
        run,
        frames,
    )
}

/// How far `track` moved into frame `t`: its furthest point's travel.
fn travel(track: &Track, t: usize) -> Option<f32> {
    let (a, b) = (
        track.frames.get(t.checked_sub(1)?)?.as_ref()?,
        track.frames.get(t)?.as_ref()?,
    );
    a.points
        .iter()
        .zip(&b.points)
        .map(|(p, q)| p.distance(*q))
        .reduce(f32::max)
}

/// The biggest one-frame jump of `track` within the clip's own frames.
fn jumping(subject: &Subject, track: &Track, run: usize, own: usize, unit: f32) -> Option<Finding> {
    let travels: Vec<Option<f32>> = (0..own).map(|t| travel(track, t)).collect();
    let mut best: Option<(usize, f32)> = None;
    for t in 1..own {
        let Some(moved) = travels[t] else { continue };
        if moved < subject.tuning.jump * unit {
            continue;
        }
        let around = (t.saturating_sub(3)..(t + 4).min(own))
            .filter(|&u| u != t)
            .filter_map(|u| travels[u])
            .fold(0.0f32, f32::max);
        if moved >= subject.tuning.jump_ratio * around && best.is_none_or(|(_, b)| moved > b) {
            best = Some((t, moved));
        }
    }
    let (t, moved) = best?;
    let level = if moved >= subject.tuning.jump_fail * unit {
        CheckLevel::Fail
    } else {
        CheckLevel::Warn
    };
    let line = format!(
        "{} jumps {moved:.0} in one frame",
        name_of(subject, track.slot)
    );
    let t = t as u32;
    finding_at(
        subject,
        track,
        CheckProblemKind::Jump,
        level,
        line,
        moved,
        run,
        (t, t, t),
    )
}

/// The parts still moving after the clip ends and holds still.
fn unsettled(
    subject: &Subject,
    tracks: &[Track],
    run: usize,
    own: usize,
    timestep: f32,
    unit: f32,
) -> Option<Finding> {
    let total = tracks.first()?.frames.len();
    if total <= own + 1 || timestep <= 0.0 {
        return None;
    }
    // The last frame each part moves on, and how far it moved then: as far
    // over the quarter second up to it as a person sees move.
    let window = ((0.25 / timestep) as usize).max(1);
    let mut last_moving: Vec<(usize, &Track, f32)> = Vec::new();
    for track in tracks {
        let travels: Vec<f32> = (0..total)
            .map(|t| travel(track, t).unwrap_or(0.0))
            .collect();
        let mut found: Option<(usize, f32)> = None;
        for t in (own + 1..total).rev() {
            let moved: f32 = travels[(t + 1).saturating_sub(window).max(own + 1)..=t]
                .iter()
                .sum();
            if moved >= subject.tuning.moving * unit {
                found = Some((t, moved));
                break;
            }
        }
        if let Some((t, moved)) = found {
            last_moving.push((t, track, moved));
        }
    }
    last_moving.sort_by(|a, b| b.0.cmp(&a.0).then(b.2.total_cmp(&a.2)));
    let &(t, track, _) = last_moving.first()?;
    let after = (t - own) as f32 * timestep;
    let still_moving = t + 1 >= total;
    if !still_moving && after <= subject.tuning.settle_warn {
        return None;
    }
    // How far the part's farthest-moving point wanders over the second up
    // to frame `t`.
    let spread = |t: usize| -> f32 {
        let from = t.saturating_sub((1.0 / timestep) as usize).max(own);
        let frames: Vec<&PartPoints> = (from..=t)
            .filter_map(|u| track.frames.get(u)?.as_ref())
            .collect();
        let points = frames.first().map_or(0, |f| f.points.len());
        (0..points)
            .filter_map(|i| {
                frames
                    .iter()
                    .filter_map(|f| f.points.get(i).copied())
                    .fold(None, |acc: Option<(Vec2, Vec2)>, p| {
                        Some(acc.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p))))
                    })
                    .map(|(lo, hi)| lo.distance(hi))
            })
            .fold(0.0, f32::max)
    };
    let wander = spread(t);
    // Its mean speed over the last second.
    let second = ((1.0 / timestep) as usize).clamp(1, t - own);
    let pace = (t + 1 - second..=t)
        .filter_map(|u| travel(track, u))
        .sum::<f32>()
        / (second as f32 * timestep);
    let names: Vec<String> = last_moving
        .iter()
        .take_while(|(u, ..)| *u + 15 >= t)
        .take(3)
        .map(|(_, track, _)| name_of(subject, track.slot))
        .collect();
    let held = (total - own) as f32 * timestep;
    let (level, line) = if still_moving {
        (
            if pace >= subject.tuning.sway_fail * unit {
                CheckLevel::Fail
            } else {
                CheckLevel::Warn
            },
            format!(
                "{} still moving {held:.1} s after the clip ends",
                names.join(", ")
            ),
        )
    } else {
        (
            CheckLevel::Warn,
            format!(
                "{} settle {after:.1} s after the clip ends",
                names.join(", ")
            ),
        )
    };
    let mut finding = finding_at(
        subject,
        track,
        CheckProblemKind::Unsettled,
        level,
        line,
        wander,
        run,
        (t as u32, own as u32, t as u32),
    )?;
    finding.parts = last_moving
        .iter()
        .take_while(|(u, ..)| *u + 15 >= t)
        .take(3)
        .flat_map(|(_, track, _)| subject.names(&[track.slot]))
        .collect();
    Some(finding)
}
