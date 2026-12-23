//! catchlight's on-disk model format.
//!
//! Prefer a `#[serde(default)]` field (never `deny_unknown_fields`), then a
//! new section, over a [`clm::FORMAT_VERSION`] bump: the reader refuses every
//! version but its own and the two before it, which it migrates in memory,
//! reporting what that changed in [`clm::ClmFile::migration_warnings`]. A bump
//! must ship that migration in the same release; `catchlight-cli migrate`
//! rewrites a file at the current version.

pub mod clm;
pub mod container;
