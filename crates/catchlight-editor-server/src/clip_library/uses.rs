//! The use clip: one general template of the character in use, talking,
//! idling, glancing and showing an expression or two, for the agent to edit
//! to the brief.

use catchlight_editor_protocol::ExpressionCue;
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

/// Waist up, so the face reads and the body still moves.
const PLAN: Plan = Plan {
    seconds: 20.0,
    shot: Shot::WaistUp,
    talk: &[(0.03, 0.3), (0.36, 0.62), (0.68, 0.94)],
    expressions: &[
        ("happy", 0.0, 0.4, 0.6),
        ("surprised", 0.46, 0.54, 0.9),
        ("happy", 0.6, 1.0, 0.75),
    ],
    glances: &[(0.33, 1.0, -0.5, -0.35), (0.72, 0.8, 0.4, 0.3)],
    nods: true,
};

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

/// The use clip: `seconds` long, or with `voice` as long as the sound,
/// talking to it.
pub fn made(cast: &Cast, seconds: Option<f32>, voice: Option<&Voice>) -> Result<Made, EditorError> {
    let plan = PLAN;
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
        if from + hold <= seconds && glance(&mut score, from, from + hold, x, y) {
            score.mark_at(from + hold * 0.5, "glance");
        }
    }
    score.hold(seconds);
    let (lanes, length, marks) = score.finish(0.0);
    let heard = if voice.is_some() {
        "to its sound"
    } else {
        "its own lines"
    };
    Ok(Made {
        name: "use".to_owned(),
        title: "In use".to_owned(),
        timestep: 1.0 / RATE,
        length,
        lanes,
        camera: cast.camera(plan.shot),
        cell: cast.cell(plan.shot),
        note: Some(format!(
            "A template of the character in use: talking {heard}, idling, glancing and an \
             expression or two. Edit it to the brief."
        )),
        marks,
    })
}
