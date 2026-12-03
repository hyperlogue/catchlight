//! The guard: what would drop a mesh draft with unapplied changes asks
//! first, as a prompt whose continuation is the action itself.

use std::path::PathBuf;

use catchlight_editor_protocol::SessionId;

use super::Mode;
use crate::prompts::{Answer, PromptKind, Then};
use crate::{Refusal, Workbench};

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
}

impl Guarded {
    /// The session whose draft this would leave.
    const fn session(&self, active: Option<SessionId>) -> Option<SessionId> {
        match self {
            Self::Mode { session, .. }
            | Self::Close(session)
            | Self::Save(session)
            | Self::SaveAs(session, _) => Some(*session),
            Self::SwitchTab(_) | Self::NewSession | Self::Open(_) | Self::Import | Self::Export => {
                active
            }
        }
    }
}

impl Workbench {
    /// Call before a guarded action. `true`: go ahead now; a mesh draft with
    /// no changes has been closed. `false`: the draft has unapplied
    /// changes, so a [`PromptKind::MeshDraft`] now asks whether to keep
    /// editing, discard the draft, or apply it; the workbench runs the
    /// action itself once the answer lets it through.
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
            Answer::Discard => {
                if let Some(replica) = self.replica_mut(session) {
                    replica.leave_mesh(Vec::new());
                }
            }
            Answer::Apply => {
                if self.apply_mesh(session).is_err() {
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
                self.switch_to(session).ok();
            }
            Guarded::Close(session) => {
                self.close(session).ok();
            }
            Guarded::NewSession => {
                self.new_session().ok();
            }
            Guarded::Open(path) => {
                self.open_file(&path).ok();
            }
            Guarded::Save(session) => {
                self.save(session).ok();
            }
            Guarded::SaveAs(session, path) => {
                self.save_as(session, &path).ok();
            }
            Guarded::Import | Guarded::Export => self.resumed = Some(action),
        }
    }
}
