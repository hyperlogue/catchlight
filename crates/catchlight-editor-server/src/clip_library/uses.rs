//! The use clip: a template of the character at the use the brief names,
//! talking, idling, glancing and showing an expression or two, for the
//! agent to edit to the brief.

use catchlight_editor_protocol::{ClipUse, ExpressionCue};
use catchlight_player::Voice;

use super::score::{Score, Target, frames};
use super::standard::{HELLO, THANKS, glance, life, say};
use super::talk::{TAIL, cue, lip_sync};
use super::{Cast, Made, RATE, Shot};
use crate::EditorError;

/// Seconds of silence between two lines of the template's talk.
const BETWEEN_LINES: f32 = 0.9;

struct Plan {
    seconds: f32,
    shot: Shot,
    /// Shares of the clip the talk runs over, without a sound.
    talk: &'static [(f32, f32)],
    /// Standard expressions, each with the shares of the clip it holds
    /// over and its weight.
    expressions: &'static [(&'static str, f32, f32, f32)],
    /// Glances: the share of the clip each starts at, its seconds, and
    /// where the eyes go.
    glances: &'static [(f32, f32, f32, f32)],
    nods: bool,
}

const fn plan(purpose: ClipUse) -> Plan {
    match purpose {
        ClipUse::Streaming => Plan {
            seconds: 20.0,
            shot: Shot::Bust,
            talk: &[(0.04, 0.32), (0.4, 0.7), (0.78, 0.95)],
            expressions: &[
                ("happy", 0.0, 0.45, 0.6),
                ("surprised", 0.5, 0.58, 0.9),
                ("happy", 0.62, 1.0, 0.75),
            ],
            glances: &[(0.33, 1.0, -0.5, -0.35), (0.72, 0.8, 0.4, 0.3)],
            nods: true,
        },
        ClipUse::Game => Plan {
            seconds: 12.0,
            shot: Shot::Body,
            talk: &[(0.05, 0.25), (0.6, 0.8)],
            expressions: &[
                ("surprised", 0.12, 0.28, 1.0),
                ("happy", 0.34, 0.56, 1.0),
                ("angry", 0.64, 0.8, 1.0),
            ],
            glances: &[(0.08, 0.7, -0.7, 0.0), (0.58, 0.7, 0.7, 0.0)],
            nods: false,
        },
        ClipUse::Video => Plan {
            seconds: 20.0,
            shot: Shot::WaistUp,
            talk: &[(0.03, 0.3), (0.36, 0.62), (0.68, 0.94)],
            expressions: &[("relaxed", 0.0, 0.4, 0.5), ("happy", 0.44, 1.0, 0.8)],
            glances: &[(0.5, 0.9, 0.45, 0.15)],
            nods: true,
        },
    }
}

const fn title(purpose: ClipUse) -> &'static str {
    match purpose {
        ClipUse::Streaming => "Streaming",
        ClipUse::Game => "In a game",
        ClipUse::Video => "In a video",
    }
}

const fn name(purpose: ClipUse) -> &'static str {
    match purpose {
        ClipUse::Streaming => "streaming",
        ClipUse::Game => "game",
        ClipUse::Video => "video",
    }
}

fn c(name: &str) -> Target {
    Target::control(name)
}

/// The template's own lines over `from` to `to` seconds; the start of each
/// line said.
fn babble(score: &mut Score, from: f32, to: f32) -> Vec<f32> {
    let mut starts = Vec::new();
    let mut at = from;
    for line in [HELLO, THANKS].iter().cycle() {
        let length: f32 = line.iter().map(|(_, s)| s).sum();
        if at + length > to {
            break;
        }
        starts.push(at);
        at = say(score, at, line) + BETWEEN_LINES;
    }
    starts
}

/// A nod as a line starts.
fn nod(score: &mut Score, at: f32) {
    score.key(
        &c("head_pitch"),
        &[
            (frames(at), 0.0),
            (frames(at + 0.18), -0.22),
            (frames(at + 0.5), 0.0),
        ],
    );
}

