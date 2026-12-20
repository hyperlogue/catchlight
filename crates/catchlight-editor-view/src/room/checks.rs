//! What the agent's checks found for a round, as its card shows it: one
//! calm line, opened for each check and its problems in plain words, each
//! of which shows where it is when clicked.

use std::collections::HashMap;

use catchlight_editor_protocol::{
    Camera, CheckLevel, CheckProblem, CheckProblemKind, CheckRun, CheckSource, NodeId,
    ReviewClipInfo,
};
use catchlight_extension_humanoid::names::part_label;
use serde::{Deserialize, Serialize};

use super::clips::ClipRef;
use super::seconds;

/// How much of the world a problem is shown in, around its box.
const ROOM: f32 = 4.0;
/// The least height shown, in world units.
const LEAST_VIEW: f32 = 160.0;

/// One problem a check found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckLine {
    /// Its place among the run's problems, for [`problem`].
    pub index: usize,
    pub level: CheckLevel,
    /// In plain words, as in "Front hair looks different from the
    /// drawing".
    pub text: String,
    /// The agent's own line, as in `"front-hair" differs from the drawing
    /// over 0.4 %`.
    pub detail: String,
}

/// Which of the agent's checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    /// The rest pose against the drawing.
    Rest,
    /// Gaps and tears at the joins.
    Seams,
    /// Unsteady motion over the clips.
    Motion,
}

/// One of the agent's checks and what it found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckGroup {
    pub check: CheckKind,
    pub level: CheckLevel,
    /// As in "At rest it differs from the drawing in 5 places".
    pub line: String,
    /// "Compare with the drawing", on the rest check's line when it did
    /// not pass and the character job has a drawing.
    pub compare: Option<&'static str>,
    pub problems: Vec<CheckLine>,
}

/// The checks the agent ran on the round's version, as its own
/// self-check: one calm line, opened for each check and its problems.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoundChecks {
    /// As in "Agent's checks: 1 warning" or "Agent's checks: all passed".
    pub line: String,
    /// The agent's own line, as in "rest 1.7 % warn, seams 0".
    pub title: String,
    pub level: CheckLevel,
    /// A check failed: only then does the line ask for attention.
    pub failed: bool,
    /// The checks show under the line.
    pub open: bool,
    /// "Show" or "Hide".
    pub toggle: &'static str,
    pub groups: Vec<CheckGroup>,
}

/// The label a round card's rest check links to Compare by.
pub const COMPARE_WITH_DRAWING: &str = "Compare with the drawing";

/// What a round's checks are read with, beside the run.
#[derive(Debug, Clone, Copy)]
pub struct CheckContext<'a> {
    /// The names of the parts the problems are about, in the round's model.
    pub names: &'a HashMap<NodeId, String>,
    pub clips: &'a [ReviewClipInfo],
    /// The character job has a drawing to compare with.
    pub drawing: bool,
    /// The person opened the checks under their line.
    pub open: bool,
}

/// What [`part_label`] reads a part by: its node's name, or the last `/`
/// segment of its id once the model no longer has the node.
#[must_use]
pub fn part_name(names: &HashMap<NodeId, String>, id: &NodeId) -> String {
    names
        .get(id)
        .filter(|n| !n.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| {
            id.as_str()
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned()
        })
}

/// A problem as the person reads it: what is wrong, then where it shows.
fn problem_words(
    kind: CheckKind,
    problem: &CheckProblem,
    named: &impl Fn(&CheckProblem, usize) -> String,
    clips: &[ReviewClipInfo],
) -> String {
    let part = named(problem, 0);
    let lower = |name: String| name.to_lowercase();
    let what = match problem.kind {
        CheckProblemKind::Differs => format!("{part} looks different from the drawing"),
        CheckProblemKind::Gap => format!("A gap shows through at {}", lower(part)),
        CheckProblemKind::Tear if problem.parts.len() > 1 => {
            format!("{part} pulls away from {}", lower(named(problem, 1)))
        }
        CheckProblemKind::Tear => format!("{part} pulls apart"),
        CheckProblemKind::Detached => format!("A piece of {} breaks off", lower(part)),
        CheckProblemKind::Jitter => format!("{part} shakes"),
        CheckProblemKind::Unsettled => format!("{part} keeps moving after the motion stops"),
        CheckProblemKind::Jump => format!("{part} jumps"),
    };
    let when = problem
        .time
        .map_or_default(|t| format!(" at {}", seconds(t)));
    let place = match &problem.source {
        _ if kind == CheckKind::Rest => String::new(),
        Some(CheckSource::Clip { clip, .. }) => clips
            .iter()
            .find(|c| c.clip == *clip)
            .map_or_default(|c| format!(" in “{}”{when}", c.title)),
        Some(CheckSource::Animation { name }) => format!(" in “{name}”{when}"),
        Some(CheckSource::Poses) => " in a test pose".to_owned(),
        None => String::new(),
    };
    format!("{what}{place}")
}

