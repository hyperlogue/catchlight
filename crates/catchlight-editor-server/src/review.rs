//! A session's review threads and clips. Kept with the model, never in it: no
//! revision, no history entry, nothing in the model file. Each change is
//! written through to the session's files, which its Project saves.

mod clips;
mod commands;
mod document;
mod images;
mod make;
#[cfg(not(target_arch = "wasm32"))]
mod nudge;
mod state;
#[cfg(test)]
mod tests;

#[cfg(not(target_arch = "wasm32"))]
pub use clips::Wav;
pub use clips::lanes_of;
pub use document::ReviewKeeping;
pub use images::MAX_COMMENT_IMAGES;
pub use state::{ReviewState, author_of};
