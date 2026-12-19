//! The clip list in the left panel: the review clips in a section for each
//! version they were written for, newest first, then the model's own
//! animations. The newest version's section is open and the others folded
//! until the person opens them; a search for clip names opens every section
//! with a match and shows only the matches.

use std::collections::HashMap;

use catchlight_editor_protocol::SessionId;

use super::clips::{ClipItem, ClipRef};
use super::pose::matches;
use crate::workbench::Workbench;

/// Which section of the clip list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShelfKey {
    /// The clips written for a version, or for none.
    Version(Option<u64>),
    Animations,
}

/// The clip list's search and the sections the person folded or opened,
/// on a session.
#[derive(Debug, Default)]
pub struct State {
    pub(crate) search: String,
    pub(crate) folds: HashMap<ShelfKey, bool>,
}

/// One section of the clip list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfSection {
    pub key: ShelfKey,
    /// As in "v7 · tidier hair", "No version" or "The model's animations".
    pub heading: String,
    pub open: bool,
    /// While searching, sections open on their matches and do not fold.
    pub folds: bool,
    /// The clips it holds, or matches while searching; said beside a
    /// folded heading.
    pub count: usize,
    /// Shown while open.
    pub clips: Vec<ClipItem>,
    pub fold_title: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipShelf {
    pub search: String,
    pub search_placeholder: &'static str,
    pub sections: Vec<ShelfSection>,
    /// Said while the round has no clip and the model no animation.
    pub empty: Option<&'static str>,
    /// Said while a search matches no clip.
    pub no_match: Option<String>,
}

pub const CLIP_SEARCH: &str = "Search clips";

impl Workbench {
    /// The clip list as the left panel shows it.
    #[must_use]
    pub fn clip_shelf(&self, session: SessionId) -> Option<ClipShelf> {
        let list = self.clip_list(session)?;
        let state = &self.replica(session)?.panels.shelf;
        let search = state.search.trim();
        let searching = !search.is_empty();
        let mut groups: Vec<(ShelfKey, String, Vec<ClipItem>)> = list
            .groups
            .into_iter()
            .map(|g| (ShelfKey::Version(g.version), g.heading, g.clips))
            .collect();
        if !list.animations.is_empty() {
            groups.push((
                ShelfKey::Animations,
                "The model's animations".to_owned(),
                list.animations,
            ));
        }
        let newest = groups
            .iter()
            .find(|(key, ..)| matches!(key, ShelfKey::Version(Some(_))))
            .or_else(|| groups.first())
            .map(|(key, ..)| *key);
        let mut found = 0;
        let mut sections = Vec::new();
        for (key, heading, clips) in groups {
            if searching {
                let clips: Vec<ClipItem> = clips
                    .into_iter()
                    .filter(|clip| matches(&clip.title, search))
                    .collect();
                if clips.is_empty() {
                    continue;
                }
                found += clips.len();
                sections.push(ShelfSection {
                    key,
                    heading,
                    open: true,
                    folds: false,
                    count: clips.len(),
                    clips,
                    fold_title: "",
                });
                continue;
            }
            let open = state
                .folds
                .get(&key)
                .copied()
                .unwrap_or_else(|| Some(key) == newest);
            sections.push(ShelfSection {
                key,
                heading,
                open,
                folds: true,
                count: clips.len(),
                clips: if open { clips } else { Vec::new() },
                fold_title: if open {
                    "Fold this section"
                } else {
                    "Show this section's clips"
                },
            });
        }
        Some(ClipShelf {
            search: state.search.clone(),
            search_placeholder: CLIP_SEARCH,
            sections,
            empty: list.empty,
            no_match: (searching && found == 0 && list.empty.is_none())
                .then(|| format!("No clip matches “{search}”.")),
        })
    }

    /// Filters the clip list by `search`.
    pub fn set_clip_search(&mut self, session: SessionId, search: &str) {
        if let Some(replica) = self.replica_mut(session)
            && replica.panels.shelf.search != search
        {
            search.clone_into(&mut replica.panels_mut().shelf.search);
            self.changes.bump();
        }
    }

    /// Opens or folds a section of the clip list.
    pub fn fold_clip_section(&mut self, session: SessionId, key: ShelfKey, open: bool) {
        if let Some(replica) = self.replica_mut(session) {
            replica.panels_mut().shelf.folds.insert(key, open);
            self.changes.bump();
        }
    }

    /// Holds `clip` and plays it from its start; the clip held already
    /// plays or pauses. The list's click.
    pub fn pick_clip(&mut self, session: SessionId, clip: ClipRef) -> Result<(), crate::Refusal> {
        let holding = self
            .replica(session)
            .and_then(|r| r.panels.timeline.held.as_ref())
            .is_some_and(|held| held.clip == clip);
        if holding {
            return self.toggle_clip_play(session);
        }
        self.hold_clip(session, clip)?;
        self.play_clip(session)
    }
}
