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

/// Files in memory whose writes wait until the test lets them through.
#[derive(Debug, Default)]
pub struct GatedStorage {
    files: Mutex<HashMap<String, Vec<u8>>>,
    gate: Mutex<Gate>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct Gate {
    held: bool,
    waiting: usize,
}

impl GatedStorage {
    pub fn hold(&self) {
        self.gate.lock().unwrap().held = true;
    }

    pub fn release(&self) {
        self.gate.lock().unwrap().held = false;
        self.changed.notify_all();
    }

    pub fn wait_for_writer(&self) {
        let gate = self.gate.lock().unwrap();
        let (gate, _) = self
            .changed
            .wait_timeout_while(gate, HUNG, |g| g.waiting == 0)
            .unwrap();
        assert!(gate.waiting > 0, "no write reached the gate");
    }

    pub fn file(&self, key: &str) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(key).cloned()
    }
}

impl Storage for GatedStorage {
    fn read(&self, key: &str) -> io::Result<Vec<u8>> {
        self.file(key)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, key.to_owned()))
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        let mut gate = self.gate.lock().unwrap();
        gate.waiting += 1;
        self.changed.notify_all();
        let mut gate = self.changed.wait_while(gate, |g| g.held).unwrap();
        gate.waiting -= 1;
        drop(gate);
        self.files
            .lock()
            .unwrap()
            .insert(key.to_owned(), bytes.to_vec());
        Ok(())
    }
}

impl Grants for GatedStorage {
    fn grant(&self, dir: &Path) -> io::Result<PathBuf> {
        Ok(dir.to_path_buf())
    }
}

pub fn gated() -> (Arc<Editor>, Arc<GatedStorage>) {
    let storage = Arc::new(GatedStorage::default());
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
