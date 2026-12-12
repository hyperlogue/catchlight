#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]
//! `tests/models/*.clm` are Git LFS objects.

use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use catchlight_core::Model;
use catchlight_project::{
    Autosave, BlobHash, BlobStat, Change, Contents, Files, MemoryStore, ModelId, Project,
    ProjectModel, ProjectStore, Query, Revision, SaveState, Snapshot, StoreError, Timing,
};

fn model() -> Model {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/models/two_param_grid.clm");
    Model::from_clm_bytes(&std::fs::read(path).unwrap()).unwrap()
}

/// `model` with its first parameter's default moved a step for each `nth`.
fn edited(model: &Model, nth: u8) -> Model {
    let mut model = model.clone();
    let param = model.param_ids()[0].clone();
    let (min, max) = {
        let p = model.param(&param).unwrap();
        (p.min, p.max)
    };
    let default = min + (max - min) * f32::from(nth) / 255.0;
    model.set_param_default(&param, default).unwrap();
    model
}

fn held(name: &str, model: Model) -> ProjectModel {
    ProjectModel {
        name: name.to_owned(),
        model,
        files: Files::default(),
    }
}

fn m1() -> ModelId {
    ModelId::new("m1").unwrap()
}

fn stored(store: &dyn ProjectStore) -> Model {
    let (_, contents) = Project::open(store).unwrap();
    contents.models[&m1()].model.clone()
}

const WAIT: Duration = Duration::from_secs(10);

fn started(
    store: Arc<dyn ProjectStore>,
    model: &Model,
    timing: Timing,
) -> (Autosave, mpsc::Receiver<SaveState>) {
    let contents = Contents::of("model", model.clone());
    let project = Project::create(&*store, &contents).unwrap();
    let (states, reported) = mpsc::channel();
    let autosave = Autosave::start(store, project, contents, timing, move |state| {
        let _ = states.send(state.clone());
    });
    (autosave, reported)
}

/// So long that only a flush saves.
const NEVER: Timing = Timing {
    quiet: Duration::from_secs(3600),
    longest: Duration::from_secs(3600),
};

#[test]
fn edits_before_a_save_become_one_commit_of_the_newest() {
    let store = Arc::new(MemoryStore::new());
    let model = model();
    let (autosave, _) = started(store.clone(), &model, NEVER);
    for nth in 1..=5 {
        autosave.changed(m1(), held("model", edited(&model, nth)));
    }
    assert_eq!(autosave.flush().unwrap(), Revision(2));
    assert_eq!(autosave.flush().unwrap(), Revision(2));

    let saved = stored(&*store);
    assert!(saved.authored_eq(&edited(&model, 5)).unwrap());
}

#[test]
fn a_pause_saves_without_being_asked() {
    let store = Arc::new(MemoryStore::new());
    let model = model();
    let timing = Timing {
        quiet: Duration::from_millis(5),
        longest: Duration::from_millis(50),
    };
    let (autosave, reported) = started(store.clone(), &model, timing);
    autosave.changed(m1(), held("model", edited(&model, 9)));
    assert_eq!(reported.recv_timeout(WAIT).unwrap(), SaveState::Unsaved);
    assert_eq!(
        reported.recv_timeout(WAIT).unwrap(),
        SaveState::Saved(Revision(2))
    );
    let saved = stored(&*store);
    assert!(saved.authored_eq(&edited(&model, 9)).unwrap());
}

#[test]
fn a_busy_queue_cannot_postpone_a_due_save() {
    let store = Arc::new(MemoryStore::new());
    let model = model();
    let contents = Contents::of("model", model.clone());
    let project = Project::create(&*store, &contents).unwrap();
    let timing = Timing {
        longest: Duration::ZERO,
        ..NEVER
    };
    // Hold the first report until another edit is already in the queue.
    let (ready, queued) = mpsc::channel::<()>();
    let autosave = Autosave::start(store, project, contents, timing, move |state| {
        if *state == SaveState::Unsaved {
            let _ = queued.recv_timeout(WAIT);
        }
    });
    autosave.changed(m1(), held("model", edited(&model, 1)));
    autosave.changed(m1(), held("model", edited(&model, 2)));
    drop(ready);
    assert_eq!(autosave.close().unwrap(), Revision(3));
}

