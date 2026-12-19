//! A session's saved versions: numbered snapshots of its model, kept with it
//! in its Project. Not revisions: a revision counts edits and ends with the session.
//! Looking at a version opens it as a read-only session of its own, whose
//! replica the viewport shows in place of the live one.
//!
//! The React editor's `versions.tsx` is the record of what it shows and
//! does.

mod view;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use catchlight_editor_protocol::{
    CheckRun, Command, ErrorCode, Kept, Reply, ResponseBody, SessionId, VersionInfo,
};

use super::official::no_session;
use crate::host::timed;
use crate::jobs::JobId;
use crate::modes::Guarded;
use crate::notices::NoticeLevel;
use crate::replica::Replica;
use crate::room::view::{Side, Which};
use crate::workbench::{Refusal, Workbench};

pub use view::{
    AcceptButton, AutomaticToggle, Banner, CurrentRow, SaveForm, Trigger, VersionRow, VersionsView,
    relative_time, version_name,
};

/// The longest label the save field takes, from the web's `maxLength`.
pub const LABEL_MAX: usize = 80;

/// Why nothing edits the model while a saved version is on show: the
/// viewport and the panels show the version, read-only.
pub const VIEWING_HOLDS: &str =
    "A saved version is on show. Go back to the current model to edit it.";

/// The save state beside the save button while a version is on show.
pub const VIEWING_STATE: &str = "Viewing a saved version";

/// The request id of commands this panel sends itself.
const REQUEST: u64 = 0;

/// The host's list, as last read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Listed {
    /// Oldest first.
    pub versions: Vec<VersionInfo>,
    pub kept: Kept,
    pub kept_problem: Option<String>,
    /// The version the person accepted.
    pub accepted: Option<u64>,
}

/// A version shown read-only in place of the live model.
#[derive(Debug)]
pub struct Viewing {
    pub version: VersionInfo,
    /// The read-only session the host opened for it.
    pub session: SessionId,
    pub(crate) replica: Box<Replica>,
}

impl Viewing {
    /// What the viewport shows instead of the live replica.
    #[must_use]
    pub fn replica(&self) -> &Replica {
        &self.replica
    }
}

/// The versions panel's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    /// Emptied when the host says the versions changed.
    list: RefCell<Option<Arc<Listed>>>,
    /// Saves running.
    saving: usize,
    restoring: bool,
    pub(crate) viewing: Option<Viewing>,
    /// The host shares a viewer for each version. Two jobs could return the
    /// same session, letting a superseded request close the current viewer.
    opening: HashMap<u64, JobId>,
    pub(crate) pending_hold: Option<u64>,
    /// The versions menu lists the automatic versions too.
    pub(crate) show_automatic: bool,
    /// The checks kept beside a version, as last read, and which version.
    pub(crate) checks: RefCell<Option<(u64, Option<Arc<CheckRun>>)>>,
    /// The problem a round card's checks are showing.
    pub(crate) shown_check: Option<crate::room::checks::ShownCheck>,
}

/// Where a version opened read-only goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opening {
    /// Held in place of the live model.
    Hold,
    /// One side of a compare.
    Side(Which),
}

impl State {
    const fn busy(&self) -> bool {
        self.saving > 0 || self.restoring
    }
}

/// Trimmed and cut to [`LABEL_MAX`] characters; blank is none.
fn label_of(text: &str) -> Option<String> {
    let text: String = text.trim().chars().take(LABEL_MAX).collect();
    (!text.is_empty()).then_some(text)
}

impl Replica {
    /// A saved version is on show in place of this replica.
    #[must_use]
    pub const fn viewing_version(&self) -> bool {
        self.panels.versions.viewing.is_some()
    }
}

impl Workbench {
    /// What the panels show for the tab: the saved version held, else the
    /// side of a compare last pressed or flipped to, else the live
    /// replica. Edits name the live session; the workspace says what the
    /// version holds back.
    #[must_use]
    pub fn shown(&self, session: SessionId) -> Option<&Replica> {
        let replica = self.replica(session)?;
        if let Some(viewing) = &replica.panels.versions.viewing {
            return Some(&viewing.replica);
        }
        if let Some(compare) = &replica.panels.view.compare {
            let focus = compare.focus;
            // The panels never show the drawing, only a model.
            return [focus, focus.other()]
                .into_iter()
                .filter(|&which| compare.side(which).side != Side::Drawing)
                .find_map(|which| self.side_replica(session, which))
                .or(Some(replica));
        }
        Some(replica)
    }

    /// [`Self::shown`] for posing.
    pub fn shown_mut(&mut self, session: SessionId) -> Option<&mut Replica> {
        let replica = self.replica(session)?;
        if replica.panels.versions.viewing.is_some() {
            return self
                .replica_mut(session)?
                .panels
                .versions
                .viewing
                .as_mut()
                .map(|viewing| &mut *viewing.replica);
        }
        if let Some(compare) = &replica.panels.view.compare {
            let focus = compare.focus;
            let which = [focus, focus.other()].into_iter().find(|&which| {
                compare.side(which).side != Side::Drawing
                    && self.side_replica(session, which).is_some()
            });
            if let Some(which) = which {
                return self.side_replica_mut(session, which);
            }
        }
        self.replica_mut(session)
    }

