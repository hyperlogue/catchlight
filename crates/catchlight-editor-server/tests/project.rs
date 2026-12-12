//! A session kept in a Project: saved as it is edited, written by one
//! program at a time, and read by the rest.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use catchlight_core::Model;
use catchlight_editor_protocol::*;
use catchlight_editor_server::{Editor, FileStorage};
use catchlight_project::{
    Change, Contents, MemoryStore, Project, ProjectStore, Query, Revision, StoreError,
};
use catchlight_project_sqlite::ClpFile;

fn editor(dir: &Path) -> Editor {
    Editor::with_storage(Arc::new(FileStorage::new(dir).unwrap()))
}

fn send(editor: &Editor, command: Command) -> Reply {
    editor.handle(Request { id: 1, command })
}

fn ok(reply: Reply) -> ResponseBody {
    match reply {
        Reply::Ok { body, .. } => body,
        other => panic!("{other:?}"),
    }
}

fn refused(reply: Reply) -> (ErrorCode, String) {
    match reply {
        Reply::Err { code, message, .. } => (code, message),
        other => panic!("{other:?}"),
    }
}

fn session(body: ResponseBody) -> SessionId {
    match body {
        ResponseBody::Session { session, .. } | ResponseBody::SessionFork { session, .. } => {
            session
        }
        other => panic!("{other:?}"),
    }
}

fn new_session(editor: &Editor, name: &str) -> SessionId {
    session(ok(send(
        editor,
        Command::SessionNew {
            name: Some(name.into()),
            source: None,
        },
    )))
}

fn open(editor: &Editor, path: &str, unlocked: bool) -> SessionId {
    session(ok(send(
        editor,
        Command::SessionOpen {
            path: path.into(),
            unlocked,
        },
    )))
}

fn add_group(editor: &Editor, session: SessionId, name: &str) -> Reply {
    let root = match ok(send(editor, Command::NodeTree { session })) {
        ResponseBody::Tree { root } => root.id,
        other => panic!("{other:?}"),
    };
    send(
        editor,
        Command::NodeAdd {
            session,
            parent: root,
            kind: NodeKindArg::Group,
            name: Some(name.into()),
            node: None,
        },
    )
}

fn save(editor: &Editor, session: SessionId, path: Option<&str>) -> Reply {
    send(
        editor,
        Command::Save {
            session,
            path: path.map(Into::into),
        },
    )
}

fn close(editor: &Editor, session: SessionId, force: bool) -> Reply {
    send(editor, Command::SessionClose { session, force })
}

fn listed(editor: &Editor) -> Vec<SessionInfo> {
    match ok(send(editor, Command::SessionList)) {
        ResponseBody::Sessions { sessions, .. } => sessions,
        other => panic!("{other:?}"),
    }
}

fn info(editor: &Editor, session: SessionId) -> SessionInfo {
    listed(editor)
        .into_iter()
        .find(|info| info.session == session)
        .unwrap()
}

/// The names of the groups under each model's root, as the file holds them.
fn in_file(path: &Path) -> Vec<Vec<String>> {
    let file = ClpFile::open_read_only(path).unwrap();
    let (_, contents) = Project::open(&file).unwrap();
    contents
        .models
        .values()
        .map(|held| groups(&held.model))
        .collect()
}

fn groups(model: &Model) -> Vec<String> {
    let root = model.node(model.root().unwrap()).unwrap();
    root.children()
        .iter()
        .map(|id| model.node(id).unwrap().properties.name.to_string())
        .collect()
}

