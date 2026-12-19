//! The window's settings: desktop notifications of rounds, and how much
//! manual mode has been used, with a way to clear the count.

use catchlight_editor_protocol::USAGE_NOTE;

use crate::workbench::Workbench;

/// A setting that is on or off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingSwitch {
    pub label: &'static str,
    pub hint: &'static str,
    pub on: bool,
}

/// One project's line under the manual mode use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectLine {
    pub title: String,
    /// As in "on once, 2 edits by hand in 5 rounds".
    pub counted: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageSection {
    pub heading: &'static str,
    /// As in "Manual mode: on 3 times for 25 min, 12 edits by hand in 40
    /// rounds".
    pub summary: String,
    /// As in "By kind: mesh 5, opacity 4"; `None` before any edit by hand.
    pub kinds: Option<String>,
    /// The projects counted, the most used first.
    pub projects: Vec<ProjectLine>,
    /// That the counts never leave this computer, and where they are kept.
    pub note: String,
    pub clear: &'static str,
    /// Something has been counted.
    pub can_clear: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsView {
    pub title: &'static str,
    pub notify: SettingSwitch,
    pub usage: UsageSection,
    pub close: &'static str,
}

/// The most projects the settings list; the CLI prints them all.
const MOST_PROJECTS: usize = 5;

impl Workbench {
    pub fn open_settings(&mut self) {
        self.room.settings = true;
        self.changes.bump();
    }

    pub fn close_settings(&mut self) {
        if self.room.settings {
            self.room.settings = false;
            self.changes.bump();
        }
    }

    /// The settings, while they are open.
    #[must_use]
    pub fn settings_view(&self) -> Option<SettingsView> {
        if !self.room.settings {
            return None;
        }
        let usage = self.manual_usage();
        let mut projects: Vec<_> = usage.projects.values().collect();
        projects.sort_by(|a, b| {
            (b.counts.switched_on, b.counts.edits, b.counts.rounds)
                .cmp(&(a.counts.switched_on, a.counts.edits, a.counts.rounds))
                .then(a.title.cmp(&b.title))
        });
        let note = self.usage_path().map_or_else(
            || USAGE_NOTE.to_owned(),
            |path| format!("{USAGE_NOTE} Kept in {}.", path.display()),
        );
        Some(SettingsView {
            title: "Settings",
            notify: SettingSwitch {
                label: "Notify me when a round lands",
                hint: "A desktop notification when your agent presents a round or asks a \
                       question while this window is in the background.",
                on: self.round_notifications(),
            },
            usage: UsageSection {
                heading: "Manual mode use",
                summary: usage.overall.summary(),
                kinds: usage
                    .overall
                    .kinds()
                    .map(|kinds| format!("By kind: {kinds}")),
                projects: projects
                    .into_iter()
                    .take(MOST_PROJECTS)
                    .map(|p| ProjectLine {
                        title: p.title.clone(),
                        counted: p.counts.counted(),
                    })
                    .collect(),
                note,
                clear: "Clear",
                can_clear: usage.overall != catchlight_editor_protocol::UsageCounts::default(),
            },
            close: "Close",
        })
    }
}
