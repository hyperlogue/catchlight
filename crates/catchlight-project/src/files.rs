//! Named bytes kept with a model that are not part of it, such as what an
//! editor keeps of the model's review and versions.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::project::ProjectError;
use crate::store::{BlobHash, ProjectStore, StoreError};

/// A file's bytes, or where its store holds them when they were not
/// needed to open the Project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum File {
    Held(Arc<[u8]>),
    Stored { hash: BlobHash, len: u64 },
}

impl File {
    #[must_use]
    pub fn len(&self) -> u64 {
        match self {
            Self::Held(bytes) => bytes.len() as u64,
            Self::Stored { len, .. } => *len,
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The bytes, read from `store` when they are not held.
    pub fn bytes(&self, store: &dyn ProjectStore) -> Result<Arc<[u8]>, StoreError> {
        match self {
            Self::Held(bytes) => Ok(Arc::clone(bytes)),
            Self::Stored { hash, .. } => {
                let bytes = store.get_blob(*hash, None)?;
                if BlobHash::of(&bytes) != *hash {
                    return Err(StoreError::HashMismatch(*hash));
                }
                Ok(bytes.into())
            }
        }
    }
}

/// Stamps are never reissued, so two `Files` with one stamp hold the same.
static NEXT_STAMP: AtomicU64 = AtomicU64::new(1);

/// A model's files, by name. Cloning is cheap: a change copies the map
/// only while a clone shares it.
#[derive(Debug, Clone, Default)]
pub struct Files {
    held: Arc<BTreeMap<String, File>>,
    /// Zero only while empty and never changed.
    stamp: u64,
}

impl PartialEq for Files {
    fn eq(&self, other: &Self) -> bool {
        self.stamp == other.stamp || self.held == other.held
    }
}

impl Eq for Files {}

/// `/`-separated segments, none empty, `.` or `..`.
fn check_name(name: &str) -> Result<(), ProjectError> {
    let fits = !name.is_empty()
        && name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..");
    if fits {
        Ok(())
    } else {
        Err(ProjectError::BadFileName(name.to_string()))
    }
}

impl Files {
    pub(crate) fn from_map(held: BTreeMap<String, File>) -> Self {
        let mut files = Self {
            held: Arc::new(held),
            stamp: 0,
        };
        files.touch();
        files
    }

    fn touch(&mut self) {
        self.stamp = NEXT_STAMP.fetch_add(1, Ordering::Relaxed);
    }

    /// Changes with every change to these files, and is the same for
    /// clones of them.
    #[must_use]
    pub const fn stamp(&self) -> u64 {
        self.stamp
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<&File> {
        self.held.get(name)
    }

    pub fn put(
        &mut self,
        name: impl Into<String>,
        bytes: impl Into<Arc<[u8]>>,
    ) -> Result<(), ProjectError> {
        self.insert_file(name.into(), File::Held(bytes.into()))
    }

    pub(crate) fn remove_prefix(&mut self, prefix: &str) {
        if self.held.keys().any(|key| key.starts_with(prefix)) {
            Arc::make_mut(&mut self.held).retain(|name, _| !name.starts_with(prefix));
            self.touch();
        }
    }

    /// A stored file must belong to the same store.
    pub fn insert_file(&mut self, name: String, file: File) -> Result<(), ProjectError> {
        check_name(&name)?;
        Arc::make_mut(&mut self.held).insert(name, file);
        self.touch();
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> Option<File> {
        if !self.held.contains_key(name) {
            return None;
        }
        let removed = Arc::make_mut(&mut self.held).remove(name);
        self.touch();
        removed
    }

    /// Sorted.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.held.keys().map(String::as_str)
    }

    /// Sorted by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &File)> {
        self.held.iter().map(|(name, file)| (name.as_str(), file))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.held.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}
