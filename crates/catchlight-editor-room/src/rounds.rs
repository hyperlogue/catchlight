//! The rounds strip: every saved version in order, marked by who saved it,
//! the accepted one ticked, and the live session last. Clicking a version
//! holds the view on it read-only; dragging one onto another, or onto
//! Live, compares the two. "Go back to vN" restores a version, and stands
//! in for undo outside manual mode so the person never undoes half of an
//! agent's round.

use catchlight_editor_protocol::ReviewAuthor;
use serde::{Deserialize, Serialize};

use super::view::{Side, Which};
use super::{Facts, is_viewer, version_name};

/// Who saved a version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedBy {
    Agent,
    Person,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LiveChip {
    pub label: &'static str,
    pub title: &'static str,
    /// The view shows the live session alone.
    pub selected: bool,
    /// The compare side showing it.
    pub side: Option<Which>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoundsStrip {
    /// Oldest first.
    pub chips: Vec<RoundChip>,
    pub live: LiveChip,
    /// Said while there is no version yet.
    pub empty: Option<&'static str>,
}

/// Why going back waits: there is nothing saved to go back to.
pub const NO_VERSION: &str = "There is no saved version to go back to yet.";

/// "Go back to vN".
#[must_use]
pub fn go_back_label(version: u64) -> String {
    format!("Go back to v{version}")
}

/// The strip, with the view held on `shown` or comparing the two sides.
#[must_use]
pub fn strip(
    facts: &Facts<'_>,
    shown: Option<u64>,
    comparing: Option<(Side, Side)>,
) -> RoundsStrip {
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
    RoundsStrip {
        chips: facts
            .versions
            .iter()
            .map(|v| {
                let (by, who) = match &v.author {
                    ReviewAuthor::Agent { name, .. } => (SavedBy::Agent, name.clone()),
                    author if is_viewer(author, facts.viewer) => {
                        (SavedBy::Person, "you".to_owned())
                    }
                    ReviewAuthor::Human { name, .. } => (
                        SavedBy::Person,
                        name.clone().unwrap_or_else(|| "a reviewer".to_owned()),
                    ),
                };
                let accepted = facts.accepted == Some(v.version);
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
            title: "The model as it is now, as your agent edits it. Drag a version here to \
                    compare it with Live.",
            selected: shown.is_none() && comparing.is_none(),
            side: side_of(Side::Live),
        },
        empty: facts.versions.is_empty().then_some("No rounds yet"),
    }
}
