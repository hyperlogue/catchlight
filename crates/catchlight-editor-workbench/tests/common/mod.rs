//! A real host in this process, temporary folders, a hand-moved clock and a
//! waker that counts.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::panic,
    reason = "each test binary uses its own share of these helpers, and a test aborts on a broken fixture"
)]

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use catchlight_editor_protocol::{
    Command, NodeId, NodeKindArg, ParamId, Reply, Request, ResponseBody, SessionId,
};
use catchlight_editor_server::{Editor, GrantedStorage, NoKeptStore, Storage};
use catchlight_editor_workbench::{Clock, Grants, Waker, Workbench};

/// How long a helper waits before calling a job hung. Only a guard against
/// a hang: a loaded machine or a slow CI runner can take many times longer
/// than an idle one, so it is minutes, never seconds.
pub const HUNG: Duration = Duration::from_secs(600);

#[derive(Debug)]
pub struct ManualClock(Mutex<Instant>);

impl ManualClock {
    pub fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(Instant::now())))
    }

    pub fn advance(&self, by: Duration) {
        *self.0.lock().unwrap() += by;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        *self.0.lock().unwrap()
    }
}

/// Counts wakes, and lets a test wait for the next.
#[derive(Debug, Default)]
pub struct Wakes {
    count: Mutex<u64>,
    woken: Condvar,
}

impl Wakes {
    pub fn count(&self) -> u64 {
        *self.count.lock().unwrap()
    }

    fn waker(self: &Arc<Self>) -> Waker {
        let wakes = self.clone();
        Arc::new(move || {
            *wakes.count.lock().unwrap() += 1;
            wakes.woken.notify_all();
        })
    }

    fn wait_past(&self, seen: u64, timeout: Duration) {
        let count = self.count.lock().unwrap();
        let _ = self
            .woken
            .wait_timeout_while(count, timeout, |count| *count <= seen)
            .unwrap();
    }
}

pub struct Bench {
    pub workbench: Workbench,
    pub host: Arc<Editor>,
    pub wakes: Arc<Wakes>,
    pub clock: Arc<ManualClock>,
}

impl Bench {
    pub fn over(host: Arc<Editor>, grants: Arc<dyn Grants>) -> Self {
        let wakes = Arc::new(Wakes::default());
        let clock = ManualClock::new();
        let workbench = Workbench::new(host.clone(), grants, clock.clone(), wakes.waker());
        Self {
            workbench,
            host,
            wakes,
            clock,
        }
    }

    /// Pumps until no job runs.
    pub fn settle(&mut self) {
        let deadline = Instant::now() + HUNG;
        loop {
            let seen = self.wakes.count();
            self.workbench.pump();
            if self.workbench.jobs().is_empty() {
                return;
            }
            if Instant::now() >= deadline {
                let running: Vec<String> = self
                    .workbench
                    .jobs()
                    .iter()
                    .map(|job| format!("{:?} \"{}\"", job.kind, job.label))
                    .collect();
                panic!("jobs hung for {HUNG:?}: {}", running.join(", "));
            }
            self.wakes.wait_past(seen, Duration::from_millis(100));
        }
    }

    /// As an agent would: the host called directly on another thread.
    pub fn agent(&self, command: Command) -> Reply {
        let host = self.host.clone();
        std::thread::spawn(move || host.handle(Request { id: 9000, command }))
            .join()
            .unwrap()
    }
}

/// Opens a `.clm` model, which shows read-only, and takes "Edit a copy":
/// the copy, shown in its place and kept nowhere.
pub fn open_copy(bench: &mut Bench, path: &Path) -> SessionId {
    bench.workbench.open_file(path).unwrap();
    bench.settle();
    let shown = bench.workbench.active().unwrap();
    bench.workbench.edit_copy(shown).unwrap()
}

