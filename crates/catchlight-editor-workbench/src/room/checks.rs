//! What the agent's checks found for a round, as its card shows it: one
//! line, and each problem under it, which shows where it is when clicked.

use std::sync::Arc;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{
    Camera, CheckLevel, CheckProblem, CheckProblemKind, CheckRun, CheckSource, Command, ErrorCode,
    Reply, ResponseBody, SessionId,
};

use super::clips::ClipRef;
use super::pose::PoseInput;
use crate::workbench::{Refusal, Workbench};

const REQUEST: u64 = 0;
/// How much of the world a problem is shown in, around its box.
const ROOM: f32 = 4.0;
/// The least height shown, in world units.
const LEAST_VIEW: f32 = 160.0;

/// One problem a check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckLine {
    /// Its place among the run's problems, for [`Workbench::show_check`].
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckKind {
    /// The rest pose against the drawing.
    Rest,
    /// Gaps and tears at the joins.
    Seams,
    /// Unsteady motion over the clips.
    Motion,
}

/// One of the agent's checks and what it found.
#[derive(Debug, Clone, PartialEq, Eq)]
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
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// A problem on show: the clip it is on, if any, and its box.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ShownCheck {
    pub clip: Option<ClipRef>,
    pub min: Vec2,
    pub max: Vec2,
}

