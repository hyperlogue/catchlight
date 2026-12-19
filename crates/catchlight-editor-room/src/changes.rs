//! Who changed the model, and why: a round card says what changed between
//! its version and the round before, from the versions' diff and the notes
//! of the edits between them.

use catchlight_editor_protocol::{EditHistoryEntry, ReviewAuthor, VersionInfo};
use serde::Serialize;

use super::{Facts, Viewer};

/// The model's changes a round card lists before "Show all".
pub const FIRST_CHANGES: usize = 5;

pub const READING_CHANGES: &str = "Reading what changed…";

/// "Show all" or "Show fewer" under a round's changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MoreButton {
    pub label: String,
    /// What pressing it asks for: every change, or the first few.
    pub all: bool,
}

/// What changed in a round, on its card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WhatChanged {
    /// As in "What changed since v5".
    pub heading: String,
    /// The notes of the edits between the two versions, oldest first, as
    /// in "Claude: fit hair sway".
    pub notes: Vec<String>,
    /// The model's changes: the first few until "Show all".
    pub lines: Vec<String>,
    pub more: Option<MoreButton>,
    /// Said while reading, when nothing changed, or when the changes
    /// could not be read.
    pub note: Option<String>,
}

/// What changed between two versions, as read from the host.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Changed {
    /// For the agent: items by name, with their values.
    pub summary: Vec<String>,
    /// For the person: a line per part or control, in plain words.
    pub plain: Vec<String>,
    /// The edits' authors and notes, oldest first.
    pub notes: Vec<(Option<ReviewAuthor>, String)>,
}

/// An author as History and the round card name them.
#[must_use]
pub fn author_name(author: Option<&ReviewAuthor>, viewer: Option<&Viewer>) -> String {
    match author {
        Some(ReviewAuthor::Agent { name, .. }) => name.clone(),
        Some(ReviewAuthor::Human { name, .. }) => name
            .clone()
            .or_else(|| viewer.map(|r| r.name.clone()))
            .unwrap_or_else(|| "You".to_owned()),
        None => "Unknown author".to_owned(),
    }
}

/// The round's version and the one its changes are counted from: the
/// previous round's, else the previous saved version; versions the host
/// saved on its own are no rounds.
#[must_use]
pub fn round_pair(facts: &Facts<'_>) -> Option<(u64, u64)> {
    pair_of(&facts.rounds())
}

fn pair_of(rounds: &[&VersionInfo]) -> Option<(u64, u64)> {
    let round = rounds
        .iter()
        .rev()
        .find(|v| matches!(v.author, ReviewAuthor::Agent { .. }))?;
    let older = || rounds.iter().rev().filter(|v| v.version < round.version);
    let previous = older()
        .find(|v| matches!(v.author, ReviewAuthor::Agent { .. }))
        .or_else(|| older().next())?;
    Some((previous.version, round.version))
}

fn entry(entries: &[EditHistoryEntry], revision: u64) -> Option<&EditHistoryEntry> {
    entries.iter().find(|e| e.revision == revision)
}

/// The edits after the model at revision `from` up to the one at revision
/// `to`, oldest first; `None` when `to` does not lead back to `from`.
#[must_use]
pub fn between(entries: &[EditHistoryEntry], from: u64, to: u64) -> Option<Vec<&EditHistoryEntry>> {
    let mut edits = Vec::new();
    let mut at = entries.iter().find(|e| e.revisions.contains(&to));
    while let Some(edit) = at {
        if edit.revisions.contains(&from) {
            edits.reverse();
            return Some(edits);
        }
        edits.push(edit);
        at = edit.parent.and_then(|parent| entry(entries, parent));
    }
    None
}

/// The notes of the edits between revisions `from` and `to`; none when the
/// history no longer reaches back, as after a restart.
#[must_use]
pub fn notes_between(
    entries: &[EditHistoryEntry],
    from: u64,
    to: u64,
) -> Vec<(Option<ReviewAuthor>, String)> {
    between(entries, from, to).map_or_else(Vec::new, |edits| {
        edits
            .into_iter()
            .filter_map(|e| Some((e.author.clone(), e.note.clone()?)))
            .collect()
    })
}

/// The notes as the card lists them: one line per author and note, with
/// how many edits it covers.
#[must_use]
pub fn note_lines(
    notes: &[(Option<ReviewAuthor>, String)],
    viewer: Option<&Viewer>,
) -> Vec<String> {
    let mut lines: Vec<(String, usize)> = Vec::new();
    for (author, note) in notes {
        let line = match author {
            Some(_) => format!("{}: {note}", author_name(author.as_ref(), viewer)),
            None => note.clone(),
        };
        match lines.iter_mut().find(|(seen, _)| *seen == line) {
            Some((_, count)) => *count += 1,
            None => lines.push((line, 1)),
        }
    }
    lines
        .into_iter()
        .map(|(line, count)| {
            if count > 1 {
                format!("{line} ({count} edits)")
            } else {
                line
            }
        })
        .collect()
}

/// What changed since `from`, as `read` left it: `None` while reading, or
/// why it could not be read. `all` lists every change.
#[must_use]
pub fn what_changed(
    from: u64,
    read: Option<Result<&Changed, &str>>,
    all: bool,
    viewer: Option<&Viewer>,
) -> WhatChanged {
    let mut view = WhatChanged {
        heading: format!("What changed since v{from}"),
        notes: Vec::new(),
        lines: Vec::new(),
        more: None,
        note: None,
    };
    match read {
        None => view.note = Some(READING_CHANGES.to_owned()),
        Some(Err(why)) => view.note = Some(format!("What changed could not be read: {why}")),
        Some(Ok(changed)) => {
            view.notes = note_lines(&changed.notes, viewer);
            let count = changed.plain.len();
            view.lines = changed
                .plain
                .iter()
                .take(if all { count } else { FIRST_CHANGES })
                .cloned()
                .collect();
            if count > FIRST_CHANGES {
                view.more = Some(if all {
                    MoreButton {
                        label: "Show fewer".to_owned(),
                        all: false,
                    }
                } else {
                    MoreButton {
                        label: format!("Show all {count}"),
                        all: true,
                    }
                });
            }
            if count == 0 {
                view.note = Some("The model is the same as before.".to_owned());
            }
        }
    }
    view
}

/// The round card's changes item by item, as the agent reads them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RawChanges {
    /// As in "v7: every change since v2".
    pub heading: String,
    pub lines: Vec<String>,
}

/// The round's changes for the agent's sake, once read for `pair`.
#[must_use]
pub fn raw_changes(pair: (u64, u64), changed: &Changed) -> RawChanges {
    let (from, to) = pair;
    RawChanges {
        heading: format!("v{to}: every change since v{from}"),
        lines: changed.summary.clone(),
    }
}
