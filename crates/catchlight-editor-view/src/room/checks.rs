//! What the agent's checks found for a round, as its card shows it: one
//! line, and each problem under it, which shows where it is when clicked.

use catchlight_editor_protocol::{Camera, CheckLevel, CheckProblem, CheckRun, CheckSource};
use serde::Serialize;

use super::clips::ClipRef;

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
    pub text: String,
}

/// The checks kept beside the round's version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoundChecks {
    /// As in "Checks: rest 1.0 %, seams 0, motion 1 warn".
    pub line: String,
    pub level: CheckLevel,
    pub problems: Vec<CheckLine>,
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

#[must_use]
pub fn round_checks(run: &CheckRun) -> RoundChecks {
    RoundChecks {
        line: format!("Checks: {}", run.line),
        level: run.level,
        problems: problems(run)
            .enumerate()
            .filter(|(_, p)| p.level != CheckLevel::Pass)
            .map(|(index, p)| CheckLine {
                index,
                level: p.level,
                text: p.line.clone(),
            })
            .collect(),
    }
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
