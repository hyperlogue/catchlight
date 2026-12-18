//! The catchlight authoring Project, and the storage interface behind it.
//!
//! A Project is kept in a [`ProjectStore`]: a `.clp` file on a desktop, a
//! browser database in a tab, whatever an embedder supplies elsewhere. Only
//! storage crosses that interface; what the records mean is decided here.

#[cfg(not(target_arch = "wasm32"))]
mod autosave;
pub mod conformance;
mod extension;
mod files;
mod maintain;
mod memory;
mod project;
mod records;
mod store;
pub mod tuning;

#[cfg(not(target_arch = "wasm32"))]
pub use autosave::{Autosave, SaveState, Timing};
pub use extension::{ExtensionInfo, ProjectExtension, prefix as extension_prefix};
pub use files::{File, Files};
pub use maintain::{Checked, check, collect_garbage};
pub use memory::MemoryStore;
pub use project::{
    Casts, Contents, Opening, Project, ProjectError, ProjectModel, SavePlan, Saved, SavedCast,
};
pub use records::{FORMAT, ModelId};
pub use store::{
    BadBlobHash, BlobHash, BlobStat, Change, ProjectStore, Query, Record, Revision, Select,
    Snapshot, StoreError, clamp_range, copy,
};
