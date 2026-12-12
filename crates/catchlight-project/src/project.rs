use std::collections::HashMap;
use std::sync::Arc;

use catchlight_core::{LoadError, Model, ModelError};

use crate::records::{self, Blobs, FORMAT, Records, TextureHashes};
use crate::store::{BlobHash, Change, ProjectStore, Query, Record, Revision, Snapshot, StoreError};

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the model cannot be written: {0}")]
    Model(#[from] ModelError),
    #[error("the project's model does not load: {0}")]
    Load(#[from] LoadError),
    #[error("a record could not be encoded: {0}")]
    Encode(String),
    #[error("record {key:?} of {collection} does not read: {why}")]
    BadRecord {
        collection: String,
        key: String,
        why: String,
    },
    #[error("the project has no record {key:?} of {collection}")]
    MissingRecord { collection: String, key: String },
    #[error("the thread that saves this project has stopped")]
    SavingStopped,
    #[error("there is no project here")]
    NoProject,
    #[error("there is a project here already")]
    AlreadyAProject,
    #[error("the project is in format {found}; this catchlight reads up to {FORMAT}")]
    NewerFormat { found: u32 },
    #[error("the project is in format {found}, older than {FORMAT}; open and save it first")]
    OlderFormat { found: u32 },
}

/// An open Project: what its store holds, so a save sends only what
/// changed. It does no I/O of its own: [`plan`](Self::plan) says what a
/// save must write and [`saved`](Self::saved) is told when it has been,
/// which is all a store reached asynchronously needs. [`save`](Self::save)
/// does both against a store at hand.
#[derive(Debug)]
pub struct Project {
    revision: Revision,
    committed: Records,
    textures: TextureHashes,
}

/// What one save writes. Its blobs go first, the changes after in one
/// commit at `expected`.
#[derive(Debug)]
pub struct SavePlan {
    pub expected: Revision,
    pub blobs: Vec<(BlobHash, Arc<[u8]>)>,
    pub changes: Vec<Change>,
    after: Records,
}

impl SavePlan {
    /// The bytes of the records this plan puts.
    #[must_use]
    pub fn record_bytes(&self) -> usize {
        self.changes
            .iter()
            .map(|change| match change {
                Change::Put(record) => record.value.len(),
                Change::Delete { .. } => 0,
            })
            .sum()
    }
}

/// What a save wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Saved {
    pub revision: Revision,
    pub records: usize,
    pub record_bytes: usize,
    /// Blobs the store did not have yet.
    pub blobs: usize,
    pub blob_bytes: usize,
}

/// A Project being opened: its records are read, its blobs not yet.
#[derive(Debug)]
pub struct Opening {
    format: u32,
    revision: Revision,
    records: Records,
    blobs: Vec<BlobHash>,
}

impl Opening {
    /// What to [`read`](ProjectStore::read) to open a Project.
    #[must_use]
    pub fn queries() -> Vec<Query> {
        records::queries()
    }

    /// From the answer to [`queries`](Self::queries).
    pub fn new(snapshot: Snapshot) -> Result<Self, ProjectError> {
        let records: Records = snapshot
            .records
            .into_iter()
            .map(|record| ((record.collection, record.key), record.value))
            .collect();
        let format = match records::format(&records)? {
            None => return Err(ProjectError::NoProject),
            Some(found) if found > FORMAT => return Err(ProjectError::NewerFormat { found }),
            Some(found) => found,
        };
        Ok(Self {
            format,
            revision: snapshot.revision,
            blobs: records::blobs_named(&records)?,
            records,
        })
    }

    /// The format the Project was written in, at most [`FORMAT`].
    #[must_use]
    pub const fn format(&self) -> u32 {
        self.format
    }

    /// The blobs [`finish`](Self::finish) needs the bytes of.
    #[must_use]
    pub fn blobs(&self) -> &[BlobHash] {
        &self.blobs
    }

