//! Where a session's model is kept: a Project, saved as the model, its
//! review, its versions or its character job change. A session never given
//! a place has none, and lasts as long as the editor.
//!
//! With files, a Project is a `.clp` and a thread saves it. Without, as in
//! a browser tab, whoever hosts the editor owns the store and pumps the
//! saves: it takes what a save must write with [`Editor::project_plan`] and
//! says how that went with [`Editor::project_saved`] or
//! [`Editor::project_failed`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use catchlight_core::Model;
#[cfg(not(target_arch = "wasm32"))]
use catchlight_editor_protocol::Event;
#[cfg(not(target_arch = "wasm32"))]
use catchlight_project::{Autosave, ProjectError, SaveState, Timing};
use catchlight_project::{
    BlobHash, Change, Contents, ModelId, Opening, Project, ProjectModel, ProjectStore, Revision,
    SavePlan, Snapshot,
};

#[cfg(not(target_arch = "wasm32"))]
use crate::editor::Observers;
use crate::editor::lock;
use crate::{Editor, EditorError};

/// How a Project stands with its store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    Saved,
    Unsaved,
    Failed(String),
}

/// A Project some sessions are kept in. They share it, and the last one to
/// close closes it.
pub struct Placed {
    pub(crate) key: String,
    saver: Saver,
    pub(crate) book: Mutex<crate::casts::Book>,
}

enum Saver {
    #[cfg(not(target_arch = "wasm32"))]
    Thread {
        autosave: Autosave,
        store: Arc<dyn ProjectStore>,
    },
    Pumped(Box<Mutex<Pumped>>),
}

struct Pumped {
    standing: Standing,
    project: Project,
    contents: Contents,
    /// Taken by the host and not yet answered for.
    taken: Option<SavePlan>,
    /// An edit or an explicit migration request since the last plan.
    changed: bool,
}

impl Pumped {
    fn ensure_saved(&self) -> Result<(), EditorError> {
        match &self.standing {
            Standing::Saved => Ok(()),
            Standing::Unsaved => Err(EditorError::Unsaved(String::new())),
            Standing::Failed(why) => Err(EditorError::Unsaved(why.clone())),
        }
    }
}

impl std::fmt::Debug for Placed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Placed")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// What the host of a pumped Project must write: the blobs first, then the
/// changes in one commit at `expected`.
#[derive(Debug)]
pub struct ProjectPlan {
    pub expected: u64,
    pub blobs: Vec<(BlobHash, Arc<[u8]>)>,
    pub changes: Vec<Change>,
}

#[cfg(not(target_arch = "wasm32"))]
fn tell(observers: &Observers, event: &Event) {
    let observers: Vec<_> = lock(observers).iter().map(|(_, o)| o.clone()).collect();
    for observer in observers {
        observer(event);
    }
}

impl Placed {
    /// Saved by a thread into `store`, which holds `project` as `contents`.
    #[cfg(not(target_arch = "wasm32"))]
    fn threaded(
        key: String,
        store: Arc<dyn ProjectStore>,
        project: Project,
        contents: Contents,
        observers: Arc<Observers>,
    ) -> Arc<Self> {
        let report = move |_: &SaveState| {
            // Observers read the current state. Another edit may already
            // have arrived since the worker finished the save.
            tell(&observers, &Event::SessionsChanged);
        };
        let book = Mutex::new(crate::casts::Book::new(&contents));
        let autosave = Autosave::start(store.clone(), project, contents, Timing::default(), report);
        Arc::new(Self {
            key,
            book,
            saver: Saver::Thread { autosave, store },
        })
    }

    fn pumped(key: String, project: Project, contents: Contents, changed: bool) -> Arc<Self> {
        let standing = if changed {
            Standing::Unsaved
        } else {
            Standing::Saved
        };
        Arc::new(Self {
            key,
            book: Mutex::new(crate::casts::Book::new(&contents)),
            saver: Saver::Pumped(Box::new(Mutex::new(Pumped {
                standing,
                project,
                contents,
                taken: None,
                changed,
            }))),
        })
    }

