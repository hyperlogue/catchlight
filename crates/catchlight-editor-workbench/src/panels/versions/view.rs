//! What the version list, its trigger and the banner over a version on show
//! say.

use catchlight_editor_protocol::{Kept, ReviewAuthor, SessionId, VersionInfo};

use super::LABEL_MAX;
use crate::panels::review::{KeptNote, is_viewer};
use crate::workbench::Workbench;

/// The button naming what the viewport shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trigger {
    /// What it reads: "v3 · label", "v3", or "Current".
    pub text: String,
    /// A saved version is on show.
    pub showing: bool,
    /// "v3" while a version is on show.
    pub badge: Option<String>,
    /// The version's label, or "Current" for the live model.
    pub label: Option<String>,
    /// As in "Version: v3 · before the fix".
    pub aria: String,
    pub title: &'static str,
}

/// The live model's row atop the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentRow {
    pub badge: &'static str,
    pub label: &'static str,
    pub detail: &'static str,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionRow {
    pub version: u64,
    /// "v3".
    pub badge: String,
    /// Its label, or "Version 3".
    pub label: String,
    /// "v3 · label", or "v3".
    pub name: String,
    /// An agent saved it: a spark shows before its author.
    pub agent: bool,
    /// "You", the author's name, or "Reviewer".
    pub author: String,
    /// As in "5 min ago"; `None` when the editor had no clock.
    pub time: Option<String>,
    /// What an agent said the version holds.
    pub summary: Option<String>,
    pub selected: bool,
    /// The person accepted it.
    pub accepted: bool,
}

/// The field that saves the next version, and the button that opens it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveForm {
    pub open_label: &'static str,
    pub placeholder: &'static str,
    pub aria: &'static str,
    /// Characters the label field takes.
    pub label_max: usize,
    pub submit: &'static str,
    pub enabled: bool,
}

/// Says the viewport shows a saved version, not the model being edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    pub version: u64,
    /// "v3 · label".
    pub name: String,
    /// " · read-only".
    pub note: &'static str,
    /// "Go back to v3": restores it into the live session.
    pub restore: String,
    pub restore_enabled: bool,
    /// Marks it accepted, or clears the mark when it is.
    pub accept: AcceptButton,
    pub back: &'static str,
    /// Opens the choices [`Workbench::compare_choices`] lists.
    pub compare_with: &'static str,
    /// The status bar's save state while viewing.
    pub save_state: &'static str,
}

/// The banner's accept toggle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptButton {
    /// "Accept v3", or "Accepted" while it is.
    pub label: String,
    pub accepted: bool,
    pub title: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionsView {
    pub trigger: Trigger,
    pub current: CurrentRow,
    /// Newest first.
    pub rows: Vec<VersionRow>,
    pub empty: Option<&'static str>,
    pub save: SaveForm,
    pub kept: Option<KeptNote>,
    pub busy: bool,
    pub banner: Option<Banner>,
}

/// "v3 · label", or "v3" without a label.
#[must_use]
pub fn version_name(version: &VersionInfo) -> String {
    version.label.as_ref().map_or_else(
        || format!("v{}", version.version),
        |label| format!("v{} · {label}", version.version),
    )
}

/// Coarse and short: "just now", "5 min ago", "3 h ago", "2 d ago", else
/// the date as `YYYY-MM-DD`. Times in milliseconds since the Unix epoch; no
/// time is empty.
#[must_use]
pub fn relative_time(ms: u64, now: u64) -> String {
    if ms == 0 {
        return String::new();
    }
    let round = |n: u64, by: u64| (n + by / 2) / by;
    let seconds = round(now.saturating_sub(ms), 1000);
    if seconds < 60 {
        return "just now".to_owned();
    }
    let minutes = round(seconds, 60);
    if minutes < 60 {
        return format!("{minutes} min ago");
    }
    let hours = round(minutes, 60);
    if hours < 24 {
        return format!("{hours} h ago");
    }
    let days = round(hours, 24);
    if days < 14 {
        return format!("{days} d ago");
    }
    date(ms)
}