/// Pumps until `done`, as a Project's save lands in its own time.
pub fn until(bench: &mut Bench, what: &str, done: impl Fn(&Workbench) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let seen = bench.wakes.count();
        bench.workbench.pump();
        if done(&bench.workbench) {
            return;
        }
        assert!(Instant::now() < deadline, "{what}");
        bench.wakes.wait_past(seen, Duration::from_millis(50));
    }
}

/// The groups under each model's root in the Project at `path`, as the
/// file holds them.
pub fn groups_in(path: &Path) -> Vec<Vec<String>> {
    let file = catchlight_project_sqlite::ClpFile::open_read_only(path).unwrap();
    let (_, contents) = catchlight_project::Project::open(&file).unwrap();
    contents
        .models
        .values()
        .map(|held| {
            let model = &held.model;
            let root = model.node(model.root().unwrap()).unwrap();
            root.children()
                .iter()
                .map(|id| model.node(id).unwrap().properties.name.to_string())
                .collect()
        })
        .collect()
}

/// An empty model file at `path`.
pub fn model_file(path: &Path) {
    std::fs::write(path, catchlight_core::Model::new().to_clm_bytes().unwrap()).unwrap();
}

pub fn body(reply: Reply) -> ResponseBody {
    match reply {
        Reply::Ok { body, .. } => body,
        other => panic!("expected Ok, got {other:?}"),
    }
}

pub fn root(workbench: &Workbench, session: SessionId) -> NodeId {
    workbench
        .replica(session)
        .unwrap()
        .model()
        .root()
        .unwrap()
        .clone()
}

pub fn add_group(session: SessionId, parent: NodeId, name: &str) -> Command {
    Command::NodeAdd {
        session,
        parent,
        kind: NodeKindArg::Group,
        name: Some(name.into()),
        node: None,
    }
}

pub fn add_param(workbench: &mut Workbench, session: SessionId) -> ParamId {
    match workbench
        .send(Command::ParamAdd {
            session,
            name: "Angle".into(),
            min: -1.0,
            max: 1.0,
            default: 0.0,
            param: None,
        })
        .unwrap()
        .body
    {
        ResponseBody::Param { param } => param,
        other => panic!("expected Param, got {other:?}"),
    }
}

/// Files in memory, with no file a `.clp` Project could be kept in.
#[derive(Debug, Default)]
pub struct MemoryStorage {
    files: Mutex<HashMap<String, Vec<u8>>>,
}

impl MemoryStorage {
    pub fn file(&self, key: &str) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(key).cloned()
    }
}

impl Storage for MemoryStorage {
    fn read(&self, key: &str) -> io::Result<Vec<u8>> {
        self.file(key)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, key.to_owned()))
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        self.files
            .lock()
            .unwrap()
            .insert(key.to_owned(), bytes.to_vec());
        Ok(())
    }
}

impl Grants for MemoryStorage {
    fn grant(&self, dir: &Path) -> io::Result<PathBuf> {
        Ok(dir.to_path_buf())
    }
}

pub fn gated() -> (Arc<Editor>, Arc<MemoryStorage>) {
    let storage = Arc::new(MemoryStorage::default());
    let host = Editor::with_storage(storage.clone()).with_kept_store(Arc::new(NoKeptStore));
    (Arc::new(host), storage)
}

pub fn granted(root: &Path) -> (Arc<Editor>, Arc<GrantedStorage>) {
    let storage = Arc::new(GrantedStorage::new(root).unwrap());
    let host = Editor::with_storage(storage.clone()).with_kept_store(Arc::new(NoKeptStore));
    (Arc::new(host), storage)
}

/// A host with no root, as the native Editor runs one: it reads only what
/// is granted.
pub fn unrooted() -> (Arc<Editor>, Arc<GrantedStorage>) {
    let storage = Arc::new(GrantedStorage::unrooted());
    let host = Editor::with_storage(storage.clone()).with_kept_store(Arc::new(NoKeptStore));
    (Arc::new(host), storage)
}
