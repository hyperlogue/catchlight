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
use catchlight_project_file::ClpFile;

fn editor(dir: &Path) -> Editor {
    Editor::with_storage(Arc::new(FileStorage::new(dir).unwrap()))
}

fn send(editor: &Editor, command: Command) -> Reply {
    editor.handle(Request::new(1, command))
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
fn an_untouched_legacy_project_is_upgraded_on_save_but_not_on_close() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.clp");
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/projects/single-model-v1.clp");
    std::fs::copy(fixture, &path).unwrap();
    let ed = editor(dir.path());
    let session = open(&ed, "old.clp", false);
    assert!(!info(&ed, session).dirty);
    ok(close(&ed, session, false));
    let read = || {
        Project::open(&ClpFile::open_read_only(&path).unwrap())
            .unwrap()
            .0
    };
    assert!(read().needs_migration());

    let session = open(&ed, "old.clp", false);
    ok(save(&ed, session, None));
    assert!(!read().needs_migration());
    ok(save(&ed, session, None));
    assert_eq!(read().revision(), Revision(2));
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

/// The paths the file holds for each model, as kept beside it.
fn kept_names(path: &Path) -> Vec<String> {
    let file = ClpFile::open_read_only(path).unwrap();
    let (_, contents) = Project::open(&file).unwrap();
    contents
        .models
        .values()
        .flat_map(|held| held.files.names().map(str::to_owned).collect::<Vec<_>>())
        .collect()
}

#[test]
fn an_agent_s_edits_and_versions_reach_the_file_with_no_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let ed = editor(dir.path());
    let s = new_session(&ed, "t");
    ok(save(&ed, s, Some("p.clp")));
    let agent = EditStamp {
        author: Some(ReviewAuthor::Agent {
            id: "claude:1".into(),
            name: "claude".into(),
        }),
        note: Some("add a cape".into()),
    };
    let root = match ok(send(&ed, Command::NodeTree { session: s })) {
        ResponseBody::Tree { root } => root.id,
        other => panic!("{other:?}"),
    };
    ok(ed.handle(
        Request::new(
            1,
            Command::NodeAdd {
                session: s,
                parent: root,
                kind: NodeKindArg::Group,
                name: Some("cape".into()),
                node: None,
            },
        )
        .stamped(agent),
    ));
    let version = save_version(&ed, s, "round 1");

    // Nobody saves or closes: the session stays open, holding the file.
    until("the agent's edit and version are in the file", || {
        in_file(&path) == [["cape"]]
            && kept_names(&path).contains(&format!("versions/{}.json", version.version))
    });
    assert!(!info(&ed, s).dirty);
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
            textures: ExportTextures::Original,
            version: None,
        },
    ));
    assert_eq!(code, ErrorCode::BadRequest);
    ok(send(
        &ed,
        Command::ExportClm {
            session: s,
            path: "out.clm".into(),
            textures: ExportTextures::Original,
            version: None,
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
}

#[test]
fn a_new_project_or_a_copy_never_replaces_an_existing_destination() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let ed = editor(dir.path());
    let original = new_session(&ed, "original");
    ok(add_group(&ed, original, "keep"));
    ok(save(&ed, original, Some("p.clp")));

    let other = new_session(&ed, "other");
    let (code, message) = refused(save(&ed, other, Some("p.clp")));
    assert_eq!(code, ErrorCode::BadRequest);
    assert!(message.contains("open in this editor"), "{message}");
    ok(close(&ed, original, false));

    let before = std::fs::read(&path).unwrap();
    let (code, message) = refused(save(&ed, other, Some("p.clp")));
    assert_eq!(code, ErrorCode::BadRequest);
    assert!(message.contains("already exists"), "{message}");
    assert!(info(&ed, other).file.is_none());
    ok(save(&ed, other, Some("q.clp")));
    ok(add_group(&ed, other, "new"));
    ok(save(&ed, other, Some("q.clp")));
    assert_eq!(in_file(&dir.path().join("q.clp")).concat(), ["new"]);

    let reader = ClpFile::open_read_only(&path).unwrap();
    assert_eq!(
        refused(save(&ed, other, Some("p.clp"))).0,
        ErrorCode::BadRequest
    );
    assert_eq!(info(&ed, other).file.as_deref(), Some("q.clp"));
    drop(reader);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(in_file(&path).concat(), ["keep"]);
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
    assert_eq!(info(&reader, writing).file.as_deref(), Some("lib/t.clp"));
    ok(add_group(&reader, writing, "e"));
    assert!(pump(&reader, "lib/t.clp", &store));
    ok(close(&reader, writing, false));
    assert!(listed(&reader).is_empty());
}

/// Larger than a file kept inline in a project, so it is kept as a blob.
fn picture(seed: u8) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend((0..40_000u32).map(|i| (i as u8).wrapping_mul(seed)));
    png
}