/// `front-hair` as `Front hair`.
pub(crate) fn plain_name(name: &str) -> String {
    let spaced = name.trim().replace(['-', '_'], " ");
    let mut chars = spaced.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// A problem as the person reads it: what is wrong, then where it shows.
fn problem_words(
    kind: CheckKind,
    problem: &CheckProblem,
    named: &impl Fn(&CheckProblem, usize) -> String,
    clips: &[catchlight_editor_protocol::ReviewClipInfo],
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
        .map_or_default(|t| format!(" at {}", super::clips::seconds(t)));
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
fn problems(run: &CheckRun) -> impl Iterator<Item = &CheckProblem> {
    let rest = run.rest.iter().flat_map(|r| &r.problems);
    let motion = run.motion.iter().flat_map(|m| &m.problems);
    rest.chain(&run.seams.problems).chain(motion)
}

impl Workbench {
    /// What `check_all` kept beside `version`, read from the host unless
    /// the last read is still good.
    pub(crate) fn checks_of(&self, session: SessionId, version: u64) -> Option<Arc<CheckRun>> {
        let state = &self.replica(session)?.panels.versions;
        if let Some((read, run)) = &*state.checks.borrow()
            && *read == version
        {
            return run.clone();
        }
        let reply = self.host().handle(crate::host::by_person(
            REQUEST,
            Command::CheckGet { session, version },
        ));
        let run = match reply {
            Reply::Ok {
                body: ResponseBody::CheckRun { run, .. },
                ..
            } => run.map(|run| Arc::new(*run)),
            _ => None,
        };
        *state.checks.borrow_mut() = Some((version, run.clone()));
        run
    }

    pub(crate) fn round_checks(&self, session: SessionId, version: u64) -> Option<RoundChecks> {
        let run = self.checks_of(session, version)?;
        let model = self.replica(session).map(crate::Replica::model);
        let named = |problem: &CheckProblem, at: usize| {
            problem
                .parts
                .get(at)
                .and_then(|id| model?.node(id))
                .map(|n| n.properties.name.as_str())
                .filter(|n| !n.trim().is_empty())
                .map_or_else(|| "A part".to_owned(), plain_name)
        };
        let clips = self.review_clips(session);
        // A problem found again in other frames or poses reads the same in
        // plain words, so it is listed once, with how often.
        let lines = |kind: CheckKind, offset: usize, found: &[CheckProblem]| -> Vec<CheckLine> {
            let mut lines: Vec<(CheckLine, usize)> = Vec::new();
            for (at, p) in found.iter().enumerate() {
                if p.level == CheckLevel::Pass {
                    continue;
                }
                let text = problem_words(kind, p, &named, &clips);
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
            let drawing = rest.level != CheckLevel::Pass && self.has_drawing(session);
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
        let open = self
            .replica(session)
            .is_some_and(|r| r.panels.round.checks_open == Some(version));
        Some(RoundChecks {
            line: if said.is_empty() {
                "Agent’s checks: all passed".to_owned()
            } else {
                format!("Agent’s checks: {}", said.join(", "))
            },
            title: format!("The agent’s own checks of this version: {}", run.line),
            level: run.level,
            failed: failed > 0,
            open,
            toggle: if open { "Hide" } else { "Show" },
            groups,
        })
    }

    /// Opens or closes the checks on the round card.
    pub fn show_check_details(&mut self, session: SessionId, open: bool) {
        let round = self.round_card_version(session);
        if let Some(replica) = self.replica_mut(session) {
            replica.panels_mut().round.checks_open = round.filter(|_| open);
            self.changes.bump();
        }
    }

    /// Shows problem `index` of the checks kept beside `version`: its clip
    /// paused at its time, or its pose, framed on its box, which is drawn.
    pub fn show_check(
        &mut self,
        session: SessionId,
        version: u64,
        index: usize,
    ) -> Result<(), Refusal> {
        let run = self.checks_of(session, version).ok_or_else(|| {
            Refusal::new(ErrorCode::BadRequest, "No checks were kept for that round.")
        })?;
        let problem = problems(&run).nth(index).cloned().ok_or_else(|| {
            Refusal::new(ErrorCode::BadRequest, "The checks found no such problem.")
        })?;
        let clip = match &problem.source {
            Some(CheckSource::Clip { clip, .. }) => Some(ClipRef::Review(*clip)),
            Some(CheckSource::Animation { name }) => Some(ClipRef::Animation(name.clone())),
            Some(CheckSource::Poses) | None => None,
        };
        match &clip {
            Some(held) => {
                let holding = self
                    .replica(session)
                    .and_then(|r| r.panels.timeline.held.as_ref())
                    .is_some_and(|h| h.clip == *held);
                if !holding {
                    self.hold_clip(session, held.clone())?;
                }
                self.clear_span(session)?;
                self.pause_clip(session)?;
                self.seek_clip(session, problem.time.unwrap_or(0.0))?;
                self.room.instrument = crate::room::Instrument::Clip;
            }
            None => {
                if self
                    .replica(session)
                    .is_some_and(|r| r.panels.timeline.held.is_some())
                {
                    self.release_clip(session)?;
                }
                self.reset_shown_pose(session);
                for control in &problem.controls {
                    let input = PoseInput::Control(control.name.clone());
                    self.pose(session, &input, Some(control.value))?;
                }
                for param in &problem.params {
                    let input = PoseInput::Param(param.param.clone());
                    self.pose(session, &input, Some(param.value))?;
                }
            }
        }
        let (min, max) = (Vec2::from(problem.min), Vec2::from(problem.max));
        if let Some(shown) = self.shown_mut(session) {
            shown.set_camera(Camera {
                center: ((min + max) * 0.5).into(),
                height: ((max - min).max_element() * ROOM).max(LEAST_VIEW),
            });
        }
        if let Some(replica) = self.replica_mut(session) {
            replica.panels.versions.shown_check = Some(ShownCheck { clip, min, max });
        }
        self.changes.bump();
        Ok(())
    }

    /// The box of the problem on show while what it is on is: its clip
    /// held, or no clip for a pose.
    pub(crate) fn check_boxes(&self, session: SessionId) -> Vec<[Vec2; 2]> {
        let Some(replica) = self.replica(session) else {
            return Vec::new();
        };
        let held = replica.panels.timeline.held.as_ref().map(|h| &h.clip);
        replica
            .panels
            .versions
            .shown_check
            .iter()
            .filter(|shown| shown.clip.as_ref() == held)
            .map(|shown| [shown.min, shown.max])
            .collect()
    }
}