#[test]
fn closing_and_dropping_save_what_is_left() {
    let model = model();

    let store = Arc::new(MemoryStore::new());
    let (autosave, _) = started(store.clone(), &model, NEVER);
    autosave.changed(m1(), held("model", edited(&model, 3)));
    assert_eq!(autosave.close().unwrap(), Revision(2));
    let saved = stored(&*store);
    assert!(saved.authored_eq(&edited(&model, 3)).unwrap());

    let store = Arc::new(MemoryStore::new());
    let (autosave, _) = started(store.clone(), &model, NEVER);
    autosave.changed(m1(), held("model", edited(&model, 4)));
    drop(autosave);
    let saved = stored(&*store);
    assert!(saved.authored_eq(&edited(&model, 4)).unwrap());
}

/// Refuses its next `failing` commits.
#[derive(Debug)]
struct Flaky {
    inner: MemoryStore,
    failing: AtomicU32,
}

impl ProjectStore for Flaky {
    fn read(&self, queries: &[Query]) -> Result<Snapshot, StoreError> {
        self.inner.read(queries)
    }
    fn collections(&self) -> Result<Vec<String>, StoreError> {
        self.inner.collections()
    }
    fn commit(&self, expected: Revision, changes: &[Change]) -> Result<Revision, StoreError> {
        let left = self.failing.load(Ordering::Relaxed);
        if left > 0 {
            self.failing.store(left - 1, Ordering::Relaxed);
            return Err(StoreError::backend("the disk is full"));
        }
        self.inner.commit(expected, changes)
    }
    fn stat_blobs(&self, hashes: &[BlobHash]) -> Result<Vec<Option<u64>>, StoreError> {
        self.inner.stat_blobs(hashes)
    }
    fn put_blob(&self, hash: BlobHash, bytes: &[u8]) -> Result<(), StoreError> {
        self.inner.put_blob(hash, bytes)
    }
    fn get_blob(&self, hash: BlobHash, range: Option<Range<u64>>) -> Result<Vec<u8>, StoreError> {
        self.inner.get_blob(hash, range)
    }
    fn list_blobs(&self) -> Result<Vec<BlobStat>, StoreError> {
        self.inner.list_blobs()
    }
    fn delete_blobs(&self, hashes: &[BlobHash]) -> Result<(), StoreError> {
        self.inner.delete_blobs(hashes)
    }
}

#[test]
fn a_failed_save_is_reported_kept_and_tried_again() {
    let store = Arc::new(Flaky {
        inner: MemoryStore::new(),
        failing: AtomicU32::new(0),
    });
    let model = model();
    let timing = Timing {
        quiet: Duration::from_millis(5),
        longest: Duration::from_millis(20),
    };
    let (autosave, reported) = started(store.clone(), &model, timing);
    store.failing.store(2, Ordering::Relaxed);
    autosave.changed(m1(), held("model", edited(&model, 7)));

    assert_eq!(reported.recv_timeout(WAIT).unwrap(), SaveState::Unsaved);
    let failed = reported.recv_timeout(WAIT).unwrap();
    assert!(
        matches!(&failed, SaveState::Failed(why) if why.contains("the disk is full")),
        "{failed:?}"
    );
    // The second refusal reports nothing new; the third try gets through.
    assert_eq!(
        reported.recv_timeout(WAIT).unwrap(),
        SaveState::Saved(Revision(2))
    );
    let saved = stored(&store.inner);
    assert!(saved.authored_eq(&edited(&model, 7)).unwrap());
}

#[test]
fn a_flush_returns_the_failure_and_the_next_one_saves() {
    let store = Arc::new(Flaky {
        inner: MemoryStore::new(),
        failing: AtomicU32::new(0),
    });
    let model = model();
    let (autosave, _) = started(store.clone(), &model, NEVER);
    store.failing.store(1, Ordering::Relaxed);
    autosave.changed(m1(), held("model", edited(&model, 8)));
    assert!(autosave.flush().is_err());
    assert_eq!(autosave.flush().unwrap(), Revision(2));
}

#[test]
fn models_come_and_go_while_saving() {
    let store = Arc::new(MemoryStore::new());
    let model = model();
    let (autosave, _) = started(store.clone(), &model, NEVER);
    let second = ModelId::new("second").unwrap();
    autosave.changed(second.clone(), held("another", edited(&model, 20)));
    autosave.flush().unwrap();
    let (_, contents) = Project::open(&*store).unwrap();
    assert_eq!(contents.models.len(), 2);
    assert_eq!(contents.models[&second].name, "another");

    autosave.removed(m1());
    autosave.close().unwrap();
    let (_, contents) = Project::open(&*store).unwrap();
    assert_eq!(contents.models.keys().collect::<Vec<_>>(), [&second]);
}
