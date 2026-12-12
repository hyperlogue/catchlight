//! A session's review threads. Kept with the model, never in it: no
//! revision, no history entry, nothing in the model file. Each change is
//! written through to the session's files, which its Project saves.

mod commands;
mod document;
mod images;
mod state;
#[cfg(test)]
mod tests;

pub use document::ReviewKeeping;
pub use images::MAX_COMMENT_IMAGES;
pub use state::{ReviewState, author_of};
