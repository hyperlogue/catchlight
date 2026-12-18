//! A character's brief: what the person hands the agent that builds it.

use serde::{Deserialize, Serialize};

use crate::ClipUse;

/// What a character is for, as its brief says.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum CharacterUse {
    Streaming,
    Game,
    Video,
    /// Something else, which the brief's words say.
    Other,
}

impl CharacterUse {
    pub const ALL: [Self; 4] = [Self::Streaming, Self::Game, Self::Video, Self::Other];

    /// The use clip that shows the character at it; none for `Other`.
    #[must_use]
    pub const fn clip_use(self) -> Option<ClipUse> {
        match self {
            Self::Streaming => Some(ClipUse::Streaming),
            Self::Game => Some(ClipUse::Game),
            Self::Video => Some(ClipUse::Video),
            Self::Other => None,
        }
    }

    /// The name it is asked for by.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Streaming => "streaming",
            Self::Game => "game",
            Self::Video => "video",
            Self::Other => "other",
        }
    }
}

/// The art a brief hands over: a version of the character job's drawing,
/// or one of its layer sets.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct BriefArt {
    /// `drawing`, or `layers/` for a layer set.
    pub key: String,
    /// The drawing's version, or the layer set.
    pub version: u32,
}

/// A session's brief, as [`crate::Command::BriefGet`] reads it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct BriefInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art: Option<BriefArt>,
    /// The file or folder the art was given as, while the job keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art_name: Option<String>,
    /// A few words, such as "shy, lively hair".
    pub words: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<CharacterUse>,
    /// The most paid image requests the character's job may make, all its
    /// runs together; 0 allows none.
    pub budget: u32,
    /// The paid requests the job has made.
    pub spent: u32,
    /// When it last changed, in milliseconds since the Unix epoch.
    pub changed: u64,
}

impl BriefInfo {
    /// The longest words a brief keeps, in bytes.
    pub const MAX_WORDS: usize = 2000;

    /// The paid requests the budget still allows.
    #[must_use]
    pub const fn left(&self) -> u32 {
        self.budget.saturating_sub(self.spent)
    }
}
