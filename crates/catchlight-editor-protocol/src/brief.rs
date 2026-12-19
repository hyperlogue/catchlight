//! A character's brief: what the person hands the agent that builds it.

use serde::{Deserialize, Serialize};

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
    /// When it last changed, in milliseconds since the Unix epoch.
    pub changed: u64,
}

impl BriefInfo {
    /// The longest words a brief keeps, in bytes.
    pub const MAX_WORDS: usize = 2000;
}
