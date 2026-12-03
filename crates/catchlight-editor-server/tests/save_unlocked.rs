#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! A save writes its bytes with the session unlocked, so edits go on while
//! the disk is slow, and what it records still names what is on disk.

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use catchlight_editor_protocol::{
    Command, Event, Kept, NodeId, NodeKindArg, Reply, Request, ResponseBody, ReviewAuthor,
    SessionId, StatusInfo, VersionInfo,
};
use catchlight_editor_server::{Attachments, Editor, KeptStore, Storage};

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

    fn entered(&self) -> usize {
        self.state.lock().unwrap().entered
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

    /// Every held write goes through, and later ones are not held.
    fn open(&self) {
        let mut state = self.state.lock().unwrap();
        state.holding = false;
        state.released = usize::MAX;
        self.changed.notify_all();
    }
}

#[derive(Debug, Default)]
struct GatedStorage {
    files: Mutex<HashMap<String, Vec<u8>>>,
    gate: Gate,
}

impl GatedStorage {
    fn get(&self, key: &str) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(key).cloned()
    }
}

impl Storage for GatedStorage {
    fn read(&self, key: &str) -> io::Result<Vec<u8>> {
        self.get(key)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, key.to_owned()))
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        if self.gate.pass() {
            return Err(io::Error::other(format!("refused {key}")));
        }
        self.files
            .lock()
            .unwrap()
            .insert(key.to_owned(), bytes.to_vec());
        Ok(())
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
    storage: Arc<GatedStorage>,
    kept: Arc<GatedKept>,
    session: SessionId,
    events: Arc<Mutex<Vec<Event>>>,
}

impl Fixture {
    fn new() -> Self {
        let storage = Arc::new(GatedStorage::default());
        let kept = Arc::new(GatedKept::default());
        let editor = Arc::new(Editor::with_storage(storage.clone()).with_kept_store(kept.clone()));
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
            storage,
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

    fn status(&self) -> StatusInfo {
        match ok(&self.editor.handle(req(Command::Status {
            session: self.session,
        }))) {
            ResponseBody::Status { status } => status.clone(),
            other => panic!("{other:?}"),
        }
    }

    fn file(&self) -> Option<String> {
        self.editor
            .with_model_status(self.session, |_, status| status.file.clone())
            .unwrap()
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
fn an_edit_proceeds_while_the_model_is_written_and_leaves_it_dirty() {
    let f = Fixture::new();
    let saved = f.edit();
    let on_disk = f.bytes();
    f.storage.gate.hold();
    let save = f.save("m.clm");
    f.storage.gate.wait_entered(1);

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
    assert!(
        matches!(edited, Reply::Ok { rev: Some(2), .. }),
        "{edited:?}"
    );
    assert!(f.status().dirty);
    assert_eq!(f.file(), None, "nothing is recorded before the bytes land");

    f.storage.gate.release();
    assert_eq!(saved_at(&save.join().unwrap()), saved);
    assert_eq!(f.storage.get("m.clm").unwrap(), on_disk);
    let status = f.status();
    assert_eq!((status.rev, status.dirty), (2, true));
    assert_eq!(f.file().as_deref(), Some("m.clm"));

    f.storage.gate.open();
    assert_eq!(saved_at(&f.save("m.clm").join().unwrap()), 2);
    assert!(!f.status().dirty);
    assert_eq!(f.storage.get("m.clm").unwrap(), f.bytes());
}

#[test]
fn saves_of_one_session_write_in_turn() {
    let f = Fixture::new();
    f.edit();
    f.storage.gate.hold();
    let first = f.save("m.clm");
    f.storage.gate.wait_entered(1);
    let second_rev = f.edit();
    let newer = f.bytes();
    let second = f.save("m.clm");

    thread::sleep(Duration::from_millis(200));
    assert_eq!(
        f.storage.gate.entered(),
        1,
        "the second save reached the disk before the first had landed"
    );
    f.storage.gate.release();
    assert_eq!(saved_at(&first.join().unwrap()), 1);
    f.storage.gate.wait_entered(2);
    f.storage.gate.release();
    assert_eq!(saved_at(&second.join().unwrap()), second_rev);

    assert_eq!(f.storage.get("m.clm").unwrap(), newer);
    assert!(!f.status().dirty);
}

#[test]
fn a_failed_write_records_nothing_and_moves_nothing() {
    let f = Fixture::new();
    f.edit();
    assert_eq!(saved_at(&f.save("a.clm").join().unwrap()), 1);
    ok(&f.save_version().join().unwrap());
    let kept = f.kept.names("a.clm");
    assert!(kept.iter().any(|n| n == "versions/1.json"), "{kept:?}");
    f.edit();
    f.take_events();

    f.storage.gate.fail(0);
    let refused = f.save("b.clm").join().unwrap();
    assert!(matches!(refused, Reply::Err { .. }), "{refused:?}");
    assert!(f.take_events().is_empty());
    let status = f.status();
    assert_eq!((status.rev, status.dirty), (2, true));
    assert_eq!(f.file().as_deref(), Some("a.clm"));
    assert_eq!(f.storage.get("b.clm"), None);
    assert!(f.kept.names("b.clm").is_empty(), "versions moved to b.clm");
    assert_eq!(f.kept.names("a.clm"), kept);

    assert_eq!(saved_at(&f.save("b.clm").join().unwrap()), 2);
    assert!(!f.status().dirty);
    assert_eq!(f.file().as_deref(), Some("b.clm"));
    assert_eq!(f.kept.names("b.clm"), kept, "versions follow the model");
    let events = f.take_events();
    assert!(
        matches!(
            events.as_slice(),
            [
                Event::ModelChanged { rev: 2, .. },
                Event::ReviewChanged { .. },
                Event::VersionsChanged { .. },
            ]
        ),
        "{events:?}"
    );
}

#[test]
fn a_session_closed_during_its_write_is_saved_all_the_same() {
    let f = Fixture::new();
    f.edit();
    let on_disk = f.bytes();
    f.storage.gate.hold();
    let save = f.save("m.clm");
    f.storage.gate.wait_entered(1);
    ok(&f
        .editor
        .handle(req(Command::SessionClose { session: f.session })));
    f.storage.gate.release();
    assert_eq!(saved_at(&save.join().unwrap()), 1);
    assert_eq!(f.storage.get("m.clm").unwrap(), on_disk);
}

#[test]
fn an_edit_proceeds_while_a_version_is_written() {
    let f = Fixture::new();
    f.edit();
    saved_at(&f.save("m.clm").join().unwrap());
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
    saved_at(&f.save("m.clm").join().unwrap());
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
    assert!(f.kept.names("m.clm").iter().any(|n| n == "versions/1.json"));
}