/// A thread on the model whose one comment says `body` and shows `image`;
/// returns the image's Id.
fn comment_with(editor: &Editor, session: SessionId, body: &str, image: Vec<u8>) -> u64 {
    let attachments: catchlight_editor_server::Attachments =
        std::iter::once(("image".to_owned(), image)).collect();
    let (reply, _) = editor.handle_with(
        Request::new(1, Command::ReviewImageAdd { session }),
        attachments,
    );
    let ResponseBody::ReviewImage { image } = ok(reply) else {
        panic!("no image");
    };
    ok(send(
        editor,
        Command::ReviewThreadAdd {
            session,
            target: ReviewTarget::Model,
            author: ReviewAuthor::Agent {
                id: "claude:1".into(),
                name: "claude".into(),
            },
            body: body.into(),
            pose: Vec::new(),
            images: vec![image.image],
            key: None,
            version: None,
            place: None,
            options: Vec::new(),
        },
    ));
    image.image
}

fn review(editor: &Editor, session: SessionId) -> Review {
    match ok(send(editor, Command::ReviewGet { session })) {
        ResponseBody::Review { review } => review,
        other => panic!("{other:?}"),
    }
}

fn image_bytes(editor: &Editor, session: SessionId, image: u64) -> Vec<u8> {
    let (reply, payload) = editor.handle_with(
        Request::new(1, Command::ReviewImageGet { session, image }),
        catchlight_editor_server::Attachments::none(),
    );
    ok(reply);
    payload.unwrap().bytes
}

fn save_version(editor: &Editor, session: SessionId, label: &str) -> VersionInfo {
    match ok(send(
        editor,
        Command::VersionSave {
            session,
            label: Some(label.into()),
            summary: None,
            author: ReviewAuthor::Agent {
                id: "claude:1".into(),
                name: "claude".into(),
            },
            key: None,
        },
    )) {
        ResponseBody::Version { version } => version,
        other => panic!("{other:?}"),
    }
}

fn versions(editor: &Editor, session: SessionId) -> (Vec<VersionInfo>, Kept) {
    match ok(send(editor, Command::VersionList { session })) {
        ResponseBody::Versions { versions, kept, .. } => (versions, kept),
        other => panic!("{other:?}"),
    }
}

fn version_bytes(editor: &Editor, session: SessionId, version: u64) -> Vec<u8> {
    let (reply, payload) = editor.handle_with(
        Request::new(1, Command::VersionGet { session, version }),
        catchlight_editor_server::Attachments::none(),
    );
    ok(reply);
    payload.unwrap().bytes
}

/// Every session of the project at `key`, by title.
fn opened_by_title(editor: &Editor, key: &str) -> HashMap<String, SessionId> {
    open(editor, key, false);
    listed(editor)
        .into_iter()
        .filter(|info| info.file.as_deref() == Some(key))
        .map(|info| (info.title, info.session))
        .collect()
}

/// What each model of a project kept, as a fresh editor reads it back.
struct KeptBack {
    body: String,
    image: Vec<u8>,
    version: VersionInfo,
    version_bytes: Vec<u8>,
}