/// The run's problems, rest's then seams' then motion's.
pub fn problems(run: &CheckRun) -> impl Iterator<Item = &CheckProblem> {
    let rest = run.rest.iter().flat_map(|r| &r.problems);
    let motion = run.motion.iter().flat_map(|m| &m.problems);
    rest.chain(&run.seams.problems).chain(motion)
}

/// Problem `index` of the run, as [`CheckLine::index`] counts.
#[must_use]
pub fn problem(run: &CheckRun, index: usize) -> Option<&CheckProblem> {
    problems(run).nth(index)
}

/// The checks of `run` as the round card shows them.
#[must_use]
pub fn round_checks(run: &CheckRun, context: CheckContext<'_>) -> RoundChecks {
    let named = |problem: &CheckProblem, at: usize| {
        problem.parts.get(at).map_or_else(
            || "A part".to_owned(),
            |id| part_label(&part_name(context.names, id)),
        )
    };
    // A problem found again in other frames or poses reads the same in
    // plain words, so it is listed once, with how often.
    let lines = |kind: CheckKind, offset: usize, found: &[CheckProblem]| -> Vec<CheckLine> {
        let mut lines: Vec<(CheckLine, usize)> = Vec::new();
        for (at, p) in found.iter().enumerate() {
            if p.level == CheckLevel::Pass {
                continue;
            }
            let text = problem_words(kind, p, &named, context.clips);
            match lines.iter_mut().find(|(line, _)| line.text == text) {
                Some((line, times)) => {
                    line.level = line.level.max(p.level);
                    *times += 1;
                }
                None => lines.push((
                    CheckLine {
                        index: offset + at,
                        level: p.level,
                        text,
                        detail: p.line.clone(),
                    },
                    1,
                )),
            }
        }
        lines
            .into_iter()
            .map(|(mut line, times)| {
                if times > 1 {
                    line.text = format!("{} ({times} times)", line.text);
                }
                line
            })
            .collect()
    };
    let mut groups = Vec::new();
    let mut offset = 0;
    if let Some(rest) = &run.rest {
        let problems = lines(CheckKind::Rest, offset, &rest.problems);
        offset += rest.problems.len();
        let drawing = rest.level != CheckLevel::Pass && context.drawing;
        groups.push(CheckGroup {
            check: CheckKind::Rest,
            level: rest.level,
            line: match (rest.level, problems.len()) {
                (CheckLevel::Pass, _) | (_, 0) => "At rest it matches the drawing".to_owned(),
                (_, 1) => "At rest it differs from the drawing in 1 place".to_owned(),
                (_, n) => format!("At rest it differs from the drawing in {n} places"),
            },
            compare: drawing.then_some(COMPARE_WITH_DRAWING),
            problems,
        });
    } else if run.rest_skipped.is_some() {
        groups.push(CheckGroup {
            check: CheckKind::Rest,
            level: CheckLevel::Pass,
            line: "At rest: not held against a drawing".to_owned(),
            compare: None,
            problems: Vec::new(),
        });
    }
    let seams = lines(CheckKind::Seams, offset, &run.seams.problems);
    offset += run.seams.problems.len();
    groups.push(CheckGroup {
        check: CheckKind::Seams,
        level: run.seams.level,
        line: match seams.len() {
            0 => "No gaps or tears where parts meet".to_owned(),
            1 => "1 gap or tear where parts meet".to_owned(),
            n => format!("{n} gaps or tears where parts meet"),
        },
        compare: None,
        problems: seams,
    });
    if let Some(motion) = &run.motion {
        let problems = lines(CheckKind::Motion, offset, &motion.problems);
        groups.push(CheckGroup {
            check: CheckKind::Motion,
            level: motion.level,
            line: match problems.len() {
                0 => "Motion is steady".to_owned(),
                1 => "1 place moves unsteadily".to_owned(),
                n => format!("{n} places move unsteadily"),
            },
            compare: None,
            problems,
        });
    }
    let count = |level| groups.iter().filter(|g| g.level == level).count();
    let (failed, warned) = (count(CheckLevel::Fail), count(CheckLevel::Warn));
    let mut said = Vec::new();
    if failed > 0 {
        said.push(format!("{failed} failed"));
    }
    match warned {
        0 => {}
        1 => said.push("1 warning".to_owned()),
        n => said.push(format!("{n} warnings")),
    }
    RoundChecks {
        line: if said.is_empty() {
            "Agent’s checks: all passed".to_owned()
        } else {
            format!("Agent’s checks: {}", said.join(", "))
        },
        title: format!("The agent’s own checks of this version: {}", run.line),
        level: run.level,
        failed: failed > 0,
        open: context.open,
        toggle: if context.open { "Hide" } else { "Show" },
        groups,
    }
}

