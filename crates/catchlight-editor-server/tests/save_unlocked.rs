#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! A version is written with the session unlocked, so edits go on while the
//! disk is slow, and what it records still names what is on disk.

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use catchlight_editor_protocol::{
    Command, Event, Kept, NodeId, NodeKindArg, Reply, Request, ResponseBody, ReviewAuthor,
    SessionId, VersionInfo,
};
use catchlight_editor_server::{Attachments, Editor, FileStorage, KeptStore};

/// Holds each write it is told to hold until the test releases it, and fails
/// the ones it is told to fail.
#[derive(Debug, Default)]
struct Gate {
    state: Mutex<GateState>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct GateState {
    holding: bool,
    /// Writes that have reached the gate, held or not.
    entered: usize,
    released: usize,
    failing: HashSet<usize>,
}

impl Gate {
    /// Returns once the write may proceed, saying whether it is to fail.
    fn pass(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        let nth = state.entered;
        state.entered += 1;
        self.changed.notify_all();
        if state.holding {
            state = self
                .changed
                .wait_while(state, |s| s.released <= nth)
                .unwrap();
        }
        state.failing.contains(&nth)
    }

    fn hold(&self) {
        self.state.lock().unwrap().holding = true;
    }

    /// The `nth` write from now fails, counting from zero.
    fn fail(&self, nth: usize) {
        let mut state = self.state.lock().unwrap();
        let at = state.entered + nth;
        state.failing.insert(at);
    }

    fn wait_entered(&self, count: usize) {
        let state = self.state.lock().unwrap();
        let (state, _) = self
            .changed
            .wait_timeout_while(state, Duration::from_secs(20), |s| s.entered < count)
            .unwrap();
        assert!(state.entered >= count, "no write #{count} reached the gate");
    }

    fn release(&self) {
        self.state.lock().unwrap().released += 1;
        self.changed.notify_all();
    }
}

/// Gates only the writes of version records, which land after their chunks.
#[derive(Debug, Default)]
struct GatedKept {
    files: Mutex<HashMap<(String, String), Vec<u8>>>,
    gate: Gate,
}

impl GatedKept {
    fn names(&self, model: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .files
            .lock()
            .unwrap()
            .keys()
            .filter(|(m, _)| m == model)
            .map(|(_, name)| name.clone())
            .collect();
        names.sort();
        names
    }
}

impl KeptStore for GatedKept {
    fn read(&self, model: &str, name: &str) -> io::Result<Option<Vec<u8>>> {
        Ok(self
            .files
            .lock()
            .unwrap()
            .get(&(model.to_owned(), name.to_owned()))
            .cloned())
    }

    fn write(&self, model: &str, name: &str, bytes: &[u8]) -> io::Result<()> {
        let record = name.starts_with("versions/") && name.ends_with(".json");
        if record && self.gate.pass() {
            return Err(io::Error::other(format!("refused {name}")));
        }
        self.files
            .lock()
            .unwrap()
            .insert((model.to_owned(), name.to_owned()), bytes.to_vec());
        Ok(())
    }

    fn delete(&self, model: &str, name: &str) -> io::Result<()> {
        self.files
            .lock()
            .unwrap()
            .remove(&(model.to_owned(), name.to_owned()));
        Ok(())
    }
}

struct Fixture {
    editor: Arc<Editor>,
    /// Where the session's project file is.
    _dir: tempfile::TempDir,
    kept: Arc<GatedKept>,
    session: SessionId,
    events: Arc<Mutex<Vec<Event>>>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(FileStorage::new(dir.path()).unwrap());
        let kept = Arc::new(GatedKept::default());
        let editor = Arc::new(Editor::with_storage(storage).with_kept_store(kept.clone()));
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        editor
            .subscribe(Box::new(move |event| {
                sink.lock().unwrap().push(event.clone());
            }))
            .detach();
        let session = match ok(&editor.handle(req(Command::SessionNew {
            name: None,
            source: None,
        }))) {
            ResponseBody::Session { session, .. } => *session,
            other => panic!("{other:?}"),
        };
        Self {
            editor,
            _dir: dir,
            kept,
            session,
            events,
        }
    }

    fn edit(&self) -> u64 {
        match self.editor.handle(req(Command::NodeAdd {
            session: self.session,
            parent: NodeId::new("root").unwrap(),
            kind: NodeKindArg::Group,
            name: None,
            node: None,
        })) {
            Reply::Ok { rev: Some(rev), .. } => rev,
            other => panic!("{other:?}"),
        }
    }

    fn bytes(&self) -> Vec<u8> {
        self.editor.save_bytes(self.session).unwrap()
    }

