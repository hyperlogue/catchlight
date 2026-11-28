//! `migrate <file>` — rewrite a model in an older format at the current one.

use std::path::Path;

use catchlight_core::formats::{clm, container};

use crate::{Error, file};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migrated {
    pub from: u16,
    /// Each also went to stderr as the file was read.
    pub warnings: usize,
}

impl std::fmt::Display for Migrated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.from == clm::FORMAT_VERSION {
            return write!(f, "already format {}", clm::FORMAT_VERSION);
        }
        write!(
            f,
            "format {} -> {}, {} warning{}",
            self.from,
            clm::FORMAT_VERSION,
            self.warnings,
            if self.warnings == 1 { "" } else { "s" }
        )
    }
}

/// A file already at the current format is left as it is, or copied byte
/// for byte to `out`. Texture bytes are never decoded. The migrated file is
/// read as a model before it is written, so one no reader would load is
/// refused rather than saved.
pub fn run(path: &Path, out: Option<&Path>) -> Result<Migrated, Error> {
    let bytes = std::fs::read(path).map_err(|e| Error::io(path, e))?;
    let from = container::read(&bytes, &clm::MAGIC)
        .map_err(|source| file::not_a_clm(path, &bytes, source.into()))?
        .version;
    let read = file::decode(&bytes, path)?;
    let migrated = Migrated {
        from,
        warnings: read.migration_warnings.len(),
    };
    if from == clm::FORMAT_VERSION {
        if let Some(out) = out {
            file::check_output_path(path, out)?;
            file::write(out, &bytes)?;
        }
        return Ok(migrated);
    }
    file::load(&read, path)?;
    let dest = out.unwrap_or(path);
    let encoded = file::encode(&read, dest)?;
    file::write(dest, &encoded)?;
    Ok(migrated)
}
