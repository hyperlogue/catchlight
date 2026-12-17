//! What a session keeps with its model that is not part of it, its review,
//! its saved versions and its character job, as the model's files in its
//! Project. They are
//! held in memory until the session is kept in a Project, and saved with
//! the model from then on.

use std::io;
use std::sync::Arc;

use catchlight_project::{File, Files, MemoryStore, ProjectStore};

#[derive(Debug, Default)]
pub struct KeptFiles {
    files: Files,
    /// Where files that were not read when the Project opened are read from.
    store: Option<Arc<dyn ProjectStore>>,
    /// Whether they changed since they were last handed to the Project.
    changed: bool,
}

fn tuning_prefix() -> io::Result<String> {
    let key = catchlight_project::tuning::key().map_err(io::Error::other)?;
    Ok(catchlight_project::extension_prefix(&key))
}

impl KeptFiles {
    pub(crate) fn new(files: Files, store: Option<Arc<dyn ProjectStore>>) -> Self {
        Self {
            files,
            store,
            changed: false,
        }
    }

    pub(crate) const fn files(&self) -> &Files {
        &self.files
    }

    /// What files not held here are read from; an empty store when they
    /// all are.
    pub(crate) fn store(&self) -> Arc<dyn ProjectStore> {
        self.store
            .clone()
            .unwrap_or_else(|| Arc::new(MemoryStore::new()))
    }

    /// `files` came from these, read through [`Self::store`].
    pub(crate) fn replace(&mut self, files: Files) {
        if files != self.files {
            self.files = files;
            self.changed = true;
        }
    }

    /// Whether the tuning held here is the tuning in `other`.
    pub(crate) fn same_tuning(&self, other: &Files) -> io::Result<bool> {
        let prefix = tuning_prefix()?;
        let tuning = |files: &Files| {
            files
                .iter()
                .filter(|(name, _)| name.starts_with(&prefix))
                .map(|(name, file)| (name.to_owned(), file.clone()))
                .collect::<Vec<_>>()
        };
        Ok(tuning(&self.files) == tuning(other))
    }

    pub(crate) fn install_tuning(&mut self, incoming: &Files) -> io::Result<()> {
        let prefix = tuning_prefix()?;
        self.copy_tuning(incoming, &prefix, &prefix)
    }

    pub(crate) fn save_tuning(&mut self, version: u64) -> io::Result<()> {
        self.copy_tuning(
            &self.files.clone(),
            &tuning_prefix()?,
            &format!("versions/tuning/{version}/"),
        )
    }

    pub(crate) fn restore_tuning(&mut self, version: u64) -> io::Result<()> {
        self.copy_tuning(
            &self.files.clone(),
            &format!("versions/tuning/{version}/"),
            &tuning_prefix()?,
        )
    }

    /// These files with `version`'s tuning in place of the tuning now.
    pub(crate) fn with_version_tuning(&self, version: u64) -> io::Result<Files> {
        let mut kept = self.snapshot();
        kept.restore_tuning(version)?;
        Ok(kept.files)
    }

    // Copy references within the same Project without reading large rows.
    fn copy_tuning(&mut self, source: &Files, from: &str, to: &str) -> io::Result<()> {
        let mut files = self.files.clone();
        for name in self.files.names().filter(|name| name.starts_with(to)) {
            files.remove(name);
        }
        for (name, file) in source.iter() {
            if let Some(tail) = name.strip_prefix(from) {
                files
                    .insert_file(format!("{to}{tail}"), file.clone())
                    .map_err(io::Error::other)?;
            }
        }
        if files != self.files {
            self.files = files;
            self.changed = true;
        }
        Ok(())
    }

    /// The files as they are now, to read once the session is unlocked.
    pub(crate) fn snapshot(&self) -> Self {
        Self::new(self.files.clone(), self.store.clone())
    }

