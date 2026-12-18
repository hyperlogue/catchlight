//! What an editor UI holds beside the editor host: the model being edited,
//! posed, with the edits in progress as scratch. It never changes the model;
//! the host does, and the caller hands each new model to
//! [`EditorView::replace_model`]. [`room`] holds the review room's rules,
//! which every Editor front end shows the same way.

pub mod clip_play;
mod draft;
pub mod room;
mod view;

pub use draft::{MeshDraftError, PartMeshDraft};
pub use view::{EditorView, TextureImage, recording_pairs};

// A native host shares a view between its UI and render threads.
const _: () = {
    const fn send<T: Send>() {}
    send::<EditorView>();
};
