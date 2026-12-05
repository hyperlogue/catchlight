//! The guard: what would drop a mesh draft with unapplied changes asks
//! first, as a prompt whose continuation is the action itself.
//!
//! The UI calls the guarded entry points here and [`Workbench::set_mode`];
//! each asks when it must and otherwise acts, and every outcome shows as
//! state: a prompt, a job, a notice or the active tab.

use std::path::{Path, PathBuf};

use catchlight_editor_protocol::SessionId;

use super::Mode;
use crate::prompts::{Answer, PromptKind, Then};
use crate::{JobId, Refusal, Workbench};

/// An action that would leave a mesh draft, run once the guard lets it
/// through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Guarded {
    Mode {
        session: SessionId,
        mode: Mode,
    },
    /// Show this tab instead of the active one.
    SwitchTab(SessionId),
    Close(SessionId),
    NewSession,
    Open(PathBuf),
    Save(SessionId),
    SaveAs(SessionId, PathBuf),
    /// Importing into the active session; the UI runs it, taking it back
    /// from [`Workbench::take_resumed`] when a prompt let it through.
    Import,
    /// Exporting the active session; as [`Self::Import`].
    Export,
    /// Restoring a saved version into its session.
    Restore {
        session: SessionId,
        version: u64,
    },
    /// Quitting, which then asks about the session's unsaved changes. A
    /// discard leaves the draft open, so a quit called off loses nothing.
    Quit(SessionId),
}

impl Guarded {
    /// The session whose draft this would leave.
    const fn session(&self, active: Option<SessionId>) -> Option<SessionId> {
        match self {
            Self::Mode { session, .. }
            | Self::Close(session)
            | Self::Save(session)
            | Self::SaveAs(session, _)
            | Self::Restore { session, .. }
            | Self::Quit(session) => Some(*session),
            Self::SwitchTab(_) | Self::NewSession | Self::Open(_) | Self::Import | Self::Export => {
                active
            }
        }
    }
}

impl Workbench {
    /// Shows the tab. Leaving a mesh draft with unapplied changes in the
    /// active tab asks first.
    pub fn switch_to(&mut self, session: SessionId) -> Result<(), Refusal> {
        self.tab(session)?;
        if self.active() == Some(session) || self.guard(Guarded::SwitchTab(session))? {
            self.show(session)?;
        }
        Ok(())
    }

    /// Closes the tab, asking first about a mesh draft with unapplied
    /// changes in it, and then about unsaved changes.
    pub fn close(&mut self, session: SessionId) -> Result<(), Refusal> {
        self.tab(session)?;
        if self.guard(Guarded::Close(session))? {
            self.close_now(session)?;
        }
        Ok(())
    }

    /// Starts a new, empty session in a new tab and shows it, asking first
    /// about a mesh draft with unapplied changes in the active tab.
    pub fn new_tab(&mut self) -> Result<(), Refusal> {
        if self.guard(Guarded::NewSession)? {
            self.new_session()?;
        }
        Ok(())
    }

    /// Opens a model file the person handed over, granting its folder, on a
    /// job; a file already open in a tab is shown instead. A mesh draft with
    /// unapplied changes in the active tab asks first. The job, when one
    /// starts now.
    pub fn open_file(&mut self, path: &Path) -> Result<Option<JobId>, Refusal> {
        if self.guard(Guarded::Open(path.to_path_buf()))? {
            return self.open_now(path);
        }
        Ok(None)
    }

    /// Saves to the session's own file on a job, or asks where to save it
    /// first if it has none. A mesh draft with unapplied changes in it asks
    /// before either. The job, when one starts now.
    pub fn save(&mut self, session: SessionId) -> Result<Option<JobId>, Refusal> {
        self.tab(session)?;
        self.not_viewing(session)?;
        if self.guard(Guarded::Save(session))? {
            return self.save_now(session);
        }
        Ok(None)
    }

    /// Saves to `path`, granting its folder, on a job; the session saves
    /// there from now on. A mesh draft with unapplied changes asks first.
    /// The job, when one starts now.
    pub fn save_as(&mut self, session: SessionId, path: &Path) -> Result<Option<JobId>, Refusal> {
        self.tab(session)?;
        if self.guard(Guarded::SaveAs(session, path.to_path_buf()))? {
            return self.save_as_now(session, path).map(Some);
        }
        Ok(None)
    }

    /// The guard itself, for actions with no entry point here yet: import
    /// and export, which come back through [`Self::take_resumed`].
    ///
    /// `true`: go ahead now; a mesh draft with no changes has been closed.
    /// `false`: the draft has unapplied changes, so a
    /// [`PromptKind::MeshDraft`] now asks whether to keep editing, discard
    /// the draft, or apply it; the action runs once the answer lets it
    /// through.
    pub fn guard(&mut self, action: Guarded) -> Result<bool, Refusal> {
        let Some(session) = action.session(self.active()) else {
            return Ok(true);
        };
        let Some(replica) = self.replica_mut(session) else {
            return Ok(true);
        };
        let Some(mesh) = replica.mesh() else {
            return Ok(true);
        };
        if !mesh.dirty() {
            replica.leave_mesh(Vec::new());
            self.follow_mode();
            return Ok(true);
        }
        let title = replica.title().to_owned();
        self.prompts_mut().ask(
            PromptKind::MeshDraft {
                session,
                title,
                action,
            },
            Then::Nothing,
        );
        Ok(false)
    }

    /// A guarded action the UI runs itself, let through by an answer.
    pub const fn take_resumed(&mut self) -> Option<Guarded> {
        self.resumed.take()
    }

    /// Answers a [`PromptKind::MeshDraft`]. Applying that fails leaves the
    /// draft open with its error, and the action does not run.
    pub(crate) fn answer_guard(&mut self, session: SessionId, action: Guarded, answer: &Answer) {
        match answer {
            Answer::Discard if matches!(action, Guarded::Quit(_)) => {}
            Answer::Discard => {
                if let Some(replica) = self.replica_mut(session) {
                    replica.leave_mesh(Vec::new());
                }
                self.follow_mode();
            }
            Answer::Apply => {
                if self.apply_mesh(session).is_err() {
                    self.call_off_quit();
                    return;
                }
            }
            _ => return,
        }
        self.proceed(action);
    }

    /// Runs a guarded action; a failure is already a notice.
    fn proceed(&mut self, action: Guarded) {
        match action {
            Guarded::Mode { session, mode } => {
                self.enter_mode(session, mode).ok();
            }
            Guarded::SwitchTab(session) => {
                self.show(session).ok();
            }
            Guarded::Close(session) => {
                self.close_now(session).ok();
            }
            Guarded::NewSession => {
                self.new_session().ok();
            }
            Guarded::Open(path) => {
                self.open_now(&path).ok();
            }
            Guarded::Save(session) => {
                self.save_now(session).ok();
            }
            Guarded::SaveAs(session, path) => {
                self.save_as_now(session, &path).ok();
            }
            Guarded::Restore { session, version } => {
                self.restore_now(session, version).ok();
            }
            Guarded::Quit(session) => {
                self.ask_unsaved(session, Then::Quit).ok();
            }
            Guarded::Import | Guarded::Export => self.resumed = Some(action),
        }
    }
}
