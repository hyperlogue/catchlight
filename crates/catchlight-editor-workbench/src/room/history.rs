//! Who changed the model, and why. History lists the edit history's entries
//! with their authors and notes, grouped under the version saved after
//! them; a round card says what changed between its version and the one
//! before it. Both are read through commands on a job, off the UI thread,
//! and kept until the live revision or the versions compared move on.

use std::sync::Arc;

use catchlight_editor_protocol::{
    Command, EditHistoryEntry, ModelAt, Reply, ResponseBody, ReviewAuthor, SessionId,
};
use catchlight_editor_server::Editor;
use catchlight_editor_view::room::changes::{self, Changed, author_name};

use crate::jobs::JobKind;
use crate::modes::workspace::LeftTab;
use crate::panels::official::EmptyState;

use crate::panels::versions::version_name;
use crate::room::InspectTab;
use crate::workbench::Workbench;

pub use catchlight_editor_view::room::changes::{
    FIRST_CHANGES, MoreButton, RawChanges, WhatChanged,
};

pub const NO_EDITS: EmptyState = EmptyState {
    icon: "history",
    title: "No edits yet",
    text: "Each edit to the model shows here with who made it and why.",
};

const READING_HISTORY: &str = "Reading the history…";

/// History's and the round card's reads on a replica.
#[derive(Debug, Default)]
pub struct State {
    /// The history as last read, with the live revision it was asked at.
    history: Option<(u64, Read<History>)>,
    /// A read of the history runs.
    reading_history: bool,
    /// What changed between two versions, as last read.
    changed: Option<((u64, u64), Read<Changed>)>,
    /// A read of what changed runs.
    reading_changed: bool,
    /// The round whose every change shows rather than the first few.
    all_changes: Option<u64>,
}

/// A read's result, or why it failed.
type Read<T> = Arc<Result<T, String>>;

#[derive(Debug)]
struct History {
    root: u64,
    current: u64,
    entries: Vec<EditHistoryEntry>,
}

impl History {
    fn read(host: &Editor, session: SessionId) -> Result<Self, String> {
        match host.handle(crate::host::by_person(
            0,
            Command::EditHistoryGet {
                session,
                if_rev: None,
            },
        )) {
            Reply::Ok {
                body:
                    ResponseBody::EditHistory {
                        root,
                        current,
                        entries,
                        ..
                    },
                ..
            } => Ok(Self {
                root,
                current,
                entries,
            }),
            Reply::Err { message, .. } => Err(message),
            _ => Err("the host gave no history".to_owned()),
        }
    }

    fn entry(&self, revision: u64) -> Option<&EditHistoryEntry> {
        self.entries.iter().find(|e| e.revision == revision)
    }

    /// The live model's line of edits, oldest first, without the model
    /// the session opened with.
    fn line(&self) -> Vec<&EditHistoryEntry> {
        let mut line = Vec::new();
        let mut at = self.entry(self.current);
        while let Some(entry) = at {
            if entry.revision != self.root {
                line.push(entry);
            }
            at = entry.parent.and_then(|parent| self.entry(parent));
        }
        line.reverse();
        line
    }
}

/// One edit in History.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub revision: u64,
    /// As in "r42".
    pub revision_text: String,
    pub author: String,
    pub agent: bool,
    /// Why, in the author's line; "No note" when they gave none.
    pub note: String,
    pub noted: bool,
}

/// The edits before one version was saved, or since the newest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryGroup {
    /// `None` for the edits not yet saved in a version.
    pub version: Option<u64>,
    /// As in "v7 · tidier hair", or "Live, not saved yet".
    pub heading: String,
    /// Newest first.
    pub entries: Vec<HistoryEntry>,
}