fn kept_of(editor: &Editor, session: SessionId) -> KeptBack {
    let review = review(editor, session);
    assert_eq!(review.kept, Kept::Stored);
    let [thread] = review.threads.as_slice() else {
        panic!("{:?}", review.threads);
    };
    let comment = &thread.comments[0];
    let (versions, kept) = versions(editor, session);
    assert_eq!(kept, Kept::Stored);
    let [version] = versions.as_slice() else {
        panic!("{versions:?}");
    };
    KeptBack {
        body: comment.body.clone(),
        image: image_bytes(editor, session, comment.images[0].image),
        version: version.clone(),
        version_bytes: version_bytes(editor, session, version.version),
    }
}

#[test]
fn each_model_keeps_its_own_review_and_versions_in_the_project_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    {
        let file = ClpFile::create(&path).unwrap();
        let mut contents = Contents::default();
        contents.add("first", Model::new());
        contents.add("second", Model::new());
        Project::create(&file, &contents).unwrap();
    }
    let mut saved = HashMap::new();
    {
        let ed = editor(dir.path());
        let sessions = opened_by_title(&ed, "p.clp");
        for (seed, title) in [(3, "first"), (5, "second")] {
            let session = sessions[title];
            ok(add_group(&ed, session, title));
            comment_with(&ed, session, &format!("on {title}"), picture(seed));
            let version = save_version(&ed, session, title);
            let bytes = version_bytes(&ed, session, version.version);
            saved.insert(title, (picture(seed), version, bytes));
        }
        for session in sessions.values() {
            ok(close(&ed, *session, false));
        }
    }

    let check = || {
        let ed = editor(dir.path());
        let sessions = opened_by_title(&ed, "p.clp");
        for (title, (image, version, bytes)) in &saved {
            let kept = kept_of(&ed, sessions[*title]);
            assert_eq!(kept.body, format!("on {title}"));
            assert_eq!(&kept.image, image, "{title}");
            assert_eq!(&kept.version, version, "{title}");
            assert_eq!(&kept.version_bytes, bytes, "{title}");
        }
        for session in sessions.values() {
            ok(close(&ed, *session, false));
        }
    };
    check();

    // What review and versions keep is named, so it is no garbage.
    let file = ClpFile::open(&path).unwrap();
    assert_eq!(catchlight_project::check(&file).unwrap().unnamed, []);
    assert_eq!(catchlight_project::collect_garbage(&file).unwrap(), []);
    drop(file);
    check();
}

#[test]
fn a_session_kept_nowhere_takes_its_review_and_versions_into_its_first_project() {
    let dir = tempfile::tempdir().unwrap();
    let ed = editor(dir.path());
    let s = new_session(&ed, "t");
    ok(add_group(&ed, s, "a"));
    comment_with(&ed, s, "look", picture(7));
    let version = save_version(&ed, s, "one");
    let bytes = version_bytes(&ed, s, 1);
    assert_eq!(review(&ed, s).kept, Kept::Unsaved);
    assert_eq!(versions(&ed, s), (vec![version.clone()], Kept::Unsaved));

    ok(save(&ed, s, Some("t.clp")));
    assert_eq!(review(&ed, s).kept, Kept::Stored);
    // Save As carries them too.
    ok(save(&ed, s, Some("u.clp")));
    let exported = dir.path().join("t.clm");
    ok(send(
        &ed,
        Command::ExportClm {
            session: s,
            path: "t.clm".into(),
            textures: ExportTextures::Original,
            version: None,
        },
    ));
    let model = ed.with_model(s, |m| m.to_clm_bytes().unwrap()).unwrap();
    ok(close(&ed, s, false));

    // A .clm is the model alone.
    assert_eq!(std::fs::read(&exported).unwrap(), model);
    for key in ["t.clp", "u.clp"] {
        let ed = editor(dir.path());
        let opened = open(&ed, key, false);
        let kept = kept_of(&ed, opened);
        assert_eq!(
            (kept.body.as_str(), kept.image, kept.version),
            ("look", picture(7), version.clone()),
            "{key}"
        );
        assert_eq!(kept.version_bytes, bytes, "{key}");
    }
}