fn until(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_session_given_a_place_is_saved_there_as_it_is_edited() {
    let dir = tempfile::tempdir().unwrap();
    let ed = editor(dir.path());
    let s = new_session(&ed, "t");
    assert!(!info(&ed, s).dirty);
    ok(add_group(&ed, s, "a"));
    assert!(info(&ed, s).dirty);
    assert_eq!(refused(save(&ed, s, None)).0, ErrorCode::NoSavePath);
    let (code, message) = refused(save(&ed, s, Some("p.clm")));
    assert_eq!(code, ErrorCode::BadRequest);
    assert!(message.contains("clm_export"), "{message}");

    let heard = Arc::new(Mutex::new(Vec::new()));
    let sink = heard.clone();
    ed.subscribe(Box::new(move |event| {
        sink.lock().unwrap().push(event.clone());
    }))
    .detach();
    assert!(matches!(
        ok(save(&ed, s, Some("p.clp"))),
        ResponseBody::Saved { path } if path == "p.clp"
    ));
    let placed = info(&ed, s);
    assert_eq!(placed.file.as_deref(), Some("p.clp"));
    assert!(!placed.dirty);
    assert_eq!(in_file(&dir.path().join("p.clp")), [["a"]]);
    assert!(
        heard
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, Event::ModelChanged { session, .. } if *session == s)),
        "a save is told to whoever shows whether the session is dirty"
    );

    // No save is asked for from here on.
    heard.lock().unwrap().clear();
    ok(add_group(&ed, s, "b"));
    assert!(info(&ed, s).dirty, "dirty as soon as the edit is made");
    until("the edit is saved", || !info(&ed, s).dirty);
    assert_eq!(in_file(&dir.path().join("p.clp")), [["a", "b"]]);
    assert!(
        heard
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, Event::SessionsChanged)),
        "and so is a save nobody asked for"
    );

    // Asking waits for the save rather than for its own time.
    ok(add_group(&ed, s, "c"));
    assert!(matches!(
        ok(save(&ed, s, None)),
        ResponseBody::Saved { path } if path == "p.clp"
    ));
    assert_eq!(in_file(&dir.path().join("p.clp")), [["a", "b", "c"]]);

    // Undo is an edit like any other.
    let rev = info(&ed, s).rev;
    ok(send(
        &ed,
        Command::Undo {
            session: s,
            if_rev: rev,
        },
    ));
    ok(save(&ed, s, None));
    assert_eq!(in_file(&dir.path().join("p.clp")), [["a", "b"]]);
}

#[test]
fn closing_saves_and_lets_go_of_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let ed = editor(dir.path());
    let s = new_session(&ed, "t");
    ok(save(&ed, s, Some("p.clp")));
    assert!(matches!(
        ClpFile::open(&path),
        Err(StoreError::Locked { .. })
    ));
    ok(add_group(&ed, s, "a"));
    ok(close(&ed, s, false));
    assert_eq!(names(dir.path()), ["p.clp"]);
    assert_eq!(in_file(&path), [["a"]]);

    let again = open(&ed, "p.clp", false);
    let opened = info(&ed, again);
    assert_eq!(opened.title, "t");
    assert_eq!(opened.file.as_deref(), Some("p.clp"));
    assert!(!opened.dirty && opened.read_only.is_none());
    assert_eq!(
        open(&ed, "p.clp", false),
        again,
        "one session for one model of one file"
    );
    ok(add_group(&ed, again, "b"));
    ok(save(&ed, again, None));
    assert_eq!(in_file(&path), [["a", "b"]]);
}