/// History, read-only: in Inspect, and in manual mode's left panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryView {
    pub title: &'static str,
    pub hint: &'static str,
    /// Newest first.
    pub groups: Vec<HistoryGroup>,
    pub empty: Option<EmptyState>,
    /// Said while the history is read, or why it could not be.
    pub note: Option<String>,
    /// The round on the card: what changed since the round before, item
    /// by item and with values, for the agent's sake; in manual mode only.
    pub changes: Option<RawChanges>,
}

impl Workbench {
    /// History is on show for the tab: Inspect's History tab, or manual
    /// mode's left panel on History.
    pub(crate) fn history_shown(&self) -> bool {
        if self.room.manual {
            self.chosen.left == LeftTab::History
        } else {
            self.room.inspect && self.room.inspect_tab == InspectTab::History
        }
    }

    /// The round's version and the one its changes are counted from: the
    /// previous round's, else the previous saved version.
    pub(crate) fn round_pair(&self, session: SessionId) -> Option<(u64, u64)> {
        let list = self.versions_of(session);
        let review = self.review_of(session);
        let clips = self.review_clips(session);
        changes::round_pair(&self.room_facts(&list, &review, &clips))
    }

    /// Starts the reads the views on show want: the history at the live
    /// revision while History shows, and what changed in the round on the
    /// card. One read of each runs at a time.
    pub(crate) fn follow_history(&mut self) {
        let Some(session) = self.active() else {
            return;
        };
        let Some(replica) = self.replica(session) else {
            return;
        };
        let rev = replica.rev();
        let state = &replica.panels.history;
        let history_due = self.history_shown()
            && !state.reading_history
            && state.history.as_ref().is_none_or(|(at, _)| *at != rev);
        let changed_due = if self.room.manual || state.reading_changed {
            None
        } else {
            self.round_pair(session)
                .filter(|pair| state.changed.as_ref().is_none_or(|(at, _)| at != pair))
        };
        if history_due {
            self.read_history(session, rev);
        }
        if let Some(pair) = changed_due {
            self.read_changed(session, pair);
        }
    }

    fn history_state(&mut self, session: SessionId) -> Option<&mut State> {
        Some(&mut self.replica_mut(session)?.panels_mut().history)
    }

    fn read_history(&mut self, session: SessionId, rev: u64) {
        if let Some(state) = self.history_state(session) {
            state.reading_history = true;
        }
        self.spawn_job(
            JobKind::History,
            "Reading the edit history",
            Some(session),
            move |host| History::read(host, session),
            move |workbench, read| {
                if let Some(state) = workbench.history_state(session) {
                    state.reading_history = false;
                    state.history = Some((rev, Arc::new(read)));
                }
            },
        );
    }

    fn read_changed(&mut self, session: SessionId, (from, to): (u64, u64)) {
        let list = self.versions_of(session);
        let rev_of = |version: u64| {
            list.versions
                .iter()
                .find(|v| v.version == version)
                .map(|v| v.rev)
        };
        let (Some(from_rev), Some(to_rev)) = (rev_of(from), rev_of(to)) else {
            return;
        };
        if let Some(state) = self.history_state(session) {
            state.reading_changed = true;
        }
        self.spawn_job(
            JobKind::History,
            "Reading what changed",
            Some(session),
            move |host| {
                let (summary, plain) = match host.handle(crate::host::by_person(
                    0,
                    Command::ModelDiff {
                        session,
                        from: ModelAt::Version { version: from },
                        to: Some(ModelAt::Version { version: to }),
                    },
                )) {
                    Reply::Ok {
                        body: ResponseBody::ModelDiff { summary, plain, .. },
                        ..
                    } => (summary, plain),
                    Reply::Err { message, .. } => return Err(message),
                    _ => return Err("the host gave no changes".to_owned()),
                };
                // A history that no longer reaches back, as after a
                // restart, only loses the notes.
                let notes = History::read(host, session).map_or_else(
                    |_| Vec::new(),
                    |history| changes::notes_between(&history.entries, from_rev, to_rev),
                );
                Ok(Changed {
                    summary,
                    plain,
                    notes,
                })
            },
            move |workbench, read| {
                if let Some(state) = workbench.history_state(session) {
                    state.reading_changed = false;
                    state.changed = Some(((from, to), Arc::new(read)));
                }
            },
        );
    }

