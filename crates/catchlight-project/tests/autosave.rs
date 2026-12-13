#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]
//! `tests/models/*.clm` are Git LFS objects.

use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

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
    let (entered, reporting) = mpsc::channel();
    let (ready, queued) = mpsc::channel::<()>();
    let autosave = Autosave::start(store, project, contents, timing, move |state| {
        if *state == SaveState::Unsaved {
            entered.send(()).unwrap();
            let _ = queued.recv_timeout(WAIT);
        }
    });
    autosave.changed(m1(), held("model", edited(&model, 1)));
    reporting.recv_timeout(WAIT).unwrap();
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

#[derive(Debug)]
struct Pause {
    entered: mpsc::Sender<()>,
    resume: mpsc::Receiver<()>,
}

#[derive(Debug, Default)]
struct Flaky {
    inner: MemoryStore,
    failing: AtomicU32,
    pause: Mutex<Option<Pause>>,
}

impl Flaky {
    fn pause_next_commit(&self) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered, blocked) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        *self.pause.lock().unwrap() = Some(Pause { entered, resume });
        (blocked, release)
    }
}

impl ProjectStore for Flaky {
    fn read(&self, queries: &[Query]) -> Result<Snapshot, StoreError> {
        self.inner.read(queries)
    }
    fn collections(&self) -> Result<Vec<String>, StoreError> {
        self.inner.collections()
    }
    fn commit(&self, expected: Revision, changes: &[Change]) -> Result<Revision, StoreError> {
        if let Some(pause) = self.pause.lock().unwrap().take() {
            pause.entered.send(()).unwrap();
            pause.resume.recv_timeout(WAIT).unwrap();
        }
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
    let store = Arc::new(Flaky::default());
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
    let store = Arc::new(Flaky::default());
    let model = model();
    let (autosave, _) = started(store.clone(), &model, NEVER);
    store.failing.store(1, Ordering::Relaxed);
    autosave.changed(m1(), held("model", edited(&model, 8)));
    assert!(autosave.flush().is_err());
    let failure = autosave.state();
    assert!(matches!(failure, SaveState::Failed(_)));
    autosave.changed(m1(), held("model", edited(&model, 9)));
    assert_eq!(autosave.state(), failure);
    assert_eq!(autosave.flush().unwrap(), Revision(2));
    assert_eq!(autosave.state(), SaveState::Saved(Revision(2)));
    assert!(stored(&*store).authored_eq(&edited(&model, 9)).unwrap());
}

#[test]
fn a_blocked_flush_retains_only_the_latest_edit_per_model_and_stays_dirty() {
    let store = Arc::new(Flaky::default());
    let model = model();
    let (autosave, reported) = started(store.clone(), &model, NEVER);
    let second = ModelId::new("second").unwrap();
    autosave.changed(second.clone(), held("second", model.clone()));
    let (blocked, release) = store.pause_next_commit();
    std::thread::scope(|scope| {
        let first = scope.spawn(|| autosave.flush());
        blocked.recv_timeout(WAIT).unwrap();
        let bytes: Arc<[u8]> = Arc::from([1, 2, 3]);
        for nth in 1..=64 {
            for id in [m1(), second.clone()] {
                let mut next = held("edited", edited(&model, nth));
                next.files.put("trace", bytes.clone()).unwrap();
                autosave.changed(id, next);
            }
        }
        // Each snapshot owns one reference to the same bytes.
        assert_eq!(Arc::strong_count(&bytes), 3);
        autosave.removed(second.clone());
        assert_eq!(Arc::strong_count(&bytes), 2);
        release.send(()).unwrap();
        assert_eq!(first.join().unwrap().unwrap(), Revision(2));
    });

    assert_eq!(autosave.state(), SaveState::Unsaved);
    assert_eq!(
        reported.try_iter().collect::<Vec<_>>(),
        [SaveState::Unsaved]
    );
    let (_, before) = Project::open(&*store).unwrap();
    assert!(before.models.contains_key(&second));
    assert!(before.models[&m1()].model.authored_eq(&model).unwrap());

    assert_eq!(autosave.flush().unwrap(), Revision(3));
    assert_eq!(reported.try_recv().unwrap(), SaveState::Saved(Revision(3)));
    let (_, after) = Project::open(&*store).unwrap();
    assert_eq!(after.models.len(), 1);
    assert!(
        after.models[&m1()]
            .model
            .authored_eq(&edited(&model, 64))
            .unwrap()
    );
    assert!(after.models[&m1()].files.get("trace").is_some());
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

fn resident_kib() -> Option<u64> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

#[test]
#[ignore = "measures queued snapshots and edit latency with a blocked commit, run alone for process memory"]
fn edits_while_a_commit_is_blocked() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan.clm");
    let model = Model::from_clm_bytes(&std::fs::read(path).unwrap()).unwrap();
    let mut contents = Contents::of("first", model.clone());
    let second = contents.add("second", model.clone());
    let store = Arc::new(Flaky::default());
    let project = Project::create(&*store, &contents).unwrap();
    let (blocked, release) = store.pause_next_commit();
    let (states, reported) = mpsc::channel();
    let autosave = Autosave::start(
        store.clone(),
        project,
        contents,
        Timing::default(),
        move |state| {
            states.send(state.clone()).unwrap();
        },
    );
    autosave.changed(m1(), held("first", edited(&model, 1)));
    blocked.recv_timeout(WAIT).unwrap();

    let mut models = [
        (m1(), "first", edited(&model, 1)),
        (second.clone(), "second", model.clone()),
    ];
    let before = resident_kib();
    let start = Instant::now();
    let mut handoff = Vec::new();
    let mut edits = Vec::new();
    for nth in 2..=151 {
        for (id, name, live) in &mut models {
            let edit = Instant::now();
            *live = edited(live, nth);
            let send = Instant::now();
            autosave.changed(id.clone(), held(name, live.clone()));
            handoff.push(send.elapsed());
            edits.push(edit.elapsed());
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    autosave.removed(second);
    let growth = before.zip(resident_kib()).map(|(a, b)| b.saturating_sub(a));
    let stalled = start.elapsed();
    let drain = Instant::now();
    release.send(()).unwrap();
    let revision = autosave.flush().unwrap();
    let drained = drain.elapsed();
    let events: Vec<_> = reported.try_iter().collect();
    handoff.sort();
    edits.sort();
    let p95 = edits.len() * 95 / 100 - 1;
    println!(
        "{} submitted edits over {stalled:?}, RSS growth in KiB {growth:?}",
        edits.len()
    );
    println!(
        "p95 edit {:?}, p95 handoff {:?}, flush {drained:?}, reports {events:?}",
        edits[p95], handoff[p95]
    );

    assert_eq!(events, [SaveState::Unsaved, SaveState::Saved(revision)]);
    let (project, saved) = Project::open(&*store).unwrap();
    assert_eq!(revision, project.revision());
    assert_eq!(saved.models.len(), 1);
    assert!(
        saved.models[&m1()]
            .model
            .authored_eq(&edited(&model, 151))
            .unwrap()
    );
}
