//! `diff a.clm b.clm` — what changed between two model files, by Id, as
//! [`catchlight_diff`] compares them.

use std::path::Path;

use catchlight_core::formats::clm::ClmFile;

pub use catchlight_diff::UNRENDERED;

use crate::{Error, file};

/// Empty exactly when `a == b`.
#[must_use]
pub fn diff(a: &ClmFile, b: &ClmFile) -> Vec<String> {
    catchlight_diff::files(a, b).lines()
}

pub fn run(a: &Path, b: &Path) -> Result<Vec<String>, Error> {
    let left = file::read(a)?;
    let right = file::read(b)?;
    Ok(diff(&left, &right))
}
