//! What the agent's checks found for a round, as its card shows it: one
//! line, and each problem under it, which shows where it is when clicked.

use std::sync::Arc;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{
    Camera, CheckLevel, CheckProblem, CheckRun, CheckSource, Command, ErrorCode, Reply,
    ResponseBody, SessionId,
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
    pub text: String,
}

/// The checks kept beside the round's version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundChecks {
    /// As in "Checks: rest 1.0 %, seams 0, motion 1 warn".
    pub line: String,
    pub level: CheckLevel,
    pub problems: Vec<CheckLine>,
}

/// A problem on show: the clip it is on, if any, and its box.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ShownCheck {
    pub clip: Option<ClipRef>,
    pub min: Vec2,
    pub max: Vec2,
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
        Some(RoundChecks {
            line: format!("Checks: {}", run.line),
            level: run.level,
            problems: problems(&run)
                .enumerate()
                .filter(|(_, p)| p.level != CheckLevel::Pass)
                .map(|(index, p)| CheckLine {
                    index,
                    level: p.level,
                    text: p.line.clone(),
                })
                .collect(),
        })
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
