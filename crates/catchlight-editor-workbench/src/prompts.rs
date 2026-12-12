//! Questions for the person, held as state until the UI answers them.

use std::path::PathBuf;

use catchlight_editor_protocol::SessionId;

use crate::modes::Guarded;
use crate::panels::Question;
use crate::panels::character_job::Start;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PromptId(u64);

#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub id: PromptId,
    pub kind: PromptKind,
}

/// Each kind names the answers it takes.
#[derive(Debug, Clone, PartialEq)]
pub enum PromptKind {
    /// A tab with unsaved changes is closing: [`Answer::Save`] then close,
    /// [`Answer::KeepEditing`], or [`Answer::Discard`] the changes and close.
    UnsavedChanges { session: SessionId, title: String },
    /// A save has no file to go to: [`Answer::Location`], from the system's
    /// save dialog, or [`Answer::Cancel`].
    SaveLocation { session: SessionId, title: String },
    /// A session kept in a Project is closing, or the Editor quitting, and
    /// its Project would not take its last edits: [`Answer::KeepEditing`],
    /// or [`Answer::Discard`] them and close or quit.
    SaveFailed {
        session: SessionId,
        title: String,
        /// Why, as the save said.
        problem: String,
    },
    /// A Project opened read-only because another program has it open to
    /// write: [`Answer::TakeOver`] to edit it here too, or [`Answer::Keep`]
    /// it read-only.
    OpenElsewhere {
        session: SessionId,
        title: String,
        /// The other program in its own words; empty when it cannot be
        /// told.
        holder: String,
    },
    /// `action` would leave a mesh draft with unapplied changes:
    /// [`Answer::KeepEditing`], [`Answer::Discard`] the draft and go on, or
    /// [`Answer::Apply`] it and go on. Apply is not an answer while the
    /// draft is stale ([`MeshMode::stale`](crate::MeshMode::stale)).
    MeshDraft {
        session: SessionId,
        title: String,
        action: Guarded,
    },
    /// A panel's question, which names the answers it takes and holds what
    /// each one does.
    Panel {
        session: SessionId,
        question: Question,
    },
    /// A new character needs a project before anything is made for it:
    /// [`Answer::Location`], from the system's save dialog, starts it there
    /// from `start`; [`Answer::Cancel`] makes nothing.
    CharacterLocation { title: String, start: Start },
}

impl PromptKind {
    /// The session it is about; a new character's location is about none.
    #[must_use]
    pub const fn session(&self) -> Option<SessionId> {
        match self {
            Self::UnsavedChanges { session, .. }
            | Self::SaveLocation { session, .. }
            | Self::SaveFailed { session, .. }
            | Self::OpenElsewhere { session, .. }
            | Self::MeshDraft { session, .. }
            | Self::Panel { session, .. } => Some(*session),
            Self::CharacterLocation { .. } => None,
        }
    }

    const fn takes(&self, answer: &Answer) -> bool {
        if let Self::Panel { question, .. } = self {
            return question.takes(answer);
        }
        matches!(
            (self, answer),
            (
                Self::UnsavedChanges { .. },
                Answer::Save | Answer::KeepEditing | Answer::Discard
            ) | (
                Self::SaveLocation { .. } | Self::CharacterLocation { .. },
                Answer::Location(_) | Answer::Cancel
            ) | (
                Self::SaveFailed { .. },
                Answer::KeepEditing | Answer::Discard
            ) | (Self::OpenElsewhere { .. }, Answer::TakeOver | Answer::Keep)
                | (
                    Self::MeshDraft { .. },
                    Answer::KeepEditing | Answer::Discard | Answer::Apply
                )
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Save,
    KeepEditing,
    Discard,
    Location(PathBuf),
    Cancel,
    Apply,
    Keep,
    Replace,
    /// Write a Project another program also has open to write.
    TakeOver,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AnswerError {
    #[error("that question is no longer asked")]
    NotAsked,
    #[error("that is not an answer to this question")]
    NotAnAnswer,
}

/// What the workbench does once the person has answered, and once the save
/// an answer started has finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    Nothing,
    Close,
    /// Asked by a quit, which goes ahead once nothing is left to ask: a
    /// discard leaves the session as it is.
    Quit,
}

#[derive(Debug, Default)]
pub struct Prompts {
    next: u64,
    pending: Vec<(Prompt, Then)>,
}

impl Prompts {
    pub fn ask(&mut self, kind: PromptKind, then: Then) -> PromptId {
        if let Some((asked, _)) = self.pending.iter().find(|(p, _)| p.kind == kind) {
            return asked.id;
        }
        self.next += 1;
        let id = PromptId(self.next);
        self.pending.push((Prompt { id, kind }, then));
        id
    }

    pub fn get(&self, id: PromptId) -> Option<&Prompt> {
        self.pending.iter().map(|(p, _)| p).find(|p| p.id == id)
    }

    pub fn take(&mut self, id: PromptId, answer: &Answer) -> Result<(Prompt, Then), AnswerError> {
        let at = self
            .pending
            .iter()
            .position(|(p, _)| p.id == id)
            .ok_or(AnswerError::NotAsked)?;
        if !self.pending[at].0.kind.takes(answer) {
            return Err(AnswerError::NotAnAnswer);
        }
        Ok(self.pending.remove(at))
    }

    /// Drops every question about a session that is gone.
    pub fn retain_sessions(&mut self, open: impl Fn(SessionId) -> bool) -> bool {
        let before = self.pending.len();
        self.pending
            .retain(|(p, _)| p.kind.session().is_none_or(&open));
        self.pending.len() != before
    }

    /// Drops every question `asked` picks out.
    pub fn withdraw(&mut self, asked: impl Fn(&Prompt, Then) -> bool) {
        self.pending.retain(|(p, then)| !asked(p, *then));
    }

    pub fn pending(&self) -> impl Iterator<Item = &Prompt> {
        self.pending.iter().map(|(p, _)| p)
    }
}