#[test]
fn a_host_that_owns_the_store_keeps_the_review_and_versions_in_it() {
    let store = MemoryStore::default();
    let ed = Editor::new().with_pumped_projects();
    let s = new_session(&ed, "t");
    ok(add_group(&ed, s, "a"));
    ok(save(&ed, s, Some("lib/t.clp")));
    assert!(pump(&ed, "lib/t.clp", &store));
    comment_with(&ed, s, "look", picture(9));
    assert!(info(&ed, s).dirty, "a comment is saved as an edit is");
    let version = save_version(&ed, s, "one");
    let bytes = version_bytes(&ed, s, 1);
    assert!(pump(&ed, "lib/t.clp", &store));
    assert!(!info(&ed, s).dirty);

    let other = Editor::new().with_pumped_projects();
    let opened = open_pumped(&other, "lib/t.clp", &store, None);
    let kept = kept_of(&other, opened);
    assert_eq!(
        (kept.body.as_str(), kept.image, kept.version),
        ("look", picture(9), version)
    );
    assert_eq!(kept.version_bytes, bytes);
}

#[test]
fn an_edit_proceeds_while_a_version_is_written() {
    let store = MemoryStore::default();
    let ed = Editor::new().with_pumped_projects();
    let s = new_session(&ed, "t");
    ok(save(&ed, s, Some("lib/t.clp")));
    assert!(pump(&ed, "lib/t.clp", &store));
    let rev = |reply: Reply| match reply {
        Reply::Ok { rev: Some(rev), .. } => rev,
        other => panic!("{other:?}"),
    };
    let at = rev(add_group(&ed, s, "a"));
    let snapshot = ed.save_bytes(s).unwrap();
    let version = save_version(&ed, s, "one");
    assert_eq!((version.version, version.rev), (1, at));

    // The host has the version to write and has not written it yet.
    let plan = ed.project_plan("lib/t.clp").unwrap().unwrap();
    assert!(
        rev(add_group(&ed, s, "b")) > at,
        "an edit waits for no write"
    );
    assert_eq!(versions(&ed, s), (vec![version.clone()], Kept::Stored));
    assert_eq!(version_bytes(&ed, s, 1), snapshot);
    for (hash, bytes) in &plan.blobs {
        store.put_blob(*hash, bytes).unwrap();
    }
    let written = store
        .commit(Revision(plan.expected), &plan.changes)
        .unwrap();
    ed.project_saved("lib/t.clp", written.0);
    while pump(&ed, "lib/t.clp", &store) {}

    let other = Editor::new().with_pumped_projects();
    let opened = open_pumped(&other, "lib/t.clp", &store, None);
    assert_eq!(versions(&other, opened).0, [version]);
    assert_eq!(version_bytes(&other, opened, 1), snapshot);
}

#[test]
fn a_session_that_only_reads_its_project_reads_its_kept_files_and_saves_them_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    {
        let ed = editor(dir.path());
        let s = new_session(&ed, "t");
        comment_with(&ed, s, "look", picture(11));
        ok(add_group(&ed, s, "a"));
        save_version(&ed, s, "one");
        ok(save(&ed, s, Some("t.clp")));
        ok(close(&ed, s, false));
    }
    let (holder, held) = {
        let ed = editor(dir.path());
        let s = open(&ed, "t.clp", false);
        (ed, s)
    };
    let ed = editor(dir.path());
    let reading = open(&ed, "t.clp", false);
    assert!(matches!(
        info(&ed, reading).read_only,
        Some(ReadOnly::OpenElsewhere { .. })
    ));
    let kept = kept_of_unsaved(&ed, reading);
    assert_eq!(kept.image, picture(11));

    ok(save(&ed, reading, Some("u.clp")));
    ok(close(&ed, reading, false));
    let file = ClpFile::open(dir.path().join("u.clp")).unwrap();
    let checked = catchlight_project::check(&file).unwrap();
    assert!(checked.problems.is_empty(), "{:?}", checked.problems);
    drop(file);
    let again = editor(dir.path());
    let reopened = open(&again, "u.clp", false);
    let saved = kept_of(&again, reopened);
    assert_eq!(saved.image, picture(11));
    assert_eq!(saved.version_bytes, kept.version_bytes);
    ok(close(&holder, held, false));
}