#[test]
fn a_clm_opens_to_be_looked_at_and_forks_to_be_edited() {
    let dir = tempfile::tempdir().unwrap();
    let ed = editor(dir.path());
    let s = new_session(&ed, "t");
    ok(add_group(&ed, s, "a"));
    let (code, _) = refused(send(
        &ed,
        Command::ExportClm {
            session: s,
            path: "out.clp".into(),
        },
    ));
    assert_eq!(code, ErrorCode::BadRequest);
    ok(send(
        &ed,
        Command::ExportClm {
            session: s,
            path: "out.clm".into(),
        },
    ));
    assert!(info(&ed, s).dirty, "an export is not a save");
    let written = Model::from_clm_bytes(&std::fs::read(dir.path().join("out.clm")).unwrap());
    assert_eq!(groups(&written.unwrap()), ["a"]);

    let shown = open(&ed, "out.clm", false);
    let shown_info = info(&ed, shown);
    assert_eq!(shown_info.read_only, Some(ReadOnly::Model));
    assert!(!shown_info.dirty);
    let (code, message) = refused(add_group(&ed, shown, "b"));
    assert_eq!(code, ErrorCode::ReadOnly);
    assert!(message.contains("fork"), "{message}");
    assert_eq!(refused(save(&ed, shown, None)).0, ErrorCode::ReadOnly);

    let fork = session(ok(send(
        &ed,
        Command::SessionFork {
            session: shown,
            if_rev: 0,
            name: None,
        },
    )));
    assert_eq!(info(&ed, fork).read_only, None);
    ok(add_group(&ed, fork, "b"));
    ok(save(&ed, fork, Some("fork.clp")));
    assert_eq!(in_file(&dir.path().join("fork.clp")), [["a", "b"]]);

    // Given a place, what was only shown is a Project like any other.
    ok(save(&ed, shown, Some("shown.clp")));
    assert_eq!(info(&ed, shown).read_only, None);
    ok(add_group(&ed, shown, "c"));
    ok(save(&ed, shown, None));
    assert_eq!(in_file(&dir.path().join("shown.clp")), [["a", "c"]]);
}

#[test]
fn a_project_written_elsewhere_opens_to_be_read_until_it_is_taken_over() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let elsewhere = ClpFile::create(&path).unwrap();
    Project::create(&elsewhere, &Contents::of("t", Model::new())).unwrap();

    let ed = editor(dir.path());
    let reading = open(&ed, "p.clp", false);
    let Some(ReadOnly::OpenElsewhere { holder }) = info(&ed, reading).read_only else {
        panic!("{:?}", info(&ed, reading));
    };
    if cfg!(unix) {
        assert!(holder.contains("process"), "{holder}");
    }
    let (code, message) = refused(add_group(&ed, reading, "a"));
    assert_eq!(code, ErrorCode::ReadOnly);
    assert!(message.contains("open to write elsewhere"), "{message}");
    assert_eq!(open(&ed, "p.clp", false), reading);

    let writing = open(&ed, "p.clp", true);
    assert_ne!(writing, reading);
    assert_eq!(listed(&ed).len(), 1, "the session that only read is closed");
    ok(add_group(&ed, writing, "a"));
    ok(save(&ed, writing, None));
    assert_eq!(in_file(&path), [["a"]]);

    // The program taken over from finds out when it next writes.
    assert!(matches!(
        elsewhere.commit(Revision(1), &[]),
        Err(StoreError::Conflict { .. })
    ));
}

#[test]
fn a_save_that_fails_is_told_and_keeps_the_session_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let ed = editor(dir.path());
    let s = new_session(&ed, "t");
    ok(save(&ed, s, Some("p.clp")));

    // Another writer got past the lock and moved the file on.
    let other = ClpFile::open_unlocked(&path).unwrap();
    let at = other.read(&[]).unwrap().revision;
    other
        .commit(
            at,
            &[Change::Put(catchlight_project::Record {
                collection: "other".into(),
                key: "k".into(),
                value: b"v".to_vec(),
            })],
        )
        .unwrap();

    ok(add_group(&ed, s, "a"));
    let (code, message) = refused(save(&ed, s, None));
    assert_eq!(code, ErrorCode::Io);
    assert!(message.contains("revision"), "{message}");
    let failed = info(&ed, s);
    assert!(failed.dirty);
    assert!(
        failed
            .save_problem
            .is_some_and(|why| why.contains("revision"))
    );

    assert_eq!(refused(close(&ed, s, false)).0, ErrorCode::Io);
    assert_eq!(listed(&ed).len(), 1);
    // What the file would not take can still be kept somewhere else.
    ok(save(&ed, s, Some("rescued.clp")));
    assert!(!info(&ed, s).dirty);
    assert_eq!(in_file(&dir.path().join("rescued.clp")), [["a"]]);
    ok(close(&ed, s, false));
}

