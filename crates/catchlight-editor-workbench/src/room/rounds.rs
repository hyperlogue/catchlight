//! The rounds strip: every saved version in order, marked by who saved it,
//! the accepted one ticked, and the live session last. Clicking a version
//! holds the view on it read-only; dragging one onto another, or onto
//! Live, compares the two. "Go back to vN" restores a version, and stands
//! in for undo outside manual mode so the person never undoes half of an
//! agent's round. Export writes the accepted version when there is one.

use std::path::Path;

use catchlight_editor_protocol::{
    Command, ErrorCode, Reply, ResponseBody, Review, ReviewAuthor, ReviewClipInfo, SessionId,
    VersionInfo,
};

use crate::jobs::{JobId, JobKind};
use crate::modes::Guarded;
use crate::notices::NoticeLevel;
use crate::panels::review::is_viewer;
use crate::panels::versions::version_name;
use crate::room::view::{Side, Which};
use crate::workbench::{Refusal, Workbench};

/// Who saved a version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedBy {
    Agent,
    Person,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundChip {
    pub version: u64,
    /// "v3".
    pub label: String,
    /// As in "v3 · tidier hair, saved by Claude. Accepted."
    pub title: String,
    pub by: SavedBy,
    pub accepted: bool,
    /// The view is held on it.
    pub selected: bool,
    /// The compare side showing it.
    pub side: Option<Which>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveChip {
    pub label: &'static str,
    pub title: &'static str,
    /// The view shows the live session alone.
    pub selected: bool,
    /// The compare side showing it.
    pub side: Option<Which>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundsStrip {
    /// Oldest first.
    pub chips: Vec<RoundChip>,
    pub live: LiveChip,
    /// Said while there is no version yet.
    pub empty: Option<&'static str>,
}

/// Why going back waits: there is nothing saved to go back to.
pub const NO_VERSION: &str = "There is no saved version to go back to yet.";

/// The labels the host gave versions it saved on its own before it
/// marked them, for projects saved then.
const AUTOMATIC_LABELS: &[&str] = &[catchlight_editor_server::character_job::BEFORE_RERIG];

/// A version the host saved on its own, as before a re-rig, by its mark or
/// in an older project by its label, which nothing in the review points at: no clip was written for it, no comment points
/// at it or offers it, and the person did not accept it. The rounds strip,
/// the round card and Compare leave these out.
pub(crate) fn automatic(
    version: &VersionInfo,
    review: &Review,
    clips: &[ReviewClipInfo],
    accepted: Option<u64>,
) -> bool {
    let v = version.version;
    let labelled = version
        .label
        .as_deref()
        .is_some_and(|label| AUTOMATIC_LABELS.contains(&label.trim()));
    let pointed = accepted == Some(v)
        || clips.iter().any(|clip| clip.version == Some(v))
        || review
            .threads
            .iter()
            .flat_map(|t| &t.comments)
            .any(|c| c.version == Some(v) || c.options.contains(&v));
    (version.automatic || labelled) && !pointed
}

fn go_back_label(version: u64) -> String {
    format!("Go back to v{version}")
}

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
        let rounds = self.round_versions(session);
        let shown = self.viewing(session).map(|v| v.version.version);
        let comparing = self.comparing(session);
        let side_of = |side: Side| {
            let (a, b) = comparing?;
            if a == side {
                Some(Which::A)
            } else if b == side {
                Some(Which::B)
            } else {
                None
            }
        };
        let reviewer = self.reviewer();
        Some(RoundsStrip {
            chips: rounds
                .iter()
                .map(|v| {
                    let (by, who) = match &v.author {
                        ReviewAuthor::Agent { name, .. } => (SavedBy::Agent, name.clone()),
                        author if is_viewer(author, reviewer) => {
                            (SavedBy::Person, "you".to_owned())
                        }
                        ReviewAuthor::Human { name, .. } => (
                            SavedBy::Person,
                            name.clone().unwrap_or_else(|| "a reviewer".to_owned()),
                        ),
                    };
                    let accepted = list.accepted == Some(v.version);
                    RoundChip {
                        version: v.version,
                        label: format!("v{}", v.version),
                        title: format!(
                            "{}, saved by {who}.{}",
                            version_name(v),
                            if accepted { " Accepted." } else { "" }
                        ),
                        by,
                        accepted,
                        selected: shown == Some(v.version),
                        side: side_of(Side::Version(v.version)),
                    }
                })
                .collect(),
            live: LiveChip {
                label: "Live",
                title: "The model as it is now, as your agent edits it. Drag a version here \
                        to compare it with Live.",
                selected: shown.is_none() && comparing.is_none(),
                side: side_of(Side::Live),
            },
            empty: rounds.is_empty().then_some("No rounds yet"),
        })
    }

    /// The versions shown as rounds, oldest first: every saved version but
    /// those the host saved on its own ([`automatic`]).
    pub(crate) fn round_versions(&self, session: SessionId) -> Vec<VersionInfo> {
        let list = self.versions_of(session);
        let review = self.review_of(session);
        let clips = self.review_clips(session);
        list.versions
            .iter()
            .filter(|v| !automatic(v, &review, &clips, list.accepted))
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