/// The UTC civil date of a time, by Howard Hinnant's `civil_from_days`.
fn date(ms: u64) -> String {
    let days = (ms / 86_400_000) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

const fn kept_text(kept: Kept) -> Option<&'static str> {
    match kept {
        Kept::Unsaved => Some("Save the model to keep its versions."),
        Kept::Unreadable => Some(
            "Versions kept with this model could not be read and were left untouched. New ones \
             last until this editor closes.",
        ),
        Kept::Stored => None,
    }
}

impl Workbench {
    /// What the version list shows now, `now` being milliseconds since the
    /// Unix epoch.
    #[must_use]
    pub fn versions_view(&self, session: SessionId, now: u64) -> Option<VersionsView> {
        let state = &self.replica(session)?.panels.versions;
        let list = self.versions_of(session);
        let shown = state.viewing.as_ref().map(|v| &v.version);
        let current = shown.map(|v| v.version);
        let reviewer = self.reviewer();
        Some(VersionsView {
            trigger: Trigger {
                text: shown.map_or_else(|| "Current".to_owned(), version_name),
                showing: shown.is_some(),
                badge: shown.map(|v| format!("v{}", v.version)),
                label: match shown {
                    Some(v) => v.label.clone(),
                    None => Some("Current".to_owned()),
                },
                aria: format!(
                    "Version: {}",
                    shown.map_or_else(|| "Current".to_owned(), version_name)
                ),
                title: "Saved versions",
            },
            current: CurrentRow {
                badge: "Now",
                label: "Current",
                detail: "What you are editing",
                selected: current.is_none(),
            },
            rows: list
                .versions
                .iter()
                .rev()
                .map(|v| VersionRow {
                    version: v.version,
                    badge: format!("v{}", v.version),
                    label: v
                        .label
                        .clone()
                        .unwrap_or_else(|| format!("Version {}", v.version)),
                    name: version_name(v),
                    agent: matches!(v.author, ReviewAuthor::Agent { .. }),
                    author: match &v.author {
                        ReviewAuthor::Agent { name, .. } => name.clone(),
                        author if is_viewer(author, reviewer) => "You".to_owned(),
                        ReviewAuthor::Human { name, .. } => {
                            name.clone().unwrap_or_else(|| "Reviewer".to_owned())
                        }
                    },
                    time: (v.time > 0).then(|| relative_time(v.time, now)),
                    summary: v.summary.clone(),
                    selected: current == Some(v.version),
                    accepted: list.accepted == Some(v.version),
                })
                .collect(),
            empty: list.versions.is_empty().then_some("No saved versions yet."),
            save: SaveForm {
                open_label: "Save version…",
                placeholder: "Label (optional)",
                aria: "Version label",
                label_max: LABEL_MAX,
                submit: "Save",
                enabled: !state.busy() && state.viewing.is_none(),
            },
            kept: kept_text(list.kept).map(|text| KeptNote {
                kept: list.kept,
                text,
                problem: list.kept_problem.clone(),
            }),
            busy: state.busy(),
            banner: shown.map(|v| Banner {
                version: v.version,
                name: version_name(v),
                note: " · read-only",
                restore: format!("Go back to v{}", v.version),
                restore_enabled: !state.busy(),
                accept: if list.accepted == Some(v.version) {
                    AcceptButton {
                        label: "Accepted".to_owned(),
                        accepted: true,
                        title: "You accepted this version; Export writes it. Choose again to \
                                clear the mark.",
                    }
                } else {
                    AcceptButton {
                        label: format!("Accept v{}", v.version),
                        accepted: false,
                        title: "Mark this version as the one: Export writes it from then on",
                    }
                },
                back: "Back to current",
                compare_with: "Compare with…",
                save_state: super::VIEWING_STATE,
            }),
        })
    }
}