#[test]
fn every_model_of_a_project_is_a_session_and_they_move_together() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    {
        let file = ClpFile::create(&path).unwrap();
        let mut contents = Contents::default();
        contents.add("first", Model::new());
        contents.add("second", Model::new());
        Project::create(&file, &contents).unwrap();
    }
    let ed = editor(dir.path());
    let first = open(&ed, "p.clp", false);
    let sessions = listed(&ed);
    assert_eq!(sessions.len(), 2);
    assert!(sessions.iter().all(|s| s.file.as_deref() == Some("p.clp")));
    let second = sessions
        .iter()
        .find(|s| s.session != first)
        .unwrap()
        .session;
    let titles: Vec<&str> = sessions.iter().map(|s| s.title.as_str()).collect();
    assert!(
        titles.contains(&"first") && titles.contains(&"second"),
        "{titles:?}"
    );

    ok(add_group(&ed, second, "b"));
    ok(save(&ed, first, None));
    let held = in_file(&path);
    assert_eq!(held.iter().filter(|groups| groups.is_empty()).count(), 1);
    assert_eq!(held.iter().filter(|groups| **groups == ["b"]).count(), 1);

    // A new place takes the whole Project and both of its sessions.
    ok(save(&ed, second, Some("q.clp")));
    assert!(
        listed(&ed)
            .iter()
            .all(|s| s.file.as_deref() == Some("q.clp"))
    );
    drop(ClpFile::open(&path).unwrap());
    ok(add_group(&ed, first, "a"));
    ok(save(&ed, first, None));
    assert_eq!(in_file(&dir.path().join("q.clp")).concat().len(), 2);
    assert_eq!(
        in_file(&path).concat(),
        ["b"],
        "the old file stays as it was"
    );

    // The file is held for as long as any of its sessions is open.
    ok(close(&ed, first, false));
    assert!(matches!(
        ClpFile::open(dir.path().join("q.clp")),
        Err(StoreError::Locked { .. })
    ));
    ok(close(&ed, second, false));
    drop(ClpFile::open(dir.path().join("q.clp")).unwrap());

    // A file nothing has open is replaced by a save to its name.
    let u = new_session(&ed, "u");
    ok(save(&ed, u, Some("p.clp")));
    assert_eq!(in_file(&path), [Vec::<String>::new()]);
    // One that a session here has open is not.
    let (code, message) = refused(save(&ed, new_session(&ed, "v"), Some("p.clp")));
    assert_eq!(code, ErrorCode::BadRequest);
    assert!(message.contains("open in this editor"), "{message}");
}

/// What a host that owns the store does with a plan.
fn pump(editor: &Editor, key: &str, store: &dyn ProjectStore) -> bool {
    let Some(plan) = editor.project_plan(key).unwrap() else {
        return false;
    };
    for (hash, bytes) in &plan.blobs {
        store.put_blob(*hash, bytes).unwrap();
    }
    let revision = store
        .commit(Revision(plan.expected), &plan.changes)
        .unwrap();
    editor.project_saved(key, revision.0);
    true
}

fn open_pumped(
    editor: &Editor,
    key: &str,
    store: &dyn ProjectStore,
    elsewhere: Option<&str>,
) -> SessionId {
    let snapshot = store.read(&Editor::project_queries()).unwrap();
    let blobs: HashMap<_, _> = Editor::project_blobs(&snapshot)
        .unwrap()
        .into_iter()
        .map(|hash| (hash, store.get_blob(hash, None).unwrap()))
        .collect();
    editor
        .open_project_pumped(key, snapshot, &blobs, elsewhere.map(Into::into))
        .unwrap()
}

