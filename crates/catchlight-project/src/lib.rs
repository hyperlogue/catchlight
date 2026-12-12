//! The catchlight authoring Project, and the storage interface behind it.
//!
//! A Project is kept in a [`ProjectStore`]: a `.clp` file on a desktop, a
//! browser database in a tab, whatever an embedder supplies elsewhere. Only
//! storage crosses that interface; what the records mean is decided here.

pub mod conformance;
mod memory;
mod store;

pub use memory::MemoryStore;
pub use store::{
    BadBlobHash, BlobHash, BlobStat, Change, ProjectStore, Query, Record, Revision, Select,
    Snapshot, StoreError, clamp_range,
};
