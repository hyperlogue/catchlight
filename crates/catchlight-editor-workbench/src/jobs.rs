//! Slow work run on its own thread against the same host.

use std::time::Instant;

use catchlight_editor_protocol::SessionId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(u64);

/// A job the UI can show while it runs. It leaves the list when its
/// completion has run on the UI thread; its outcome is reported there,
/// usually as a notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub id: JobId,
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
    pub fn start(&mut self, label: String, session: Option<SessionId>, now: Instant) -> JobId {
        self.next += 1;
        let id = JobId(self.next);
        self.running.push(Job {
            id,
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