#[test]
fn a_host_that_owns_the_store_is_handed_what_to_write() {
    let store = MemoryStore::default();
    let ed = Editor::new().with_pumped_projects();
    let s = new_session(&ed, "t");
    ok(add_group(&ed, s, "a"));
    assert_eq!(
        ed.project_plan("lib/t.clp")
            .unwrap()
            .map(|plan| plan.expected),
        None
    );
    ok(save(&ed, s, Some("lib/t.clp")));
    assert!(
        info(&ed, s).dirty,
        "nothing is written until the host writes it"
    );
    assert_eq!(refused(save(&ed, s, None)).0, ErrorCode::Io);
    assert_eq!(refused(close(&ed, s, false)).0, ErrorCode::Io);

    assert!(pump(&ed, "lib/t.clp", &store));
    assert!(!info(&ed, s).dirty);
    assert!(!pump(&ed, "lib/t.clp", &store), "nothing more to write");
    ok(save(&ed, s, None));

    // An edit made while a plan is out waits for the next one.
    ok(add_group(&ed, s, "b"));
    let plan = ed.project_plan("lib/t.clp").unwrap().unwrap();
    ok(add_group(&ed, s, "c"));
    assert!(ed.project_plan("lib/t.clp").unwrap().is_none());
    ed.project_failed("lib/t.clp", "the disk is full".into());
    let failed = info(&ed, s);
    assert!(failed.dirty);
    assert_eq!(failed.save_problem.as_deref(), Some("the disk is full"));
    let (_, message) = refused(save(&ed, s, None));
    assert!(message.contains("the disk is full"), "{message}");
    drop(plan);
    assert!(pump(&ed, "lib/t.clp", &store));
    let saved = info(&ed, s);
    assert!(!saved.dirty && saved.save_problem.is_none());

    let other = Editor::new().with_pumped_projects();
    let opened = open_pumped(&other, "lib/t.clp", &store, None);
    assert_eq!(open_pumped(&other, "lib/t.clp", &store, None), opened);
    assert_eq!(other.with_model(opened, groups).unwrap(), ["a", "b", "c"]);
    assert_eq!(info(&other, opened).title, "t");
    ok(add_group(&other, opened, "d"));
    assert!(pump(&other, "lib/t.clp", &store));

    let reader = Editor::new().with_pumped_projects();
    let reading = open_pumped(&reader, "lib/t.clp", &store, Some("another tab"));
    assert_eq!(
        reader.with_model(reading, groups).unwrap(),
        ["a", "b", "c", "d"]
    );
    assert_eq!(
        info(&reader, reading).read_only,
        Some(ReadOnly::OpenElsewhere {
            holder: "another tab".into()
        })
    );
    assert_eq!(
        refused(add_group(&reader, reading, "e")).0,
        ErrorCode::ReadOnly
    );
    assert_eq!(
        open_pumped(&reader, "lib/t.clp", &store, Some("another tab")),
        reading
    );
    assert_eq!(
        store.read(&[Query::all("models")]).unwrap().records.len(),
        1
    );

    // It is the host that opens projects, not a command.
    let (code, _) = refused(send(
        &reader,
        Command::SessionOpen {
            path: "lib/u.clp".into(),
            unlocked: false,
        },
    ));
    assert_eq!(code, ErrorCode::BadRequest);

    // Once the host can write it, the sessions that only read make way.
    let writing = open_pumped(&reader, "lib/t.clp", &store, None);
    assert_ne!(writing, reading);
    assert_eq!(listed(&reader).len(), 1);
    assert_eq!(reader.open_projects(), ["lib/t.clp"]);
    ok(add_group(&reader, writing, "e"));
    assert!(pump(&reader, "lib/t.clp", &store));
    ok(close(&reader, writing, false));
    assert!(reader.open_projects().is_empty());
}
