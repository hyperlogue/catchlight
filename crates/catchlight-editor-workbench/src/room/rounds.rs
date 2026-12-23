//! Rounds: the versions an agent presented, with the one the person
//! accepted. "Go back to vN" restores a version, and stands in for undo
//! outside manual mode so the person never undoes half of an agent's
//! round. Export writes the accepted version when there is one.

use catchlight_editor_protocol::{Command, ErrorCode, SessionId, VersionInfo};

use crate::jobs::JobId;
use crate::modes::Guarded;
use crate::workbench::{Refusal, Workbench};

pub use catchlight_editor_view::room::rounds::{NO_VERSION, go_back_label};

impl Workbench {
    /// The versions shown as rounds, oldest first: every saved version but
    /// those the host saved on its own ([`catchlight_editor_view::room::rounds::automatic`]).
    pub(crate) fn round_versions(&self, session: SessionId) -> Vec<VersionInfo> {
        let list = self.versions_of(session);
        let review = self.review_of(session);
        let clips = self.review_clips(session);
        self.room_facts(&list, &review, &clips)
            .rounds()
            .into_iter()
            .cloned()
            .collect()
    }

    /// The newest saved version, which undo goes back to outside manual
    /// mode.
    #[must_use]
    pub fn newest_version(&self, session: SessionId) -> Option<u64> {
        self.versions_of(session).versions.last().map(|v| v.version)
    }

    /// The version the person accepted, if any.
    #[must_use]
    pub fn accepted_version(&self, session: SessionId) -> Option<u64> {
        self.versions_of(session).accepted
    }

    /// "Go back to vN" for the newest version, as the Edit menu offers it
    /// in place of undo.
    #[must_use]
    pub fn go_back_label(&self, session: Option<SessionId>) -> String {
        session
            .and_then(|s| self.newest_version(s))
            .map_or_else(|| "Go back to a version".to_owned(), go_back_label)
    }

    /// Restores `version` into the live session as one edit, on a job, and
    /// shows the live session. A mesh draft with unapplied changes asks
    /// first. The job, when one starts now.
    pub fn go_back(&mut self, session: SessionId, version: u64) -> Result<Option<JobId>, Refusal> {
        if !self
            .versions_of(session)
            .versions
            .iter()
            .any(|v| v.version == version)
        {
            let text = format!("Version {version} is not among this model's versions.");
            return Err(self.refuse(session, &text));
        }
        if self.guard(Guarded::Restore { session, version })? {
            return self.restore_now(session, version).map(Some);
        }
        Ok(None)
    }

    /// Undo outside manual mode: back to the newest version.
    pub(crate) fn go_back_to_newest(
        &mut self,
        session: SessionId,
    ) -> Result<Option<JobId>, Refusal> {
        let Some(version) = self.newest_version(session) else {
            return Err(Refusal::new(ErrorCode::BadRequest, NO_VERSION));
        };
        self.go_back(session, version)
    }

    /// Marks `version` as the one the person accepts, or with `None` clears
    /// the mark. Export writes the accepted version from then on.
    pub fn accept_version(
        &mut self,
        session: SessionId,
        version: Option<u64>,
    ) -> Result<(), Refusal> {
        self.send(Command::VersionAccept { session, version })?;
        self.versions_changed(session);
        Ok(())
    }
}
