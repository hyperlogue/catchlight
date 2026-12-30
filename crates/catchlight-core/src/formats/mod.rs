//! catchlight's on-disk model format.
//!
//! Prefer a `#[serde(default)]` field (never `deny_unknown_fields`), then a
//! new section, over a [`clm::FORMAT_VERSION`] bump: the reader refuses every
//! version but its own and the one before it, which it migrates in memory. A
//! bump must ship that migration in the same release, and report what it
//! changes in [`clm::ClmFile::migration_warnings`]; `catchlight-cli migrate`
//! rewrites a file at the current version.

pub mod clm;
pub mod container;
