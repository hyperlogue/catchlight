//! What the agent's checks found for a round, as its card shows it: one
//! calm line, opened for each check and its problems, each of which shows
//! where it is when clicked.

use std::collections::HashMap;
use std::sync::Arc;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{CheckRun, Command, ErrorCode, Reply, ResponseBody, SessionId};
use catchlight_editor_room::checks::{self, CheckContext};

use super::clips::ClipRef;
use super::pose::PoseInput;
use crate::workbench::{Refusal, Workbench};

const REQUEST: u64 = 0;

pub use catchlight_editor_room::checks::{
    COMPARE_WITH_DRAWING, CheckGroup, CheckKind, CheckLine, RoundChecks, plain_name,
};

/// A problem on show: the clip it is on, if any, and its box.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ShownCheck {
    pub clip: Option<ClipRef>,
    pub min: Vec2,
    pub max: Vec2,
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
        let names: HashMap<_, _> = checks::problems(&run)
            .flat_map(|p| &p.parts)
            .filter_map(|id| Some((id.clone(), model?.node(id)?.properties.name.to_string())))
            .collect();
        let clips = self.review_clips(session);
        let open = self
            .replica(session)
            .is_some_and(|r| r.panels.round.checks_open == Some(version));
        Some(checks::round_checks(
            &run,
            CheckContext {
                names: &names,
                clips: &clips,
                drawing: self.has_drawing(session),
                open,
            },
        ))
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
        let problem = checks::problem(&run, index).cloned().ok_or_else(|| {
            Refusal::new(ErrorCode::BadRequest, "The checks found no such problem.")
        })?;
        let clip = checks::clip_of(&problem);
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
            shown.set_camera(checks::framing(&problem));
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
