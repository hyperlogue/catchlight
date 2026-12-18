//! Slow work run on its own thread against the same host.

use std::time::Instant;

use catchlight_editor_protocol::SessionId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(u64);

/// What a job does, set where it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JobKind {
    /// Opening a model file into a new tab.
    Open,
    /// Keeping the model in a new Project, or waiting for its Project to
    /// hold every edit.
    Save,
    SaveVersion,
    /// Opening a saved version to show it.
    OpenVersion,
    RestoreVersion,
    /// Adding image files to the model as parts.
    ImportArtwork,
    /// Decoding the artwork panel's thumbnails.
    Thumbnails,
    /// Adding artwork to a part from the properties panel.
    Texture,
    MeshGeneration,
    /// Writing the preview PNG.
    Export,
    /// Writing the model as a `.clm`.
    ExportModel,
    /// Reading images for review comments.
    ReviewImages,
    /// Sending the review's new comments to the agent.
    ReviewSend,
    /// Reading and changing character jobs, generating and rigging them.
    CharacterJob,
    /// Reading the edit history, or what changed between two versions.
    History,
    /// Keeping a character's brief, or reading how it was made.
    Brief,
}

impl JobKind {
    /// Undo and redo wait for it. The web disables them while a workspace
    /// action or an edit is in flight; of those, only the artwork import
    /// runs on a job here.
    #[must_use]
    pub const fn holds_history(self) -> bool {
        matches!(self, Self::ImportArtwork)
    }
}

/// A job the UI can show while it runs. It leaves the list when its
/// completion has run on the UI thread; its outcome is reported there,
/// usually as a notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub id: JobId,
    pub kind: JobKind,
    /// For a person: "Saving lan", say.
    pub label: String,
    /// The session it works on, if one.
    pub session: Option<SessionId>,
    /// By the workbench's clock.
    pub started: Instant,
}

#[derive(Debug, Default)]
pub struct Jobs {
    next: u64,
    running: Vec<Job>,
}

impl Jobs {
    pub fn start(
        &mut self,
        kind: JobKind,
        label: String,
        session: Option<SessionId>,
        now: Instant,
    ) -> JobId {
        self.next += 1;
        let id = JobId(self.next);
        self.running.push(Job {
            id,
            kind,
            label,
            session,
            started: now,
        });
        id
    }

    pub fn finish(&mut self, id: JobId) {
        self.running.retain(|job| job.id != id);
    }

    pub fn running(&self) -> &[Job] {
        &self.running
    }
}