    pub fn finish(
        self,
        blobs: &HashMap<BlobHash, Vec<u8>>,
    ) -> Result<(Project, Model), ProjectError> {
        let model = records::to_model(&self.records, blobs)?;
        let project = Project {
            revision: self.revision,
            committed: self.records,
            textures: TextureHashes::default(),
        };
        Ok((project, model))
    }
}

impl Project {
    /// A Project not yet in any store: its first save writes all of it,
    /// into a store that must be empty.
    #[must_use]
    pub fn new() -> Self {
        Self {
            revision: Revision(0),
            committed: Records::new(),
            textures: TextureHashes::default(),
        }
    }

    /// Makes `store`, which must be empty, the Project of `model`.
    pub fn create(store: &dyn ProjectStore, model: &Model) -> Result<Self, ProjectError> {
        let snapshot = store.read(&records::queries())?;
        if snapshot.revision != Revision(0) || !snapshot.records.is_empty() {
            return Err(ProjectError::AlreadyAProject);
        }
        let mut project = Self::new();
        project.save(store, model)?;
        Ok(project)
    }

    pub fn open(store: &dyn ProjectStore) -> Result<(Self, Model), ProjectError> {
        let opening = Opening::new(store.read(&Opening::queries())?)?;
        let mut blobs = HashMap::with_capacity(opening.blobs().len());
        for hash in opening.blobs() {
            blobs.insert(*hash, store.get_blob(*hash, None)?);
        }
        opening.finish(&blobs)
    }

    #[must_use]
    pub const fn revision(&self) -> Revision {
        self.revision
    }

    /// What saving `model` must write, or `None` when the store has it all.
    pub fn plan(&mut self, model: &Model) -> Result<Option<SavePlan>, ProjectError> {
        let (after, blobs) = records::of_model(model, &mut self.textures)?;
        let mut changes = Vec::new();
        for (key, value) in &after {
            if self.committed.get(key) != Some(value) {
                changes.push(Change::Put(Record {
                    collection: key.0.clone(),
                    key: key.1.clone(),
                    value: value.clone(),
                }));
            }
        }
        for key in self.committed.keys() {
            if !after.contains_key(key) {
                changes.push(Change::Delete {
                    collection: key.0.clone(),
                    key: key.1.clone(),
                });
            }
        }
        if changes.is_empty() {
            return Ok(None);
        }
        Ok(Some(SavePlan {
            expected: self.revision,
            blobs: self.new_blobs(blobs)?.into_iter().collect(),
            changes,
            after,
        }))
    }

    /// Those of `blobs` no committed record names: the rest are in the
    /// store already.
    fn new_blobs(&self, mut blobs: Blobs) -> Result<Blobs, ProjectError> {
        for held in records::blobs_named(&self.committed)? {
            blobs.remove(&held);
        }
        Ok(blobs)
    }

    /// `plan` was committed as `revision`.
    pub fn saved(&mut self, plan: SavePlan, revision: Revision) {
        self.committed = plan.after;
        self.revision = revision;
    }

    /// Writes what `model` changed since the last save.
    pub fn save(&mut self, store: &dyn ProjectStore, model: &Model) -> Result<Saved, ProjectError> {
        let Some(plan) = self.plan(model)? else {
            return Ok(Saved {
                revision: self.revision,
                ..Saved::default()
            });
        };
        let mut saved = Saved {
            records: plan.changes.len(),
            record_bytes: plan.record_bytes(),
            ..Saved::default()
        };
        let hashes: Vec<BlobHash> = plan.blobs.iter().map(|(hash, _)| *hash).collect();
        let held = store.stat_blobs(&hashes)?;
        for ((hash, bytes), held) in plan.blobs.iter().zip(held) {
            if held.is_none() {
                store.put_blob(*hash, bytes)?;
                saved.blobs += 1;
                saved.blob_bytes += bytes.len();
            }
        }
        saved.revision = store.commit(plan.expected, &plan.changes)?;
        self.saved(plan, saved.revision);
        Ok(saved)
    }
}

impl Default for Project {
    fn default() -> Self {
        Self::new()
    }
}