    /// History for the tab: each edit on the live model's line, newest
    /// first, under the version saved after it.
    #[must_use]
    pub fn history_view(&self, session: SessionId) -> Option<HistoryView> {
        let replica = self.replica(session)?;
        let mut view = HistoryView {
            title: "History",
            hint: "Every edit to the model, newest first, under the version saved after it. \
                   Read-only.",
            groups: Vec::new(),
            empty: None,
            note: None,
            // Outside manual mode the round card says it in plain words.
            changes: self
                .round_pair(session)
                .filter(|_| self.room.manual)
                .and_then(|(from, to)| {
                    let (read, changed) = replica.panels.history.changed.as_ref()?;
                    let Ok(changed) = &**changed else {
                        return None;
                    };
                    (*read == (from, to)).then(|| changes::raw_changes((from, to), changed))
                }),
        };
        let history = match replica.panels.history.history.as_ref().map(|(_, h)| &**h) {
            None => {
                view.note = Some(READING_HISTORY.to_owned());
                return Some(view);
            }
            Some(Err(why)) => {
                view.note = Some(format!("The history could not be read: {why}"));
                return Some(view);
            }
            Some(Ok(history)) => history,
        };
        let line = history.line();
        let list = self.versions_of(session);
        let mut saved: Vec<(usize, &catchlight_editor_protocol::VersionInfo)> = list
            .versions
            .iter()
            .filter_map(|v| Some((line.iter().position(|e| e.revisions.contains(&v.rev))?, v)))
            .collect();
        saved.sort_by_key(|(at, v)| (*at, v.version));
        let entry = |e: &EditHistoryEntry| HistoryEntry {
            revision: e.revision,
            revision_text: format!("r{}", e.revision),
            author: author_name(e.author.as_ref(), self.reviewer()),
            agent: matches!(e.author, Some(ReviewAuthor::Agent { .. })),
            note: e.note.clone().unwrap_or_else(|| "No note".to_owned()),
            noted: e.note.is_some(),
        };
        let group =
            |version: Option<u64>, heading: String, edits: &[&EditHistoryEntry]| HistoryGroup {
                version,
                heading,
                entries: edits.iter().rev().map(|e| entry(e)).collect(),
            };
        let mut next = 0;
        for (at, version) in saved {
            if at < next {
                continue;
            }
            view.groups.push(group(
                Some(version.version),
                version_name(version),
                &line[next..=at],
            ));
            next = at + 1;
        }
        if next < line.len() {
            view.groups
                .push(group(None, "Live, not saved yet".to_owned(), &line[next..]));
        }
        view.groups.reverse();
        view.empty = view.groups.is_empty().then_some(NO_EDITS);
        Some(view)
    }

    /// What changed in the round on the card, which is `round`.
    pub(crate) fn what_changed(&self, session: SessionId, round: u64) -> Option<WhatChanged> {
        let (from, to) = self.round_pair(session).filter(|(_, to)| *to == round)?;
        let state = &self.replica(session)?.panels.history;
        let read = state
            .changed
            .as_ref()
            .filter(|(pair, _)| *pair == (from, to))
            .map(|(_, read)| read.as_ref().as_ref().map_err(String::as_str));
        Some(changes::what_changed(
            from,
            read,
            state.all_changes == Some(round),
            self.reviewer(),
        ))
    }

    /// Lists every change of the round on the card, or the first few.
    pub fn show_all_changes(&mut self, session: SessionId, all: bool) {
        let round = self.round_pair(session).map(|(_, round)| round);
        if let Some(state) = self.history_state(session) {
            state.all_changes = if all { round } else { None };
            self.changes.bump();
        }
    }
}