    fn save(&self, path: &str) -> thread::JoinHandle<Reply> {
        let editor = self.editor.clone();
        let session = self.session;
        let path = path.to_owned();
        thread::spawn(move || {
            editor.handle(req(Command::Save {
                session,
                path: Some(path),
            }))
        })
    }

    fn save_version(&self) -> thread::JoinHandle<Reply> {
        let editor = self.editor.clone();
        let session = self.session;
        thread::spawn(move || {
            editor.handle(req(Command::VersionSave {
                session,
                label: None,
                summary: None,
                author: ReviewAuthor::Agent {
                    id: "agent:1".into(),
                    name: "agent".into(),
                },
                key: None,
            }))
        })
    }

    fn versions(&self) -> (Vec<VersionInfo>, Kept) {
        match ok(&self.editor.handle(req(Command::VersionList {
            session: self.session,
        }))) {
            ResponseBody::Versions { versions, kept, .. } => (versions.clone(), *kept),
            other => panic!("{other:?}"),
        }
    }

    fn version_bytes(&self, version: u64) -> Vec<u8> {
        let (reply, payload) = self.editor.handle_with(
            req(Command::VersionGet {
                session: self.session,
                version,
            }),
            Attachments::none(),
        );
        ok(&reply);
        payload.unwrap().bytes
    }

    fn take_events(&self) -> Vec<Event> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
}

const fn req(command: Command) -> Request {
    Request { id: 1, command }
}

fn ok(reply: &Reply) -> &ResponseBody {
    match reply {
        Reply::Ok { body, .. } => body,
        other => panic!("expected Ok, got {other:?}"),
    }
}

fn saved_at(reply: &Reply) -> u64 {
    match reply {
        Reply::Ok {
            body: ResponseBody::Saved { .. },
            rev: Some(rev),
            ..
        } => *rev,
        other => panic!("expected Saved, got {other:?}"),
    }
}

/// Fails the test rather than hang it when an edit is stuck behind a write.
fn within<R: Send + 'static>(what: &str, f: impl FnOnce() -> R + Send + 'static) -> R {
    let worker = thread::spawn(f);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !worker.is_finished() {
        assert!(Instant::now() < deadline, "{what} waited on a write");
        thread::sleep(Duration::from_millis(5));
    }
    worker.join().unwrap()
}

#[test]
fn an_edit_proceeds_while_a_version_is_written() {
    let f = Fixture::new();
    f.edit();
    saved_at(&f.save("m.clp").join().unwrap());
    let at = f.edit();
    let snapshot = f.bytes();
    f.kept.gate.hold();
    let save = f.save_version();
    f.kept.gate.wait_entered(1);

    let editor = f.editor.clone();
    let session = f.session;
    let edited = within("an edit", move || {
        editor.handle(req(Command::NodeAdd {
            session,
            parent: NodeId::new("root").unwrap(),
            kind: NodeKindArg::Group,
            name: None,
            node: None,
        }))
    });
    assert!(matches!(edited, Reply::Ok { .. }), "{edited:?}");
    assert!(
        f.versions().0.is_empty(),
        "a version is listed before it is kept"
    );

    f.kept.gate.release();
    let version = match save.join().unwrap() {
        Reply::Ok {
            body: ResponseBody::Version { version },
            rev,
            ..
        } => {
            assert_eq!(rev, Some(at));
            version
        }
        other => panic!("{other:?}"),
    };
    assert_eq!((version.version, version.rev), (1, at));
    let (versions, kept) = f.versions();
    assert_eq!(versions.len(), 1);
    assert_eq!(kept, Kept::Stored);
    assert_eq!(f.version_bytes(1), snapshot);
    assert!(
        f.take_events()
            .iter()
            .any(|e| matches!(e, Event::VersionsChanged { .. }))
    );
}

#[test]
fn a_version_the_store_refuses_is_not_kept() {
    let f = Fixture::new();
    f.edit();
    saved_at(&f.save("m.clp").join().unwrap());
    f.take_events();
    f.kept.gate.fail(0);
    let refused = f.save_version().join().unwrap();
    assert!(matches!(refused, Reply::Err { .. }), "{refused:?}");
    assert!(f.versions().0.is_empty());
    assert!(f.take_events().is_empty());

    let version = match ok(&f.save_version().join().unwrap()) {
        ResponseBody::Version { version } => version.version,
        other => panic!("{other:?}"),
    };
    assert_eq!(version, 1);
    assert!(f.kept.names("m.clp").iter().any(|n| n == "versions/1.json"));
}