/// [`kept_of`] for a session that keeps them nowhere it can write.
fn kept_of_unsaved(editor: &Editor, session: SessionId) -> KeptBack {
    assert_eq!(review(editor, session).kept, Kept::Unsaved);
    assert_eq!(versions(editor, session).1, Kept::Unsaved);
    let review = review(editor, session);
    let comment = &review.threads[0].comments[0];
    let version = versions(editor, session).0.remove(0);
    KeptBack {
        body: comment.body.clone(),
        image: image_bytes(editor, session, comment.images[0].image),
        version_bytes: version_bytes(editor, session, version.version),
        version,
    }
}

#[test]
fn a_cast_has_its_own_revision_and_follows_node_identity_across_model_history() {
    use serde_json::{Value, json};
    let store = MemoryStore::new();
    let mut contents = Contents::default();
    let mut model = Model::new();
    let root = model.root().unwrap().clone();
    let first = NodeId::new("lamp").unwrap();
    let renamed = NodeId::new("light").unwrap();
    model
        .add_node_with_id(
            first.clone(),
            &root,
            catchlight_core::ModelNode::new("Lamp", catchlight_core::ModelNodeKind::Group),
        )
        .unwrap();
    contents.add("Studio", model);
    Project::create(&store, &contents).unwrap();
    let ed = Editor::new();
    let session = open_pumped(&ed, "studio.clp", &store, None);
    let snapshot = || -> Value {
        let ResponseBody::Casts { data } = ok(send(&ed, Command::CastGet { session })) else {
            panic!()
        };
        data["casts"]["take"].clone()
    };
    let change = |action: &str, revision: u64, model: u64| Command::CastUpdate {
        session,
        update: json!({"action":action,"models":{"m1":model},"if_revision":revision,"id":"take","cast":(action=="set").then(||json!({"scene":"m1","enabled":{"lamp":false}}))}),
    };
    ok(send(&ed, change("set", 0, 0)));
    assert_eq!(ed.revision(session), Some(0));
    refused(send(&ed, change("set", 0, 0)));
    ok(send(
        &ed,
        Command::RenameId {
            session,
            rename: Rename::Node {
                from: first,
                to: renamed.clone(),
            },
        },
    ));
    assert_eq!(snapshot()["cast"]["enabled"], json!({"light":false}));
    assert_eq!(snapshot()["revision"], 2);
    ok(send(
        &ed,
        Command::NodeDelete {
            session,
            node: renamed.clone(),
        },
    ));
    assert_eq!(snapshot()["cast"]["enabled"], json!({}));
    assert_eq!(snapshot()["missing"].as_array().unwrap().len(), 1);
    ok(send(
        &ed,
        Command::NodeAdd {
            session,
            parent: root,
            kind: NodeKindArg::Group,
            node: Some(renamed),
            name: None,
        },
    ));
    assert_eq!(snapshot()["cast"]["enabled"], json!({}));
    for if_rev in [3, 4] {
        ok(send(&ed, Command::Undo { session, if_rev }));
    }
    assert_eq!(snapshot()["cast"]["enabled"], json!({"light":false}));
    assert_eq!(snapshot()["revision"], 4);
    refused(send(&ed, change("undo", 4, 3)));
    ok(send(&ed, change("undo", 4, 5)));
    assert!(snapshot()["cast"].is_null());
    ok(send(&ed, change("redo", 5, 5)));
    assert_eq!(snapshot()["cast"]["enabled"], json!({"light":false}));
    assert_eq!(ed.revision(session), Some(5));
    let plan = ed.project_plan("studio.clp").unwrap().unwrap();
    assert!(
        plan.changes
            .iter()
            .any(|edit| matches!(edit,Change::Put(r) if r.collection=="casts"))
    );
}

#[test]
fn scene_edits_validate_before_publishing_and_undo_with_the_model() {
    use serde_json::json;
    let ed = Editor::new();
    let session = new_session(&ed, "Scene");
    let mut layout = json!({"reference_height":1,"planes":[{"id":"back","depth":-2,"layers":[{"id":"sky","items":[{"id":"base","remainder":true}]}]}]});
    let set = |v| Command::SceneSet {
        session,
        layout: v,
        if_rev: 0,
    };
    layout["planes"][0]["blur_scale"] = json!(-1);
    refused(send(&ed, set(layout.clone())));
    assert_eq!(ed.revision(session), Some(0));
    layout["planes"][0]["blur_scale"] = json!(2);
    ok(send(&ed, set(layout)));
    assert_eq!(ed.revision(session), Some(1));
    ok(send(&ed, Command::Undo { session, if_rev: 1 }));
    let ResponseBody::Scene { data } = ok(send(&ed, Command::SceneGet { session })) else {
        panic!()
    };
    assert!(data["layout"].is_null());
}

