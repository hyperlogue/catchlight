use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use catchlight_core::{LoadError, Model, ModelError};

use crate::files::Files;
use crate::records::{self, FORMAT, FileHashes, ModelId, RecordKey, Records, TextureHashes};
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
    #[error("{0:?} cannot name a model: use letters, digits, - and _")]
    BadModelId(String),
    #[error("{0:?} cannot name a file: use /-separated parts, none empty, . or ..")]
    BadFileName(String),
    #[error("project extension: {0}")]
    Extension(String),
    #[error("the thread that saves this project has stopped")]
    SavingStopped,
    #[error("there is no project here")]
    NoProject,
    #[error("there is a project here already")]
    AlreadyAProject,
    #[error("the project is in format {found}; this catchlight reads up to {FORMAT}")]
    NewerFormat { found: u32 },
    #[error("the project needs migration from format {found}; open and save it first")]
    OlderFormat { found: u32 },
}

/// A model in a Project, the name the Project gives it, and the files
/// kept with it.
#[derive(Debug, Clone)]
pub struct ProjectModel {
    pub name: String,
    pub model: Model,
    pub files: Files,
}

/// A cast owns a revision independently of the models it uses. Missing
/// references are kept out of playback until explicitly resolved.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct SavedCast {
    pub revision: u64,
    pub cast: Option<catchlight_extension_scene::Cast>,
    #[serde(default)]
    pub missing: Vec<String>,
}
pub type Casts = BTreeMap<String, SavedCast>;

/// What a Project holds: its models, each under an Id that stays its own
/// for as long as it is in the Project.
#[derive(Debug, Clone, Default)]
pub struct Contents {
    pub casts: Casts,
    pub models: BTreeMap<ModelId, ProjectModel>,
}

impl From<ProjectModel> for Contents {
    fn from(held: ProjectModel) -> Self {
        Self {
            casts: Casts::new(),
            models: BTreeMap::from([(ModelId::unchecked("m1".to_owned()), held)]),
        }
    }
}

impl Contents {
    /// Adds `model` under an Id no model here has, and returns the Id.
    pub fn add(&mut self, name: impl Into<String>, model: Model) -> ModelId {
        let id = (1u64..)
            .map(|nth| ModelId::unchecked(format!("m{nth}")))
            .find(|id| {
                !self.models.contains_key(id)
                    && !self
                        .casts
                        .values()
                        .filter_map(|saved| saved.cast.as_ref())
                        .any(|cast| {
                            cast.scene == id.as_str()
                                || cast.placements.iter().any(|p| p.model == id.as_str())
                        })
            })
            .unwrap_or_else(|| ModelId::unchecked("m0".to_string()));
        let held = ProjectModel {
            name: name.into(),
            model,
            files: Files::default(),
        };
        self.models.insert(id.clone(), held);
        id
    }

    /// A Project of this one model.
    #[must_use]
    pub fn of(name: impl Into<String>, model: Model) -> Self {
        let mut contents = Self::default();
        contents.add(name, model);
        contents
    }
}

/// A model as it was last found to be what the store holds, so it is not
/// encoded again until it changes: a model's generation and its files'
/// stamp are never reissued.
#[derive(Debug)]
struct Unchanged {
    identity: u64,
    generation: u64,
    name: String,
    files: u64,
}

impl Unchanged {
    fn of(held: &ProjectModel) -> Self {
        Self {
            identity: held.model.identity(),
            generation: held.model.generation(),
            name: held.name.clone(),
            files: held.files.stamp(),
        }
    }

    fn model_is(&self, held: &ProjectModel) -> bool {
        self.identity == held.model.identity()
            && self.generation == held.model.generation()
            && self.name == held.name
    }

    const fn files_are(&self, held: &ProjectModel) -> bool {
        self.files == held.files.stamp()
    }
}

/// An open Project: what its store holds, so a save sends only what
/// changed. It does no I/O of its own: [`plan`](Self::plan) says what a
/// save must write and [`saved`](Self::saved) is told when it has been,
/// which is all a store reached asynchronously needs. [`save`](Self::save)
/// does both against a store at hand.
#[derive(Debug, Default)]
pub struct Project {
    revision: Revision,
    /// The committed snapshot in the current format. Until the next commit,
    /// the store differs at the keys in `migration`.
    committed: Records,
    migration: Vec<RecordKey>,
    unchanged: HashMap<ModelId, Unchanged>,
    textures: HashMap<ModelId, TextureHashes>,
    files: HashMap<ModelId, FileHashes>,
}