    /// Returns once a Project saved by a thread has every edit handed
    /// over; at once for one its host saves.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(clippy::missing_const_for_fn, reason = "waits for a thread elsewhere")
    )]
    pub(crate) fn settle(&self) -> Result<(), EditorError> {
        match &self.saver {
            #[cfg(not(target_arch = "wasm32"))]
            Saver::Thread { .. } => self.flush(),
            Saver::Pumped(_) => Ok(()),
        }
    }

    /// What its host saves it from, for a Project no thread saves.
    const fn pump(&self) -> Option<&Mutex<Pumped>> {
        match &self.saver {
            #[cfg(not(target_arch = "wasm32"))]
            Saver::Thread { .. } => None,
            Saver::Pumped(pumped) => Some(pumped),
        }
    }

    pub(crate) fn standing(&self) -> Standing {
        match &self.saver {
            #[cfg(not(target_arch = "wasm32"))]
            Saver::Thread { autosave, .. } => match autosave.state() {
                SaveState::Saved(_) => Standing::Saved,
                SaveState::Unsaved => Standing::Unsaved,
                SaveState::Failed(why) => Standing::Failed(why),
            },
            Saver::Pumped(pumped) => lock(pumped).standing.clone(),
        }
    }

    /// Where it is kept, for a Project saved by a thread.
    pub(crate) fn store(&self) -> Option<Arc<dyn ProjectStore>> {
        match &self.saver {
            #[cfg(not(target_arch = "wasm32"))]
            Saver::Thread { store, .. } => Some(store.clone()),
            Saver::Pumped(_) => None,
        }
    }

    pub(crate) fn check_casts(&self, id: &ModelId, m: &Model) -> Result<(), EditorError> {
        lock(&self.book).check(id.as_str(), m)
    }
    pub(crate) fn casts(
        &self,
        id: &ModelId,
        update: Option<serde_json::Value>,
    ) -> Result<catchlight_editor_protocol::ResponseBody, EditorError> {
        let mut book = lock(&self.book);
        if let Some(request) = update {
            book.update(request)?;
            self.keep(book.saved(), None);
        }
        Ok(book.snapshot(id.as_str()))
    }
    pub(crate) fn changed(
        &self,
        id: &ModelId,
        held: ProjectModel,
        rev: u64,
        entry: u64,
        rename: Option<(catchlight_core::NodeId, catchlight_core::NodeId)>,
    ) {
        let mut book = lock(&self.book);
        book.track(id.as_str(), &held.model, rev, entry, rename);
        self.keep(book.saved(), Some((id.clone(), held)));
    }
    fn keep(&self, casts: catchlight_project::Casts, model: Option<(ModelId, ProjectModel)>) {
        match &self.saver {
            #[cfg(not(target_arch = "wasm32"))]
            Saver::Thread { autosave, .. } => autosave.composition_changed(casts, model),
            Saver::Pumped(pumped) => {
                let mut pumped = lock(pumped);
                pumped.contents.casts = casts;
                if let Some((id, held)) = model {
                    pumped.contents.models.insert(id, held);
                }
                pumped.changed = true;
                if pumped.standing == Standing::Saved {
                    pumped.standing = Standing::Unsaved;
                }
            }
        }
    }

    /// An explicit save also requests any upgrade deferred when opening.
    pub(crate) fn save(&self) -> Result<(), EditorError> {
        match &self.saver {
            #[cfg(not(target_arch = "wasm32"))]
            Saver::Thread { autosave, .. } => autosave.save().map(|_| ()).map_err(Into::into),
            Saver::Pumped(pumped) => {
                let mut pumped = lock(pumped);
                pumped.ensure_saved()?;
                if pumped.project.needs_migration() {
                    pumped.changed = true;
                    pumped.standing = Standing::Unsaved;
                }
                Ok(())
            }
        }
    }

    /// Returns once the store has every edit handed over. A pumped Project
    /// is saved by its host, in its own time: this only says whether it has.
    pub(crate) fn flush(&self) -> Result<(), EditorError> {
        match &self.saver {
            #[cfg(not(target_arch = "wasm32"))]
            Saver::Thread { autosave, .. } => autosave.flush().map(|_| ()).map_err(Into::into),
            Saver::Pumped(pumped) => lock(pumped).ensure_saved(),
        }
    }
}

/// The Projects open in an editor, by key, so that a second open finds the
/// first. Weak: a Project is its sessions' to keep open.
#[derive(Debug, Default)]
pub struct Projects(Mutex<HashMap<String, Weak<Placed>>>);

impl Projects {
    fn insert(&self, placed: &Arc<Placed>) {
        let mut open = lock(&self.0);
        open.retain(|_, held| held.strong_count() > 0);
        open.insert(placed.key.clone(), Arc::downgrade(placed));
    }

    pub(crate) fn get(&self, key: &str) -> Option<Arc<Placed>> {
        lock(&self.0).get(key).and_then(Weak::upgrade)
    }

    fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = lock(&self.0)
            .iter()
            .filter(|(_, held)| held.strong_count() > 0)
            .map(|(key, _)| key.clone())
            .collect();
        keys.sort();
        keys
    }
}