#[test]
fn both_editors_can_author_a_cast_through_the_same_panel() {
    use serde_json::json;
    let store = MemoryStore::new();
    let mut contents = Contents::default();
    contents.add("Studio", Model::new());
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/models/two_param_grid.clm");
    contents.add(
        "Guest",
        Model::from_clm_bytes(&std::fs::read(path).unwrap()).unwrap(),
    );
    Project::create(&store, &contents).unwrap();
    let ed = Editor::new();
    let session = open_pumped(&ed, "studio.clp", &store, None);
    let read = || {
        let ResponseBody::Scene { data } = ok(send(
            &ed,
            Command::ScenePanel {
                session,
                selection: None,
            },
        )) else {
            panic!()
        };
        serde_json::from_value::<catchlight_editor_server::scene_panel::Panel>(data).unwrap()
    };
    let form = |name: &str, values: &[(&str, &str)]| {
        let panel = read();
        let (g, mut form) = panel
            .groups
            .iter()
            .find_map(|g| {
                g.forms
                    .iter()
                    .find(|f| f.title == name)
                    .map(|f| (g, f.clone()))
            })
            .unwrap();
        for (key, v) in values {
            form.fields
                .iter_mut()
                .find(|f| f.name == *key)
                .unwrap()
                .value = (*v).into();
        }
        let revision = g.cast.as_ref().map_or(0, |k| panel.casts[k].revision);
        Command::SceneApply {
            session,
            if_rev: panel.rev,
            change: json!({"revision":revision,"cast":g.cast,"models":panel.models,"form":form}),
        }
    };
    let add = form("Add plane", &[("id", "sky"), ("depth", "-2")]);
    ok(send(&ed, add.clone()));
    refused(send(&ed, add));
    ok(send(
        &ed,
        form(
            "Plane settings",
            &[("parallax_depth", "-1"), ("blur_scale", "0")],
        ),
    ));
    ok(send(&ed, form("Add layer", &[("id", "hands")])));
    ok(send(&ed, form("Add cast slot", &[("id", "guest")])));
    ok(send(
        &ed,
        form(
            "Bind optional zone",
            &[("zone", "studio.forearms"), ("layer", "hands")],
        ),
    ));
    ok(send(&ed, form("Create cast", &[("id", "take")])));
    ok(send(
        &ed,
        form(
            "Place character",
            &[("model", "m2"), ("id", "actor"), ("cast_slot", "guest")],
        ),
    ));
    let stale = form("Undo cast", &[]);
    ok(send(&ed, form("Shot", &[("dolly", "0.1")])));
    ok(send(
        &ed,
        form("Add camera move", &[("height", "2"), ("dolly", "-0.1")]),
    ));
    refused(send(&ed, stale));
    let panel = read();
    let cast = panel.casts["take"].cast.as_ref().unwrap();
    assert_eq!(cast.shot.camera.dolly, 0.1);
    assert_eq!(cast.shot.moves.len(), 1);
    assert_eq!(cast.shot.moves[0].dolly, Some(-0.1));
    assert_eq!(cast.placements[0].model, "m2");
    assert!(panel.groups.iter().any(|g| {
        g.notes
            .iter()
            .any(|n| n.contains("studio.forearms") && n.contains("absent"))
    }));
    refused(send(
        &ed,
        Command::SceneAsset {
            session,
            model: "m2".into(),
            if_rev: 1,
        },
    ));
    ok(send(&ed, form("Undo cast", &[])));
    let panel = read();
    assert!(
        panel.casts["take"]
            .cast
            .as_ref()
            .unwrap()
            .shot
            .moves
            .is_empty()
    );
}
