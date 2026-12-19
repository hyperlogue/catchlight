//! The review room's rules: what the person sees of an agent's rounds, its
//! review clips and its comments, worked out from what the editor host
//! keeps. Every Editor front end shows the room through these, so the
//! native window and the browser say the same thing in the same states.
//! Nothing here asks the host for anything; the caller reads it and passes
//! it in. Everything shown serializes, for front ends across a boundary.
//! [`clip_play`] plays a review clip on a view the same way everywhere.

pub mod changes;
pub mod checks;
pub mod clip_play;
pub mod clips;
pub mod connect;
pub mod places;
pub mod round;
pub mod rounds;
pub mod view;

use catchlight_editor_protocol::{
    Review, ReviewAuthor, ReviewClipInfo, ReviewComment, ReviewDelivery, ReviewThread, VersionInfo,
};
use serde::{Deserialize, Serialize};

/// The person at this Editor, as the host knows them: comments they write
/// carry it; without one, every comment from a person reads as theirs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewer {
    pub id: String,
    pub name: String,
}

/// What the room is worked out from, as the host last listed it.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    /// Oldest first.
    pub versions: &'a [VersionInfo],
    /// The version the person accepted.
    pub accepted: Option<u64>,
    pub review: &'a Review,
    /// The review clips, oldest first.
    pub clips: &'a [ReviewClipInfo],
    pub viewer: Option<&'a Viewer>,
    /// The labels the host gave versions it saved on its own before it
    /// marked them, for projects saved then.
    pub automatic_labels: &'a [&'a str],
}

impl<'a> Facts<'a> {
    #[must_use]
    pub fn version(&self, version: u64) -> Option<&VersionInfo> {
        self.versions.iter().find(|v| v.version == version)
    }

    /// The versions shown as rounds, oldest first: every saved version but
    /// those the host saved on its own ([`rounds::automatic`]).
    #[must_use]
    pub fn rounds(&self) -> Vec<&'a VersionInfo> {
        let versions: &'a [VersionInfo] = self.versions;
        versions
            .iter()
            .filter(|v| !rounds::automatic(v, self))
            .collect()
    }

    /// The newest round an agent saved: the one the round card shows. Once
    /// any round has review clips, only one with clips of its own counts,
    /// so the takes an agent saves to offer as options, or a fix it saves
    /// before replaying its clips, leave the card on the round it presented.
    #[must_use]
    pub fn round_card_version(&self) -> Option<&'a VersionInfo> {
        self.presented_before(None)
    }

    /// As [`Self::round_card_version`], among the versions older than
    /// `version` when given.
    #[must_use]
    pub fn presented_before(&self, version: Option<u64>) -> Option<&'a VersionInfo> {
        let by_agent: Vec<&'a VersionInfo> = self
            .rounds()
            .into_iter()
            .filter(|v| version.is_none_or(|newer| v.version < newer))
            .filter(|v| matches!(v.author, ReviewAuthor::Agent { .. }))
            .collect();
        let with_clips =
            |v: &&&'a VersionInfo| self.clips.iter().any(|c| c.version == Some(v.version));
        by_agent
            .iter()
            .rev()
            .find(with_clips)
            .or_else(|| by_agent.last())
            .copied()
    }

    #[must_use]
    pub fn clip(&self, clip: u64) -> Option<&ReviewClipInfo> {
        self.clips.iter().find(|c| c.clip == clip)
    }

    /// `version`'s name, as in "v3 · tidier hair", or "v3" for one the
    /// list no longer has.
    #[must_use]
    pub fn named(&self, version: u64) -> String {
        self.version(version)
            .map_or_else(|| format!("v{version}"), version_name)
    }
}

/// "v3 · label", or "v3" without a label.
#[must_use]
pub fn version_name(version: &VersionInfo) -> String {
    version.label.as_ref().map_or_else(
        || format!("v{}", version.version),
        |label| format!("v{} · {label}", version.version),
    )
}

/// Whether `author` is the person at this Editor.
#[must_use]
pub fn is_viewer(author: &ReviewAuthor, viewer: Option<&Viewer>) -> bool {
    match author {
        ReviewAuthor::Human { id, .. } => id.as_deref() == viewer.map(|r| r.id.as_str()),
        ReviewAuthor::Agent { .. } => false,
    }
}

/// A person's comment still held back from the agent.
#[must_use]
pub fn is_unsent(comment: &ReviewComment) -> bool {
    matches!(comment.author, ReviewAuthor::Human { .. })
        && comment.delivery == ReviewDelivery::Unsent
}

/// The agent's word is the thread's last.
#[must_use]
pub fn agent_spoke_last(thread: &ReviewThread) -> bool {
    thread
        .comments
        .last()
        .is_some_and(|c| matches!(c.author, ReviewAuthor::Agent { .. }))
}

/// "1 clip", "3 clips".
#[must_use]
pub fn plural(count: usize, one: &str) -> String {
    if count == 1 {
        format!("{count} {one}")
    } else {
        format!("{count} {one}s")
    }
}

/// As in "4.00 s".
#[must_use]
pub fn seconds(s: f32) -> String {
    format!("{s:.2} s")
}

/// As in "1.20–1.80 s".
#[must_use]
pub fn span_text(from: f32, to: f32) -> String {
    format!("{from:.2}–{to:.2} s")
}

/// `text` cut to `chars`, with an ellipsis when cut.
#[must_use]
pub fn cut(text: &str, chars: usize) -> String {
    let mut out: String = text.chars().take(chars).collect();
    if text.chars().count() > chars {
        out.push('…');
    }
    out
}

/// An author as the round card names them: an agent by its name, a person
/// by theirs, else as "you".
#[must_use]
pub fn name_of(author: &ReviewAuthor, viewer: Option<&Viewer>) -> String {
    match author {
        ReviewAuthor::Agent { name, .. } => name.clone(),
        ReviewAuthor::Human { name, .. } => name
            .clone()
            .or_else(|| viewer.map(|r| r.name.clone()))
            .unwrap_or_else(|| "you".to_owned()),
    }
}