    pub(crate) fn not_viewing(&self, session: SessionId) -> Result<(), Refusal> {
        if self.replica(session).is_some_and(Replica::viewing_version) {
            return Err(Refusal::new(ErrorCode::ReadOnly, VIEWING_HOLDS));
        }
        Ok(())
    }

    pub(crate) fn versions_changed(&mut self, session: SessionId) {
        if let Some(replica) = self.replica_mut(session) {
            replica.panels.versions.list.get_mut().take();
            replica.panels.versions.checks.get_mut().take();
        }
    }

    /// The session's versions, read from the host unless the last read is
    /// still good.
    pub(crate) fn versions_of(&self, session: SessionId) -> Arc<Listed> {
        let Some(replica) = self.replica(session) else {
            return Arc::default();
        };
        let state = &replica.panels.versions;
        if let Some(list) = &*state.list.borrow() {
            return list.clone();
        }
        let host = self.host().clone();
        let reply = timed("version_list", || {
            host.handle(crate::host::by_person(
                REQUEST,
                Command::VersionList { session },
            ))
        });
        let list = Arc::new(match reply {
            Reply::Ok {
                body:
                    ResponseBody::Versions {
                        versions,
                        kept,
                        kept_problem,
                        accepted,
                    },
                ..
            } => Listed {
                versions,
                kept,
                kept_problem,
                accepted,
            },
            other => {
                tracing::debug!(?other, "the host would not list the versions");
                Listed::default()
            }
        });
        *state.list.borrow_mut() = Some(list.clone());
        list
    }

    fn versions_state(&mut self, session: SessionId) -> Result<&mut State, Refusal> {
        Ok(&mut self
            .replica_mut(session)
            .ok_or_else(|| no_session(session))?
            .panels_mut()
            .versions)
    }

    /// Keeps the model as it is now as the next version, on a job, signed by
    /// the reviewer. `label` is cut to [`LABEL_MAX`] characters; a blank
    /// label is none.
    pub fn save_version(&mut self, session: SessionId, label: &str) -> Result<JobId, Refusal> {
        self.not_viewing(session)?;
        let author = self.author();
        let title = self.tab(session)?.title.clone();
        self.versions_state(session)?.saving += 1;
        let command = Command::VersionSave {
            session,
            label: label_of(label),
            summary: None,
            author,
            key: None,
        };
        Ok(self.spawn_job(
            crate::JobKind::SaveVersion,
            format!("Saving a version of {title}"),
            Some(session),
            move |host| host.handle(crate::host::by_person(REQUEST, command)),
            move |workbench, reply| {
                if let Ok(state) = workbench.versions_state(session) {
                    state.saving -= 1;
                }
                if let Reply::Err { message, .. } = reply {
                    workbench.notify(NoticeLevel::Error, Some(session), message);
                }
            },
        ))
    }

    /// Holds a saved version read-only in place of the live model. Reuses
    /// an open viewer or the job already opening the requested version.
    pub fn open_version(
        &mut self,
        session: SessionId,
        version: u64,
    ) -> Result<Option<JobId>, Refusal> {
        if !self
            .versions_of(session)
            .versions
            .iter()
            .any(|v| v.version == version)
        {
            let text = format!("Version {version} is not among this model's versions.");
            return Err(self.refuse(session, &text));
        }
        let state = self.versions_state(session)?;
        state.pending_hold = None;
        if state
            .viewing
            .as_ref()
            .is_some_and(|v| v.version.version == version)
        {
            return Ok(None);
        }
        if let Some(viewing) = self.end_compare(session, Some(version)) {
            let state = self.versions_state(session)?;
            if let Some(was) = state.viewing.replace(viewing) {
                self.close_viewer(was.session);
            }
            self.lay_out_view(session);
            return Ok(None);
        }
        self.lay_out_view(session);
        self.versions_state(session)?.pending_hold = Some(version);
        self.open_version_job(session, version).map(Some)
    }

    pub(crate) fn open_version_job(
        &mut self,
        session: SessionId,
        version: u64,
    ) -> Result<JobId, Refusal> {
        if let Some(&job) = self.versions_state(session)?.opening.get(&version) {
            return Ok(job);
        }
        let job = self.spawn_job_or(
            crate::JobKind::OpenVersion,
            format!("Opening version {version}"),
            Some(session),
            move |host| {
                host.handle(crate::host::by_person(
                    REQUEST,
                    Command::VersionOpen { session, version },
                ))
            },
            move |workbench, reply| {
                workbench.version_opened(session, version, reply);
            },
            move |workbench, failure| {
                if workbench.finish_opening(session, version).is_some() {
                    workbench.notify(NoticeLevel::Error, Some(session), failure);
                }
            },
        );
        self.versions_state(session)?.opening.insert(version, job);
        Ok(job)
    }

