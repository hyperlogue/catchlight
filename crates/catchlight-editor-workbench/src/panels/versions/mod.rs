//! A session's saved versions: numbered snapshots of its model kept beside
//! it. Not revisions: a revision counts edits and ends with the session.
//! Looking at a version opens it as a read-only session of its own, whose
//! replica the viewport shows in place of the live one.
//!
//! The React editor's `versions.tsx` is the record of what it shows and
//! does.

mod view;

use std::cell::RefCell;
use std::sync::Arc;

use catchlight_editor_protocol::{
    Command, ErrorCode, Kept, Reply, Request, ResponseBody, SessionId, VersionInfo,
};

use super::official::no_session;
use crate::host::timed;
use crate::jobs::JobId;
use crate::modes::Guarded;
use crate::notices::NoticeLevel;
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

pub use view::{
    Banner, CurrentRow, SaveForm, Trigger, VersionRow, VersionsView, relative_time, version_name,
};

/// The longest label the save field takes, from the web's `maxLength`.
pub const LABEL_MAX: usize = 80;

/// The request id of commands this panel sends itself.
const REQUEST: u64 = 0;

/// The host's list, as last read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Listed {
    /// Oldest first.
    pub versions: Vec<VersionInfo>,
    pub kept: Kept,
    pub kept_problem: Option<String>,
}

/// A version shown read-only in place of the live model.
#[derive(Debug)]
pub struct Viewing {
    pub version: VersionInfo,
    /// The read-only session the host opened for it.
    pub session: SessionId,
    replica: Box<Replica>,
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
    /// Counts the versions asked to be shown, so an older answer is dropped.
    asked: u64,
}

impl State {
    const fn busy(&self) -> bool {
        self.saving > 0 || self.restoring
    }
}

fn one_line(text: &str, max: Option<usize>) -> Option<String> {
    let text = text.trim();
    let text: String = match max {
        Some(max) => text.chars().take(max).collect(),
        None => text.to_owned(),
    };
    (!text.is_empty()).then_some(text)
}

impl Workbench {
    pub(crate) fn versions_changed(&mut self, session: SessionId) {
        if let Some(replica) = self.replica_mut(session) {
            replica.panels.versions.list.get_mut().take();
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
            host.handle(Request {
                id: REQUEST,
                command: Command::VersionList { session },
            })
        });
        let list = Arc::new(match reply {
            Reply::Ok {
                body:
                    ResponseBody::Versions {
                        versions,
                        kept,
                        kept_problem,
                    },
                ..
            } => Listed {
                versions,
                kept,
                kept_problem,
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
    /// label or note is none.
    pub fn save_version(
        &mut self,
        session: SessionId,
        label: &str,
        note: &str,
    ) -> Result<JobId, Refusal> {
        let author = self.author();
        let title = self.tab(session)?.title.clone();
        self.versions_state(session)?.saving += 1;
        let command = Command::VersionSave {
            session,
            label: one_line(label, Some(LABEL_MAX)),
            summary: one_line(note, None),
            author,
            key: None,
        };
        Ok(self.spawn_job(
            format!("Saving a version of {title}"),
            Some(session),
            move |host| {
                host.handle(Request {
                    id: REQUEST,
                    command,
                })
            },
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

    /// Shows a saved version read-only in place of the live model, opening
    /// it on a job. Showing another, or the same again, replaces it.
    pub fn open_version(&mut self, session: SessionId, version: u64) -> Result<JobId, Refusal> {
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
        state.asked += 1;
        let asked = state.asked;
        Ok(self.spawn_job(
            format!("Opening version {version}"),
            Some(session),
            move |host| {
                host.handle(Request {
                    id: REQUEST,
                    command: Command::VersionOpen { session, version },
                })
            },
            move |workbench, reply| workbench.version_opened(session, version, asked, reply),
        ))
    }

    fn version_opened(&mut self, session: SessionId, version: u64, asked: u64, reply: Reply) {
        let opened = match reply {
            Reply::Ok {
                body:
                    ResponseBody::Session {
                        session: opened, ..
                    },
                ..
            } => opened,
            Reply::Err { message, .. } => {
                self.notify(NoticeLevel::Error, Some(session), message);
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
        let current = self
            .replica(session)
            .map(|r| r.panels.versions.asked == asked);
        let (Some(true), Some(info)) = (current, info) else {
            // Asked again meanwhile, or the tab closed.
            self.close_viewer(opened);
            return;
        };
        let replica = match Replica::attach(
            self.host(),
            opened,
            self.clock.clone(),
            self.changes.clone(),
        ) {
            Ok(replica) => replica,
            Err(refusal) => {
                self.notify(NoticeLevel::Error, Some(session), refusal.message);
                return;
            }
        };
        let Ok(state) = self.versions_state(session) else {
            return;
        };
        let was = state.viewing.replace(Viewing {
            version: info,
            session: opened,
            replica: Box::new(replica),
        });
        if let Some(was) = was
            && was.session != opened
        {
            self.close_viewer(was.session);
        }
    }

    fn close_viewer(&mut self, viewer: SessionId) {
        // The host closes it with its live session anyway.
        if let Err(refusal) = self.send_quiet(Command::SessionClose { session: viewer }) {
            tracing::debug!(%refusal, "a version's session would not close");
        }
    }

    /// Shows the live model again and closes the version's session.
    pub fn back_to_current(&mut self, session: SessionId) -> Result<(), Refusal> {
        let state = self.versions_state(session)?;
        state.asked += 1;
        if let Some(was) = state.viewing.take() {
            self.close_viewer(was.session);
        }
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
            format!("Restoring version {version}"),
            Some(session),
            move |host| {
                host.handle(Request {
                    id: REQUEST,
                    command: Command::VersionRestore {
                        session,
                        version,
                        if_rev: None,
                    },
                })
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
