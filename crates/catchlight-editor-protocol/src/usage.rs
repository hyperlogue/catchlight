//! How much manual mode is used: counted by the native Editor into a file in
//! the user's state directory, shown in its settings and printed by
//! `catchlight-editor-cli usage show`. Nothing reads it but those two.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The file's name in the user's state directory.
pub const USAGE_FILE: &str = "manual-mode-usage.json";

/// The file's format; another is read as empty.
pub const USAGE_FORMAT: u32 = 1;

/// Written at the top of the file, and said wherever it is shown.
pub const USAGE_NOTE: &str = "Counted by the Catchlight Editor on this computer only. Nothing in \
                              this file is ever sent anywhere.";

/// Counts for one project, or for all of them.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(default)]
pub struct UsageCounts {
    /// Times the person switched manual mode on.
    pub switched_on: u64,
    /// Milliseconds manual mode was on.
    pub millis_on: u64,
    /// Edits made by hand in manual mode: one per command or gesture.
    pub edits: u64,
    /// Those edits by what they changed, as "mesh", "opacity" or "deleted";
    /// one edit can count under several kinds.
    pub edits_by_kind: BTreeMap<String, u64>,
    /// Rounds an agent presented.
    pub rounds: u64,
}

/// One project's counts, under the name its tab showed.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectUsage {
    pub title: String,
    #[serde(flatten)]
    pub counts: UsageCounts,
}

/// The whole file.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ManualUsage {
    pub format: u32,
    pub note: String,
    pub overall: UsageCounts,
    /// By the project's file, or by its title for a model kept nowhere.
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectUsage>,
}

impl Default for ManualUsage {
    fn default() -> Self {
        Self {
            format: USAGE_FORMAT,
            note: USAGE_NOTE.to_owned(),
            overall: UsageCounts::default(),
            projects: BTreeMap::new(),
        }
    }
}

impl ManualUsage {
    /// Reads the file's bytes; `None` for another format or bytes that are
    /// not this file.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let usage: Self = serde_json::from_slice(bytes).ok()?;
        (usage.format == USAGE_FORMAT).then_some(usage)
    }
}

fn plural(n: u64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// As in "40 min" or "2 h 5 min".
#[must_use]
pub fn usage_duration(millis: u64) -> String {
    let minutes = millis / 60_000;
    match minutes {
        0 => "under a minute".to_owned(),
        1..60 => format!("{minutes} min"),
        _ => format!("{} h {} min", minutes / 60, minutes % 60),
    }
}

impl UsageCounts {
    /// As in "Manual mode: on 3 times for 25 min, 12 edits by hand in 40
    /// rounds".
    #[must_use]
    pub fn summary(&self) -> String {
        format!("Manual mode: {}", self.counted())
    }

    /// The summary without its "Manual mode: ", as in "on once, 2 edits by
    /// hand in 5 rounds".
    #[must_use]
    pub fn counted(&self) -> String {
        let on = match self.switched_on {
            0 => "never switched on".to_owned(),
            1 => "on once".to_owned(),
            n => format!("on {n} times"),
        };
        let time = if self.millis_on > 0 {
            format!(" for {}", usage_duration(self.millis_on))
        } else {
            String::new()
        };
        format!(
            "{on}{time}, {} by hand in {}",
            plural(self.edits, "edit", "edits"),
            plural(self.rounds, "round", "rounds"),
        )
    }

    /// As in "mesh 5, opacity 4, deleted 1", the most first; `None` before
    /// any edit by hand.
    #[must_use]
    pub fn kinds(&self) -> Option<String> {
        let mut kinds: Vec<(&String, &u64)> = self.edits_by_kind.iter().collect();
        kinds.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        (!kinds.is_empty()).then(|| {
            kinds
                .iter()
                .map(|(kind, n)| format!("{kind} {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_says_times_time_edits_and_rounds() {
        let mut counts = UsageCounts::default();
        assert_eq!(
            counts.summary(),
            "Manual mode: never switched on, 0 edits by hand in 0 rounds"
        );
        counts.switched_on = 3;
        counts.millis_on = 25 * 60_000 + 10;
        counts.edits = 12;
        counts.rounds = 40;
        assert_eq!(
            counts.summary(),
            "Manual mode: on 3 times for 25 min, 12 edits by hand in 40 rounds"
        );
        counts.switched_on = 1;
        counts.millis_on = 125 * 60_000;
        counts.edits = 1;
        counts.rounds = 1;
        assert_eq!(
            counts.summary(),
            "Manual mode: on once for 2 h 5 min, 1 edit by hand in 1 round"
        );
        assert_eq!(counts.kinds(), None);
        counts.edits_by_kind = [("opacity", 4), ("mesh", 5), ("deleted", 4)]
            .into_iter()
            .map(|(k, n)| (k.to_owned(), n))
            .collect();
        assert_eq!(
            counts.kinds().as_deref(),
            Some("mesh 5, deleted 4, opacity 4")
        );
    }

    #[test]
    fn another_format_reads_as_nothing() {
        let usage = ManualUsage::default();
        let bytes = serde_json::to_vec(&usage).unwrap_or_default();
        assert_eq!(ManualUsage::parse(&bytes), Some(usage));
        assert_eq!(ManualUsage::parse(br#"{"format": 2, "note": ""}"#), None);
        assert_eq!(ManualUsage::parse(b"not json"), None);
    }
}