    // A compare may have swapped sides, become a hold or ended since the job started.
    fn finish_opening(&mut self, session: SessionId, version: u64) -> Option<Opening> {
        let state = self.versions_state(session).ok()?;
        state.opening.remove(&version)?;
        if state.pending_hold == Some(version) {
            state.pending_hold = None;
            return Some(Opening::Hold);
        }
        let compare = self.comparing_state(session)?;
        [Which::A, Which::B].into_iter().find_map(|which| {
            let side = compare.side(which);
            (side.side == Side::Version(version) && side.opened.is_none())
                .then_some(Opening::Side(which))
        })
    }

    fn version_opened(&mut self, session: SessionId, version: u64, reply: Reply) {
        let opening = self.finish_opening(session, version);
        let opened = match reply {
            Reply::Ok {
                body:
                    ResponseBody::Session {
                        session: opened, ..
                    },
                ..
            } => opened,
            Reply::Err { message, .. } => {
                if opening.is_some() {
                    self.notify(NoticeLevel::Error, Some(session), message);
                }
                return;
            }
            other => {
                tracing::error!(?other, "a version open answered with something else");
                return;
            }
        };
        let info = self
            .versions_of(session)
            .versions
            .iter()
            .find(|v| v.version == version)
            .cloned();
        let (Some(opening), Some(info)) = (opening, info) else {
            self.close_viewer(opened);
            return;
        };
        let mut replica = match Replica::attach(
            self.host(),
            opened,
            self.clock.clone(),
            self.changes.clone(),
        ) {
            Ok(replica) => replica,
            Err(refusal) => {
                self.close_viewer(opened);
                self.notify(NoticeLevel::Error, Some(session), refusal.message);
                return;
            }
        };
        self.show_view_on(&mut replica);
        let viewing = Viewing {
            version: info,
            session: opened,
            replica: Box::new(replica),
        };
        if let Opening::Side(which) = opening {
            self.side_opened(session, which, viewing);
            return;
        }
        let Ok(state) = self.versions_state(session) else {
            return;
        };
        let was = state.viewing.replace(viewing);
        if let Some(was) = was
            && was.session != opened
        {
            self.close_viewer(was.session);
        }
        self.lay_out_view(session);
    }

    pub(crate) fn close_viewer(&mut self, viewer: SessionId) {
        // The host closes it with its live session anyway.
        if let Err(refusal) = self.send_quiet(Command::SessionClose {
            session: viewer,
            force: false,
        }) {
            tracing::debug!(%refusal, "a version's session would not close");
        }
    }

    /// Shows the live model again, closing the sessions of a held version
    /// or a compare.
    pub fn back_to_current(&mut self, session: SessionId) -> Result<(), Refusal> {
        let state = self.versions_state(session)?;
        state.pending_hold = None;
        if let Some(was) = state.viewing.take() {
            self.close_viewer(was.session);
        }
        self.end_compare(session, None);
        self.lay_out_view(session);
        Ok(())
    }

    /// The version on show instead of the live model.
    #[must_use]
    pub fn viewing(&self, session: SessionId) -> Option<&Viewing> {
        self.replica(session)?.panels.versions.viewing.as_ref()
    }

    /// Restores the version on show into the live session as one undoable
    /// edit, on a job, then shows the live model. A mesh draft with
    /// unapplied changes asks first. The job, when one starts now.
    pub fn restore_version(&mut self, session: SessionId) -> Result<Option<JobId>, Refusal> {
        let version = self
            .viewing(session)
            .map(|v| v.version.version)
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, "no version is on show"))?;
        if self.guard(Guarded::Restore { session, version })? {
            return self.restore_now(session, version).map(Some);
        }
        Ok(None)
    }

    /// Unguarded; the UI calls [`Self::restore_version`].
    pub(crate) fn restore_now(
        &mut self,
        session: SessionId,
        version: u64,
    ) -> Result<JobId, Refusal> {
        let state = self.versions_state(session)?;
        if state.restoring {
            return Err(Refusal::new(ErrorCode::BadRequest, "a restore is running"));
        }
        state.restoring = true;
        Ok(self.spawn_job(
            crate::JobKind::RestoreVersion,
            format!("Restoring version {version}"),
            Some(session),
            move |host| {
                host.handle(crate::host::by_person(
                    REQUEST,
                    Command::VersionRestore {
                        session,
                        version,
                        if_rev: None,
                    },
                ))
            },
            move |workbench, reply| {
                if let Ok(state) = workbench.versions_state(session) {
                    state.restoring = false;
                }
                match reply {
                    Reply::Ok { .. } => {
                        workbench.back_to_current(session).ok();
                    }
                    Reply::Err { message, .. } => {
                        workbench.notify(NoticeLevel::Error, Some(session), message);
                    }
                    Reply::Event(_) => {}
                }
            },
        ))
    }
}
