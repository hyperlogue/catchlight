//! `project <command>` — a `.clp` Project file: make one from a model,
//! export its model, check it, and delete what nothing in it names.

use std::fmt;
use std::path::{Path, PathBuf};

use catchlight_project::{Checked, Contents, Project};
use catchlight_project_sqlite::ClpFile;

use crate::{Error, file};

fn failed(path: &Path) -> impl Fn(catchlight_project::ProjectError) -> Error + '_ {
    move |source| Error::Project {
        path: path.to_path_buf(),
        source,
    }
}

/// To read: a Project open in an editor can still be exported and checked.
fn read(path: &Path) -> Result<ClpFile, Error> {
    ClpFile::open_read_only(path).map_err(|e| failed(path)(e.into()))
}

/// Makes `out`, which must not exist, a Project holding the models at
/// `models`, each named after its file. Texture bytes are kept as they are.
pub fn create(models: &[PathBuf], out: &Path) -> Result<Checked, Error> {
    let mut contents = Contents::default();
    for path in models {
        let name = path.file_stem().map_or_else(
            || "model".to_string(),
            |stem| stem.to_string_lossy().into_owned(),
        );
        contents.add(name, file::load_model(path)?);
    }
    let made = ClpFile::create(out).map_err(|e| failed(out)(e.into()))?;
    let written = Project::create(&made, &contents)
        .and_then(|_| catchlight_project::check(&made))
        .map_err(failed(out));
    if written.is_err() {
        drop(made);
        // Only what this call made: `create` refused a path that was taken.
        let _ = std::fs::remove_file(out);
    }
    written
}

/// Writes one of the Project's models to `out` as a `.clm`, which holds
/// nothing of the Project but that model. `model` is its Id or its name,
/// and may be left out when the Project holds one model.
pub fn export(project: &Path, model: Option<&str>, out: &Path) -> Result<(), Error> {
    file::check_output_path(project, out)?;
    let (_, contents) = Project::open(&read(project)?).map_err(failed(project))?;
    let wanted: Vec<_> = contents
        .models
        .iter()
        .filter(|(id, held)| model.is_none_or(|m| m == id.as_str() || m == held.name))
        .collect();
    let [(_, held)] = wanted.as_slice() else {
        return Err(Error::ProjectModel {
            path: project.to_path_buf(),
            asked: model.map(str::to_string),
            held: contents
                .models
                .iter()
                .map(|(id, held)| format!("{id} ({})", held.name))
                .collect::<Vec<_>>()
                .join(", "),
        });
    };
    file::write_model(&held.model, out)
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
            models,
            records,
            record_bytes,
            blobs,
            blob_bytes,
            unnamed,
            problems,
        } = &self.checked;
        writeln!(f, "revision {revision}")?;
        for (id, name) in models {
            writeln!(f, "model {id}: {name}")?;
        }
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
    let opened = read(project)?;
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
    let opened = ClpFile::open(project).map_err(|e| failed(project)(e.into()))?;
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