/// What one save writes. Its blobs go first, the changes after in one
/// commit at `expected`.
#[derive(Debug)]
pub struct SavePlan {
    pub expected: Revision,
    pub blobs: Vec<(BlobHash, Arc<[u8]>)>,
    pub changes: Vec<Change>,
    /// The models these changes bring the store up to.
    unchanged: Vec<(ModelId, Unchanged)>,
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
    migration: Vec<RecordKey>,
    blobs: Vec<BlobHash>,
    file_blobs: Vec<BlobHash>,
}

impl Opening {
    /// What to [`read`](ProjectStore::read) to open a Project.
    #[must_use]
    pub fn queries() -> Vec<Query> {
        records::queries()
    }

    /// From the answer to [`queries`](Self::queries). Older records are
    /// migrated in memory and written with the next save.
    pub fn new(snapshot: Snapshot) -> Result<Self, ProjectError> {
        let mut records: Records = snapshot
            .records
            .into_iter()
            .map(|record| ((record.collection, record.key), record.value))
            .collect();
        let format = records::format(&records)?.ok_or(ProjectError::NoProject)?;
        let migration = records::migrate(&mut records, format)?;
        Ok(Self {
            format,
            migration,
            revision: snapshot.revision,
            blobs: records::model_blobs(&records)?,
            file_blobs: records::file_blobs(&records)?,
            records,
        })
    }

    /// The format the Project was written in, at most [`FORMAT`].
    #[must_use]
    pub const fn format(&self) -> u32 {
        self.format
    }

    /// Whether a save must upgrade records in the store.
    #[must_use]
    pub const fn needs_migration(&self) -> bool {
        !self.migration.is_empty()
    }

    /// The blobs [`finish`](Self::finish) needs the bytes of.
    #[must_use]
    pub fn blobs(&self) -> &[BlobHash] {
        &self.blobs
    }

    /// The blobs the models' files are kept in, which
    /// [`finish`](Self::finish) does not need: a file whose blob it is
    /// not given is left [`Stored`](crate::File::Stored).
    #[must_use]
    pub fn file_blobs(&self) -> &[BlobHash] {
        &self.file_blobs
    }

    /// Every blob the Project names.
    pub(crate) fn named(&self) -> impl Iterator<Item = &BlobHash> {
        self.blobs.iter().chain(&self.file_blobs)
    }

    pub fn finish(
        self,
        blobs: &HashMap<BlobHash, Vec<u8>>,
    ) -> Result<(Project, Contents), ProjectError> {
        let mut contents = Contents::default();
        for (id, name, model, files) in records::to_models(&self.records, blobs)? {
            contents
                .models
                .insert(id, ProjectModel { name, model, files });
        }
        for (key, bytes) in self.records.iter().filter(|(k, _)| k.0 == records::CASTS) {
            catchlight_core::id::validate_id(&key.1).map_err(|e| ProjectError::BadRecord {
                collection: key.0.clone(),
                key: key.1.clone(),
                why: e.to_string(),
            })?;
            contents
                .casts
                .insert(key.1.clone(), records::decode(key, bytes)?);
        }
        let project = Project {
            revision: self.revision,
            committed: self.records,
            migration: self.migration,
            ..Project::default()
        };
        Ok((project, contents))
    }
}

impl Project {
    /// A Project not yet in any store: its first save writes all of it,
    /// into a store that must be empty.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes `store`, which must be empty, the Project of `contents`.
    pub fn create(store: &dyn ProjectStore, contents: &Contents) -> Result<Self, ProjectError> {
        if store.read(&[])?.revision != Revision(0) || !store.collections()?.is_empty() {
            return Err(ProjectError::AlreadyAProject);
        }
        let mut project = Self::new();
        project.save(store, contents)?;
        Ok(project)
    }

