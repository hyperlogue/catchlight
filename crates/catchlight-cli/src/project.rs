//! `project <command>` — a `.clp` Project file: make one from a model,
//! export its model, check it, and delete what nothing in it names.

use std::fmt;
use std::path::Path;

use catchlight_project::{Checked, Project};
use catchlight_project_sqlite::ClpFile;

use crate::{Error, file};

fn failed(path: &Path) -> impl Fn(catchlight_project::ProjectError) -> Error + '_ {
    move |source| Error::Project {
        path: path.to_path_buf(),
        source,
    }
}

fn open(path: &Path) -> Result<ClpFile, Error> {
    ClpFile::open(path).map_err(|e| failed(path)(e.into()))
}

/// Makes `out`, which must not exist, the Project of the model at `model`.
/// Texture bytes are kept as they are.
pub fn create(model: &Path, out: &Path) -> Result<Checked, Error> {
    let loaded = file::load_model(model)?;
    let made = ClpFile::create(out).map_err(|e| failed(out)(e.into()))?;
    let written = Project::create(&made, &loaded)
        .and_then(|_| catchlight_project::check(&made))
        .map_err(failed(out));
    if written.is_err() {
        drop(made);
        // Only what this call made: `create` refused a path that was taken.
        let _ = std::fs::remove_file(out);
    }
    written
}

/// Writes the Project's model to `out` as a `.clm`, which holds nothing of
/// the Project but the model.
pub fn export(project: &Path, out: &Path) -> Result<(), Error> {
    let (_, model) = Project::open(&open(project)?).map_err(failed(project))?;
    file::write_model(&model, out)
}

#[derive(Debug)]
pub struct Report {
    pub checked: Checked,
    /// What SQLite finds wrong with the file itself.
    pub file: Vec<String>,
}

impl Report {
    #[must_use]
    pub const fn sound(&self) -> bool {
        self.file.is_empty() && self.checked.problems.is_empty()
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Checked {
            revision,
            records,
            record_bytes,
            blobs,
            blob_bytes,
            unnamed,
            problems,
        } = &self.checked;
        writeln!(f, "revision {revision}")?;
        writeln!(f, "{records} records, {record_bytes} bytes")?;
        writeln!(f, "{blobs} blobs, {blob_bytes} bytes")?;
        let unnamed_bytes: u64 = unnamed.iter().map(|blob| blob.len).sum();
        write!(
            f,
            "{} blobs nothing names, {unnamed_bytes} bytes",
            unnamed.len()
        )?;
        for problem in self.file.iter().chain(problems) {
            write!(f, "\nproblem: {problem}")?;
        }
        Ok(())
    }
}

/// Reads everything: every blob is hashed and the model is loaded.
pub fn check(project: &Path) -> Result<Report, Error> {
    let opened = open(project)?;
    Ok(Report {
        file: opened.integrity().map_err(|e| failed(project)(e.into()))?,
        checked: catchlight_project::check(&opened).map_err(failed(project))?,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Collected {
    pub blobs: usize,
    pub bytes: u64,
    pub file_before: u64,
    pub file_after: u64,
}

impl fmt::Display for Collected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "deleted {} blobs, {} bytes; the file went from {} to {} bytes",
            self.blobs, self.bytes, self.file_before, self.file_after
        )
    }
}

/// Deletes the blobs nothing names and gives their room back to the file
/// system.
pub fn gc(project: &Path) -> Result<Collected, Error> {
    let size = || {
        std::fs::metadata(project)
            .map(|meta| meta.len())
            .map_err(|e| Error::io(project, e))
    };
    let file_before = size()?;
    let opened = open(project)?;
    let unnamed = catchlight_project::collect_garbage(&opened).map_err(failed(project))?;
    opened.compact().map_err(|e| failed(project)(e.into()))?;
    drop(opened);
    Ok(Collected {
        blobs: unnamed.len(),
        bytes: unnamed.iter().map(|blob| blob.len).sum(),
        file_before,
        file_after: size()?,
    })
}