    /// Every file with its bytes, for a Project whose store has none of
    /// them.
    pub(crate) fn held(&self) -> io::Result<Files> {
        let mut held = self.files.clone();
        for (name, file) in self.files.iter() {
            if matches!(file, File::Stored { .. })
                && let Some(bytes) = self.read(name)?
            {
                held.put(name, bytes)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
            }
        }
        Ok(held)
    }

    /// Where the files not held here are read from from now on.
    pub(crate) fn read_from(&mut self, store: Option<Arc<dyn ProjectStore>>) {
        self.store = store;
    }

    /// Whether they changed since this was last asked.
    pub(crate) const fn take_changed(&mut self) -> bool {
        std::mem::replace(&mut self.changed, false)
    }

    /// `None` when there is no such file.
    pub(crate) fn read(&self, name: &str) -> io::Result<Option<Arc<[u8]>>> {
        let Some(file) = self.files.get(name) else {
            return Ok(None);
        };
        match (file, &self.store) {
            (File::Held(bytes), _) => Ok(Some(bytes.clone())),
            (File::Stored { .. }, Some(store)) => file
                .bytes(&**store)
                .map(Some)
                .map_err(|e| io::Error::other(format!("{name} in the project: {e}"))),
            (File::Stored { .. }, None) => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{name} is in a project that is not open to read"),
            )),
        }
    }

    /// `name` is of the editor's own making.
    pub(crate) fn write(&mut self, name: &str, bytes: impl Into<Arc<[u8]>>) -> io::Result<()> {
        self.files
            .put(name, bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        self.changed = true;
        Ok(())
    }

    /// Deleting a missing file is not an error.
    pub(crate) fn delete(&mut self, name: &str) {
        if self.files.remove(name).is_some() {
            self.changed = true;
        }
    }
}

/// What tests read and break of the files in a closed `.clp`.
#[cfg(all(test, not(target_arch = "wasm32")))]
#[expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]
pub mod on_disk {
    use std::path::Path;

    use catchlight_project::{Project, ProjectStore, Query, Revision};
    use catchlight_project_file::ClpFile;

    /// The files of each model, `<model>/<name>`, sorted.
    pub fn names(path: &Path) -> Vec<String> {
        let store = ClpFile::open_read_only(path).unwrap();
        let mut names: Vec<String> = store
            .read(&[Query::all("model.file")])
            .unwrap()
            .records
            .into_iter()
            .map(|record| record.key)
            .collect();
        names.sort();
        names
    }

    /// How many bytes the files of the first model under `prefix` hold.
    pub fn bytes_under(path: &Path, prefix: &str) -> u64 {
        let store = ClpFile::open_read_only(path).unwrap();
        let (_, contents) = Project::open(&store).unwrap();
        let held = contents.models.into_values().next().unwrap();
        held.files
            .iter()
            .filter(|(name, _)| name.starts_with(prefix))
            .map(|(_, file)| file.len())
            .sum()
    }

    pub fn revision(path: &Path) -> Revision {
        ClpFile::open_read_only(path)
            .unwrap()
            .read(&[])
            .unwrap()
            .revision
    }

    /// The bytes of `name` of the first model.
    pub fn read(path: &Path, name: &str) -> Vec<u8> {
        let store = ClpFile::open_read_only(path).unwrap();
        let (_, contents) = Project::open(&store).unwrap();
        let held = contents.models.into_values().next().unwrap();
        held.files
            .get(name)
            .unwrap()
            .bytes(&store)
            .unwrap()
            .to_vec()
    }

    /// Replaces `name` of the first model with `bytes`, as another program
    /// might; nothing may have the file open.
    pub fn replace(path: &Path, name: &str, bytes: &[u8]) {
        let store = ClpFile::open(path).unwrap();
        let (mut project, mut contents) = Project::open(&store).unwrap();
        let held = contents.models.values_mut().next().unwrap();
        held.files.put(name, bytes).unwrap();
        project.save(&store, &contents).unwrap();
    }
}