    /// Open without writing to the store. Any migration is committed
    /// together with the first [`save`](Self::save).
    pub fn open(store: &dyn ProjectStore) -> Result<(Self, Contents), ProjectError> {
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

    /// Whether the next save has an upgrade to commit even without edits.
    #[must_use]
    pub const fn needs_migration(&self) -> bool {
        !self.migration.is_empty()
    }

    /// What saving `contents` must write, or `None` when the store has it
    /// all.
    pub fn plan(&mut self, contents: &Contents) -> Result<Option<SavePlan>, ProjectError> {
        let mut changes = Vec::new();
        let mut blobs = BTreeMap::new();
        let mut unchanged = Vec::new();
        let put = |(key, value): (&RecordKey, &Vec<u8>)| {
            Change::Put(Record {
                collection: key.0.clone(),
                key: key.1.clone(),
                value: value.clone(),
            })
        };

        let (meta_key, meta) = records::meta(FORMAT)?;
        if self.committed.get(&meta_key) != Some(&meta) {
            changes.push(put((&meta_key, &meta)));
        }
        for (id, cast) in &contents.casts {
            catchlight_core::id::validate_id(id)
                .map_err(|e| ProjectError::Encode(e.to_string()))?;
            let key = (records::CASTS.to_owned(), id.clone());
            let bytes = records::encode(cast)?;
            if self.committed.get(&key) != Some(&bytes) {
                changes.push(put((&key, &bytes)));
            }
        }
        for key in self
            .committed
            .keys()
            .filter(|k| k.0 == records::CASTS && !contents.casts.contains_key(&k.1))
        {
            changes.push(Change::Delete {
                collection: key.0.clone(),
                key: key.1.clone(),
            });
        }
        for (id, held) in &contents.models {
            let same = self.unchanged.get(id);
            let model_same = same.is_some_and(|same| same.model_is(held));
            let files_same = same.is_some_and(|same| same.files_are(held));
            if model_same && files_same {
                continue;
            }
            let mut after = Records::new();
            let mut named = records::Blobs::new();
            if !model_same {
                let hashes = self.textures.entry(id.clone()).or_default();
                let (records, blobs) = records::of_model(id, &held.name, &held.model, hashes)?;
                after.extend(records);
                named.extend(blobs);
            }
            if !files_same {
                let hashes = self.files.entry(id.clone()).or_default();
                let (records, blobs) = records::of_files(id, &held.files, hashes)?;
                after.extend(records);
                named.extend(blobs);
            }
            let before = changes.len();
            changes.extend(
                after
                    .iter()
                    .filter(|(key, value)| self.committed.get(*key) != Some(*value))
                    .map(put),
            );
            for key in self.committed.keys() {
                let file = records::is_file_of_model(key, id);
                let compared = if file { !files_same } else { !model_same };
                if compared && records::is_of_model(key, id) && !after.contains_key(key) {
                    changes.push(Change::Delete {
                        collection: key.0.clone(),
                        key: key.1.clone(),
                    });
                }
            }
            if changes.len() == before {
                self.unchanged.insert(id.clone(), Unchanged::of(held));
            } else {
                blobs.extend(named);
                unchanged.push((id.clone(), Unchanged::of(held)));
            }
        }
        // Models the store holds that are no longer in the Project.
        let gone: Vec<ModelId> = records::model_ids(&self.committed)?
            .into_iter()
            .filter(|id| !contents.models.contains_key(id))
            .collect();
        for key in self.committed.keys() {
            if gone.iter().any(|id| records::is_of_model(key, id)) {
                changes.push(Change::Delete {
                    collection: key.0.clone(),
                    key: key.1.clone(),
                });
            }
        }
        if self.needs_migration() {
            let edits = std::mem::take(&mut changes);
            let edited: HashSet<_> = edits
                .iter()
                .map(|change| match change {
                    Change::Put(Record {
                        collection, key, ..
                    })
                    | Change::Delete { collection, key } => (collection, key),
                })
                .collect();
            for key in &self.migration {
                if edited.contains(&(&key.0, &key.1)) {
                    continue;
                }
                changes.push(match self.committed.get(key) {
                    Some(value) => put((key, value)),
                    None => Change::Delete {
                        collection: key.0.clone(),
                        key: key.1.clone(),
                    },
                });
            }
            changes.extend(edits);
        }
        if changes.is_empty() {
            return Ok(None);
        }
        // What a committed record names is in the store already.
        for held in records::blobs_named(&self.committed)? {
            blobs.remove(&held);
        }
        Ok(Some(SavePlan {
            expected: self.revision,
            blobs: blobs.into_iter().collect(),
            changes,
            unchanged,
        }))
    }

    /// `plan` was committed as `revision`.
    pub fn saved(&mut self, plan: SavePlan, revision: Revision) {
        self.migration = Vec::new();
        for change in plan.changes {
            match change {
                Change::Put(record) => {
                    self.committed
                        .insert((record.collection, record.key), record.value);
                }
                Change::Delete { collection, key } => {
                    self.committed.remove(&(collection, key));
                }
            }
        }
        self.unchanged.extend(plan.unchanged);
        let held = records::model_ids(&self.committed).unwrap_or_default();
        self.unchanged.retain(|id, _| held.contains(id));
        self.textures.retain(|id, _| held.contains(id));
        self.files.retain(|id, _| held.contains(id));
        self.revision = revision;
    }

    /// Writes what `contents` changed since the last save.
    pub fn save(
        &mut self,
        store: &dyn ProjectStore,
        contents: &Contents,
    ) -> Result<Saved, ProjectError> {
        let Some(plan) = self.plan(contents)? else {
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