/// The first place the rest check found to differ, the middle of its box:
/// where comparing with the drawing looks first.
#[must_use]
pub fn rest_center(run: &CheckRun) -> Option<[f32; 2]> {
    let rest = run.rest.as_ref()?;
    let first = rest.problems.iter().find(|p| p.level != CheckLevel::Pass)?;
    Some([
        (first.min[0] + first.max[0]) / 2.0,
        (first.min[1] + first.max[1]) / 2.0,
    ])
}

/// The clip a problem was found on, which showing it holds; `None` for a
/// pose, which showing it poses.
#[must_use]
pub fn clip_of(problem: &CheckProblem) -> Option<ClipRef> {
    match &problem.source {
        Some(CheckSource::Clip { clip, .. }) => Some(ClipRef::Review(*clip)),
        Some(CheckSource::Animation { name }) => Some(ClipRef::Animation(name.clone())),
        Some(CheckSource::Poses) | None => None,
    }
}

/// The camera that frames a problem's box.
#[must_use]
pub fn framing(problem: &CheckProblem) -> Camera {
    let (min, max) = (problem.min, problem.max);
    let size = (max[0] - min[0]).max(max[1] - min[1]);
    Camera {
        center: [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5],
        height: (size * ROOM).max(LEAST_VIEW),
    }
}

#[cfg(test)]
mod tests {
    use catchlight_editor_protocol::SeamsCheck;

    use super::*;

    fn found(parts: &[&str]) -> CheckProblem {
        CheckProblem {
            kind: if parts.len() > 1 {
                CheckProblemKind::Tear
            } else {
                CheckProblemKind::Jitter
            },
            level: CheckLevel::Warn,
            line: format!("{parts:?}"),
            source: Some(CheckSource::Poses),
            time: None,
            span: None,
            controls: Vec::new(),
            params: Vec::new(),
            parts: parts.iter().map(|p| NodeId::new(*p).unwrap()).collect(),
            min: [0.0; 2],
            max: [1.0; 2],
            size: 1.0,
        }
    }

    #[test]
    fn a_problem_names_its_parts_as_a_person_does_and_copies_fold() {
        let run = CheckRun {
            version: Some(1),
            rev: None,
            time: 0,
            level: CheckLevel::Warn,
            line: String::new(),
            rest: None,
            rest_skipped: None,
            seams: SeamsCheck {
                level: CheckLevel::Warn,
                gaps: 0,
                tears: 3,
                detached: 0,
                runs: Vec::new(),
                scale: 1.0,
                problems: vec![
                    found(&["upper-arm-r-front", "topwear"]),
                    found(&["upper-arm-r-reach", "topwear"]),
                    found(&["mg-face"]),
                ],
            },
            motion: None,
            motion_skipped: None,
            clips_from: None,
        };
        let names = HashMap::from([
            (
                NodeId::new("upper-arm-r-front").unwrap(),
                "upper-arm-r-front: in front of the body, shown at rest".to_owned(),
            ),
            (
                NodeId::new("upper-arm-r-reach").unwrap(),
                "upper-arm-r-reach: in front, fades in as the arm reaches in".to_owned(),
            ),
            (NodeId::new("topwear").unwrap(), "topwear".to_owned()),
        ]);
        let checks = round_checks(
            &run,
            CheckContext {
                names: &names,
                clips: &[],
                drawing: false,
                open: true,
            },
        );
        let seams = checks
            .groups
            .iter()
            .find(|g| g.check == CheckKind::Seams)
            .unwrap();
        let texts: Vec<&str> = seams.problems.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Right upper arm pulls away from top in a test pose (2 times)",
                "Face shakes in a test pose",
            ],
            "the node gone, its id names it"
        );
        assert!(seams.problems[0].detail.contains("upper-arm-r-front"));
    }
}