/// A Project as it was opened.
pub struct OpenedProject {
    /// `None` when it is open only to read.
    pub(crate) placed: Option<Arc<Placed>>,
    /// What files not read on opening are read from; `None` when they all
    /// were.
    pub(crate) store: Option<Arc<dyn ProjectStore>>,
    pub(crate) contents: Contents,
    /// Who else has it open to write, when that is why it only reads.
    pub(crate) elsewhere: Option<String>,
}

impl Editor {
    #[cfg(not(target_arch = "wasm32"))]
    fn new_project_store(
        &self,
        key: &str,
    ) -> Result<(std::path::PathBuf, catchlight_project_file::ClpFile), EditorError> {
        let path = self.storage.path(key)?;
        if path.exists() {
            return Err(EditorError::BadRequest(format!(
                "{key} already exists. Choose a new project name."
            )));
        }
        // ClpFile uses create_new, so a competing save cannot be overwritten.
        let store = catchlight_project_file::ClpFile::create(&path).map_err(ProjectError::from)?;
        Ok((path, store))
    }

    /// A new Project at `key` holding `contents`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn create_project_file(
        &self,
        key: &str,
        contents: Contents,
    ) -> Result<Arc<Placed>, EditorError> {
        let (path, store) = self.new_project_store(key)?;
        let project = match Project::create(&store, &contents) {
            Ok(project) => project,
            Err(e) => {
                drop(store);
                let _ = std::fs::remove_file(&path);
                return Err(e.into());
            }
        };
        let placed = Placed::threaded(
            key.to_string(),
            Arc::new(store),
            project,
            contents,
            self.observers.clone(),
        );
        self.projects.insert(&placed);
        Ok(placed)
    }

    /// A new Project at `key` holding all that the store of `from` holds.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn copy_project_file(
        &self,
        from: &Placed,
        key: &str,
    ) -> Result<Arc<Placed>, EditorError> {
        let Saver::Thread { store: held, .. } = &from.saver else {
            return Err(EditorError::BadRequest(
                "this editor's host copies its projects".to_string(),
            ));
        };
        // What it cannot save is still in its sessions, which hand it to
        // the copy: this is how a Project whose file fails is rescued.
        let _ = from.flush();
        let (path, store) = self.new_project_store(key)?;
        let opened = catchlight_project::copy(&**held, &store)
            .map_err(ProjectError::from)
            .and_then(|_| Project::open(&store));
        let (project, contents) = match opened {
            Ok(opened) => opened,
            Err(e) => {
                drop(store);
                let _ = std::fs::remove_file(&path);
                return Err(e.into());
            }
        };
        let placed = Placed::threaded(
            key.to_string(),
            Arc::new(store),
            project,
            contents,
            self.observers.clone(),
        );
        self.projects.insert(&placed);
        Ok(placed)
    }

    /// Where there are no files, a host keeps and copies its Projects.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn create_project_file(
        &self,
        _key: &str,
        _contents: Contents,
    ) -> Result<Arc<Placed>, EditorError> {
        Err(EditorError::NativeOnly)
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn copy_project_file(
        &self,
        _from: &Placed,
        _key: &str,
    ) -> Result<Arc<Placed>, EditorError> {
        Err(EditorError::BadRequest(
            "this editor's host copies its projects".to_string(),
        ))
    }

    /// A new Project under `key` holding `contents`, in a store its host
    /// has made empty for it.
    pub(crate) fn create_project_pumped(&self, key: &str, contents: Contents) -> Arc<Placed> {
        let placed = Placed::pumped(key.to_string(), Project::new(), contents, true);
        self.projects.insert(&placed);
        placed
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn open_project_file(
        &self,
        key: &str,
        unlocked: bool,
    ) -> Result<OpenedProject, EditorError> {
        use catchlight_project::StoreError;
        use catchlight_project_file::ClpFile;

        let path = self.storage.path(key)?;
        let opened = if unlocked {
            ClpFile::open_unlocked(&path)
        } else {
            ClpFile::open(&path)
        };
        let (store, elsewhere) = match opened {
            Ok(store) => (store, None),
            Err(StoreError::Locked { holder }) => (
                ClpFile::open_read_only(&path).map_err(ProjectError::from)?,
                Some(holder),
            ),
            Err(e) => return Err(ProjectError::from(e).into()),
        };
        let (project, contents) = Project::open(&store)?;
        let store: Arc<dyn ProjectStore> = Arc::new(store);
        let placed = elsewhere.is_none().then(|| {
            let placed = Placed::threaded(
                key.to_string(),
                store.clone(),
                project,
                contents.clone(),
                self.observers.clone(),
            );
            self.projects.insert(&placed);
            placed
        });
        Ok(OpenedProject {
            placed,
            store: Some(store),
            contents,
            elsewhere,
        })
    }

    /// Opens the Project its host read from the store under `key`:
    /// `snapshot` answers [`Editor::project_queries`], and `blobs` holds
    /// every blob [`Editor::project_blobs`] names in it, its files' too. `elsewhere` is set
    /// when the host could open the store only to read. Sessions that only
    /// read the Project are closed and opened again once the host can
    /// write it.
    pub fn open_project_pumped(
        &self,
        key: &str,
        snapshot: Snapshot,
        blobs: &HashMap<BlobHash, Vec<u8>>,
        elsewhere: Option<String>,
    ) -> Result<catchlight_editor_protocol::SessionId, EditorError> {
        if let Some(session) = self.session_of_project(key, elsewhere.is_none())? {
            return Ok(session);
        }
        let (project, contents) = Opening::new(snapshot)?.finish(blobs)?;
        let placed = elsewhere.is_none().then(|| {
            let placed = Placed::pumped(key.to_string(), project, contents.clone(), false);
            self.projects.insert(&placed);
            placed
        });
        self.publish_project(
            key,
            OpenedProject {
                placed,
                store: None,
                contents,
                elsewhere,
            },
        )
    }

    /// The keys of the Projects some session here is kept in, sorted.
    #[must_use]
    pub fn open_projects(&self) -> Vec<String> {
        self.projects.keys()
    }

    /// What a host reads from a store to open the Project in it.
    #[must_use]
    pub fn project_queries() -> Vec<catchlight_project::Query> {
        Opening::queries()
    }

    /// The blobs a host must read as well to open the Project that
    /// `snapshot`, the answer to [`Self::project_queries`], is of: its
    /// models' and their files'.
    pub fn project_blobs(snapshot: &Snapshot) -> Result<Vec<BlobHash>, EditorError> {
        let opening = Opening::new(snapshot.clone())?;
        let mut blobs = opening.blobs().to_vec();
        blobs.extend_from_slice(opening.file_blobs());
        blobs.sort();
        blobs.dedup();
        Ok(blobs)
    }

    /// What the Project under `key` must have written to be saved, or
    /// `None` when its store has everything or a plan is still out.
    pub fn project_plan(&self, key: &str) -> Result<Option<ProjectPlan>, EditorError> {
        let Some(placed) = self.projects.get(key) else {
            return Ok(None);
        };
        let Some(pumped) = placed.pump() else {
            return Ok(None);
        };
        let mut pumped = lock(pumped);
        if pumped.taken.is_some() || !pumped.changed {
            return Ok(None);
        }
        let Pumped {
            project, contents, ..
        } = &mut *pumped;
        let plan = project.plan(contents)?;
        pumped.changed = false;
        let Some(plan) = plan else {
            self.stand(pumped, Standing::Saved);
            return Ok(None);
        };
        let told = ProjectPlan {
            expected: plan.expected.0,
            blobs: plan.blobs.clone(),
            changes: plan.changes.clone(),
        };
        pumped.taken = Some(plan);
        Ok(Some(told))
    }

    /// The plan last taken for `key` was committed as `revision`.
    pub fn project_saved(&self, key: &str, revision: u64) {
        let Some(placed) = self.projects.get(key) else {
            return;
        };
        let Some(pumped) = placed.pump() else {
            return;
        };
        let mut pumped = lock(pumped);
        let Some(plan) = pumped.taken.take() else {
            return;
        };
        pumped.project.saved(plan, Revision(revision));
        let standing = if pumped.changed {
            Standing::Unsaved
        } else {
            Standing::Saved
        };
        self.stand(pumped, standing);
    }

    /// The plan last taken for `key` could not be written, for `why`. The
    /// next plan holds everything it held.
    pub fn project_failed(&self, key: &str, why: String) {
        let Some(placed) = self.projects.get(key) else {
            return;
        };
        let Some(pumped) = placed.pump() else {
            return;
        };
        let mut pumped = lock(pumped);
        pumped.taken = None;
        pumped.changed = true;
        self.stand(pumped, Standing::Failed(why));
    }

    fn stand(&self, mut pumped: MutexGuard<'_, Pumped>, standing: Standing) {
        if pumped.standing != standing {
            pumped.standing = standing;
            drop(pumped);
            self.notify_sessions();
        }
    }
}
