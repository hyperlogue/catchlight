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
    /// Opening a recent project, then showing its character.
    OpenRecent(PathBuf),
    Save(SessionId),
    SaveAs(SessionId, PathBuf),
    /// Writing the accepted version, else the model, as a `.clm` there.
    ExportModel(SessionId, PathBuf),
    /// Writing the live model as a `.clm` there.
    ExportLive(SessionId, PathBuf),
    /// Exporting the active session; the UI runs it, taking it back from
    /// [`Workbench::take_resumed`] when a prompt let it through.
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
            | Self::ExportModel(session, _)
            | Self::ExportLive(session, _)
            | Self::Restore { session, .. }
            | Self::Quit(session) => Some(*session),
            Self::SwitchTab(_)
            | Self::NewSession
            | Self::Open(_)
            | Self::OpenRecent(_)
            | Self::Export => active,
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
    /// changes in it, and then about the changes of a session kept nowhere.
    /// A session kept in a Project is saved as it closes; if that fails it
    /// stays open and asks whether to close it anyway.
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

    /// Opens a `.clp` Project to edit, or a `.clm` model read-only, that the
    /// person handed over, granting its folder, on a job; a file already
    /// open in a tab is shown instead. A Project another program has open
    /// to write opens read-only, saying so and asking whether to take it
    /// over. A mesh draft with
    /// unapplied changes in the active tab asks first. The job, when one
    /// starts now.
    pub fn open_file(&mut self, path: &Path) -> Result<Option<JobId>, Refusal> {
        if self.guard(Guarded::Open(path.to_path_buf()))? {
            return self.open_now(path, |_, _| {});
        }
        Ok(None)
    }

    /// Makes sure the session's edits are saved: one kept in a Project
    /// waits on a job for its saves to land, and one kept nowhere asks where
    /// to keep it first. A read-only session is refused, saying why. A mesh
    /// draft with unapplied changes in it asks before either. The job, when
    /// one starts now.
    pub fn save(&mut self, session: SessionId) -> Result<Option<JobId>, Refusal> {
        self.tab(session)?;
        self.not_viewing(session)?;
        if self.guard(Guarded::Save(session))? {
            return self.save_now(session);
        }
        Ok(None)
    }

    /// Keeps the session in a new `.clp` Project at `path`, granting its
    /// folder, on a job; it is saved there as it is edited from then on.
    /// `.clp` is added to a path with no extension, and any other is
    /// refused. A mesh draft with unapplied changes asks first. The job,
    /// when one starts now.
    pub fn save_as(&mut self, session: SessionId, path: &Path) -> Result<Option<JobId>, Refusal> {
        self.tab(session)?;
        if self.guard(Guarded::SaveAs(session, path.to_path_buf()))? {
            return self.save_as_now(session, path).map(Some);
        }
        Ok(None)
    }

    /// Writes the version the person accepted, or else the session's
    /// model, as a `.clm` at `path`, granting its folder, on a job, its
    /// textures compressed while [`Self::compress_exports`] is on; `.clm`
    /// is added to a path with no extension, and any other is refused.
    /// Where the session is kept does not change. A mesh draft with
    /// unapplied changes asks first. The job, when one starts now.
    pub fn export_clm(
        &mut self,
        session: SessionId,
        path: &Path,
    ) -> Result<Option<JobId>, Refusal> {
        self.tab(session)?;
        if self.guard(Guarded::ExportModel(session, path.to_path_buf()))? {
            return self.export_clm_now(session, path).map(Some);
        }
        Ok(None)
    }

    /// Writes the live model as a `.clm` at `path`, as [`Self::export_clm`]
    /// does when no version is accepted. The job, when one starts now.
    pub fn export_live_clm(
        &mut self,
        session: SessionId,
        path: &Path,
    ) -> Result<Option<JobId>, Refusal> {
        self.tab(session)?;
        if self.guard(Guarded::ExportLive(session, path.to_path_buf()))? {
            return self.export_now(session, None, path).map(Some);
        }
        Ok(None)
    }

    /// The guard itself, for actions with no entry point here yet: export,
    /// which comes back through [`Self::take_resumed`].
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
                self.open_now(&path, |_, _| {}).ok();
            }
            Guarded::OpenRecent(path) => {
                self.open_recent_now(&path).ok();
            }
            Guarded::Save(session) => {
                self.save_now(session).ok();
            }
            Guarded::SaveAs(session, path) => {
                self.save_as_now(session, &path).ok();
            }
            Guarded::ExportModel(session, path) => {
                self.export_clm_now(session, &path).ok();
            }
            Guarded::ExportLive(session, path) => {
                self.export_now(session, None, &path).ok();
            }
            Guarded::Restore { session, version } => {
                self.restore_now(session, version).ok();
            }
            Guarded::Quit(session) => self.quit_tab(session),
            Guarded::Export => self.resumed = Some(action),
        }
    }
}