/// A wave of the right arm: raised out, the forearm swinging, and down.
fn wave(score: &mut Score, from: f32) {
    let shoulder = c("shoulder_right_swing");
    let elbow = c("elbow_right_bend");
    if score.swell(&shoulder, from, from + 2.2, -0.9, 0.4) {
        let f = frames;
        let swings: Vec<(u32, f32)> = std::iter::once((f(from + 0.3), 0.0))
            .chain((0..6).map(|i| {
                let value = if i % 2 == 0 { -0.7 } else { 0.1 };
                (f(from + 0.5 + 0.22 * i as f32), value)
            }))
            .chain(std::iter::once((f(from + 2.2), 0.0)))
            .collect();
        score.key(&elbow, &swings);
        score.mark_at(from + 1.0, "wave");
    }
}

/// The use clip for `purpose`: `seconds` long, or with `voice` as long as
/// the sound, talking to it.
pub fn made_for(
    cast: &Cast,
    purpose: ClipUse,
    seconds: Option<f32>,
    voice: Option<&Voice>,
) -> Result<Made, EditorError> {
    let plan = plan(purpose);
    let seconds = match (voice, seconds) {
        (Some(voice), _) => voice.duration() + TAIL,
        (None, Some(seconds)) if seconds.is_finite() && (2.0..=600.0).contains(&seconds) => seconds,
        (None, Some(_)) => {
            return Err(EditorError::BadRequest(
                "a use clip runs 2 to 600 seconds".into(),
            ));
        }
        (None, None) => plan.seconds,
    };
    let mut score = Score::new(cast);
    let lines = match voice {
        Some(voice) => {
            lip_sync(&mut score, voice);
            vec![0.0]
        }
        None => plan
            .talk
            .iter()
            .flat_map(|&(a, b)| babble(&mut score, a * seconds, b * seconds))
            .collect(),
    };
    for &line in &lines {
        score.mark_at(line + 0.3, "talking");
        if plan.nods {
            nod(&mut score, line);
        }
    }
    life(&mut score, 0.0, seconds);
    let cues: Vec<ExpressionCue> = plan
        .expressions
        .iter()
        .filter(|(name, ..)| cast.has_expression(name))
        .map(|&(name, from, to, weight)| ExpressionCue {
            name: name.to_owned(),
            from: from * seconds,
            to: Some((to * seconds).min(seconds - 0.1)),
            weight: Some(weight),
        })
        .collect();
    cue(&mut score, cast, &cues, seconds)?;
    for &(at, hold, x, y) in plan.glances {
        let from = at * seconds;
        if glance(&mut score, from, from + hold, x, y) {
            score.mark_at(from + hold * 0.5, "glance");
        }
    }
    match purpose {
        ClipUse::Game => wave(&mut score, 0.38 * seconds),
        ClipUse::Video => {
            score.swell(&c("body_yaw"), 0.3 * seconds, 0.46 * seconds, 0.35, 0.6);
            if score.swell(
                &c("elbow_left_bend"),
                0.55 * seconds,
                0.7 * seconds,
                0.6,
                0.5,
            ) {
                score.mark_at(0.6 * seconds, "presenting");
            }
        }
        ClipUse::Streaming => {}
    }
    score.hold(seconds);
    let (lanes, length, marks) = score.finish(0.0);
    let heard = if voice.is_some() {
        "to its sound"
    } else {
        "its own lines"
    };
    Ok(Made {
        name: name(purpose).to_owned(),
        title: title(purpose).to_owned(),
        timestep: 1.0 / RATE,
        length,
        lanes,
        camera: cast.camera(plan.shot),
        cell: cast.cell(plan.shot),
        note: Some(format!(
            "A template of the character {}: talking {heard}, idling, glancing and an \
             expression or two. Edit it to the brief.",
            match purpose {
                ClipUse::Streaming => "streaming",
                ClipUse::Game => "in a game",
                ClipUse::Video => "in a video",
            }
        )),
        marks,
    })
}
