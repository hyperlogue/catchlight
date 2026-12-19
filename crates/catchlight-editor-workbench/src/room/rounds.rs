//! The rounds strip: every saved version in order, marked by who saved it,
//! the accepted one ticked, and the live session last. Clicking a version
//! holds the view on it read-only; dragging one onto another, or onto
//! Live, compares the two. "Go back to vN" restores a version, and stands
//! in for undo outside manual mode so the person never undoes half of an
//! agent's round. Export writes the accepted version when there is one.

use std::path::Path;

use catchlight_editor_protocol::{Command, ErrorCode, Reply, ResponseBody, SessionId, VersionInfo};
use catchlight_editor_room::rounds;

use crate::jobs::{JobId, JobKind};
use crate::modes::Guarded;
use crate::notices::NoticeLevel;
use crate::workbench::{Refusal, Workbench};

pub use catchlight_editor_room::rounds::{
    LiveChip, NO_VERSION, RoundChip, RoundsStrip, SavedBy, go_back_label,
};

impl Workbench {
    /// The strip for the tab; `None` for a tab whose model keeps no
    /// versions, such as a `.clm` shown read-only.
    #[must_use]
    pub fn rounds_strip(&self, session: SessionId) -> Option<RoundsStrip> {
        let replica = self.replica(session)?;
        if replica.read_only() {
            return None;
        }
        let list = self.versions_of(session);
        let review = self.review_of(session);
        let clips = self.review_clips(session);
        let shown = self.viewing(session).map(|v| v.version.version);
        Some(rounds::strip(
            &self.room_facts(&list, &review, &clips),
            shown,
            self.comparing(session),
        ))
    }

    /// The versions shown as rounds, oldest first: every saved version but
    /// those the host saved on its own ([`rounds::automatic`]).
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

    /// Writes the accepted version's `.clm` at `path`, byte for byte as it
    /// was saved, on a job.
    pub(crate) fn export_version_now(
        &mut self,
        session: SessionId,
        version: u64,
        path: &Path,
    ) -> Result<JobId, Refusal> {
        let path = crate::workbench::with_extension(path, "clm", |name| {
            format!("Export Model writes a .clm model, and “{name}” is not one.")
        })
        .inspect_err(|refusal| {
            self.notify(NoticeLevel::Error, Some(session), refusal.message.clone());
        })?;
        self.granted(&path).inspect_err(|refusal| {
            self.notify(NoticeLevel::Error, Some(session), refusal.message.clone());
        })?;
        Ok(self.spawn_job(
            JobKind::ExportModel,
            format!("Exporting v{version}"),
            Some(session),
            move |host| {
                let (reply, payload) = host.handle_with(
                    crate::host::by_person(0, Command::VersionGet { session, version }),
                    catchlight_editor_server::Attachments::none(),
                );
                match (reply, payload) {
                    (
                        Reply::Ok {
                            body: ResponseBody::Version { .. },
                            ..
                        },
                        Some(payload),
                    ) => std::fs::write(&path, &payload.bytes)
                        .map(|()| path)
                        .map_err(|e| e.to_string()),
                    (Reply::Err { message, .. }, _) => Err(message),
                    _ => Err("the host gave no model for the version".to_owned()),
                }
            },
            move |workbench, written| match written {
                Ok(path) => {
                    let name = path
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    workbench.notify(
                        NoticeLevel::Info,
                        Some(session),
                        format!("Exported v{version} as {name}"),
                    );
                }
                Err(message) => {
                    workbench.notify(
                        NoticeLevel::Error,
                        Some(session),
                        format!("Could not export v{version}: {message}"),
                    );
                }
            },
        ))
    }
}
