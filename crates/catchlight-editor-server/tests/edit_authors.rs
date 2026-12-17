#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]
//! Who made each edit and why: kept with its history entry through undo and
//! redo, read back by `edit_history_get`, and told with the change.

use std::sync::{Arc, Mutex};

use catchlight_editor_protocol::*;
use catchlight_editor_server::Editor;

fn claude() -> ReviewAuthor {
    ReviewAuthor::Agent {
        id: "claude:session-1".into(),
        name: "claude".into(),
    }
}

fn by(author: Option<ReviewAuthor>, note: Option<&str>) -> EditStamp {
    EditStamp {
        author,
        note: note.map(str::to_owned),
    }
}

fn send(editor: &Editor, stamp: EditStamp, command: Command) -> Reply {
    editor.handle(Request::new(1, command).stamped(stamp))
}

fn ok(reply: Reply) -> (Option<u64>, ResponseBody) {
    match reply {
        Reply::Ok { rev, body, .. } => (rev, body),
        other => panic!("refused: {other:?}"),
    }
}

fn new_session(editor: &Editor) -> SessionId {
    match ok(editor.handle(Request::new(
        1,
        Command::SessionNew {
            name: None,
            source: None,
        },
    )))
    .1
    {
        ResponseBody::Session { session, .. } => session,
        other => panic!("{other:?}"),
    }
}

fn add_param(session: SessionId, id: &str) -> Command {
    Command::ParamAdd {
        session,
        name: id.into(),
        min: 0.0,
        max: 1.0,
        default: 0.0,
        param: Some(ParamId::new(id).unwrap()),
    }
}

/// `(revision, author, note)` of each entry history holds.
fn entries(editor: &Editor, session: SessionId) -> Vec<Said> {
    match ok(editor.handle(Request::new(
        1,
        Command::EditHistoryGet {
            session,
            if_rev: None,
        },
    )))
    .1
    {
        ResponseBody::EditHistory { entries, .. } => entries
            .into_iter()
            .map(|e| (e.revision, e.author, e.note))
            .collect(),
        other => panic!("{other:?}"),
    }
}

/// `(revision, author, note)`, for an entry or a `model_changed`.
type Said = (u64, Option<ReviewAuthor>, Option<String>);

/// Every `model_changed` the editor tells.
fn changes(editor: &Editor) -> Arc<Mutex<Vec<Said>>> {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let sink = heard.clone();
    editor
        .subscribe(Box::new(move |event| {
            if let Event::ModelChanged {
                rev, author, note, ..
            } = event
            {
                sink.lock()
                    .unwrap()
                    .push((*rev, author.clone(), note.clone()));
            }
        }))
        .detach();
    heard
}

#[test]
fn each_edit_keeps_its_author_and_note_through_undo_and_redo() {
    let editor = Editor::new();
    let session = new_session(&editor);
    let heard = changes(&editor);

    let agent = by(Some(claude()), Some("fit hair sway"));
    assert_eq!(
        ok(send(&editor, agent, add_param(session, "sway"))).0,
        Some(1)
    );
    let person = by(Some(EditStamp::PERSON.author.unwrap()), None);
    assert_eq!(
        ok(send(&editor, person.clone(), add_param(session, "brow"))).0,
        Some(2)
    );
    assert_eq!(
        ok(send(&editor, EditStamp::NONE, add_param(session, "eye"))).0,
        Some(3)
    );
    let human = Some(ReviewAuthor::Human {
        id: None,
        name: None,
    });
    let expected = vec![
        (0, None, None),
        (1, Some(claude()), Some("fit hair sway".to_owned())),
        (2, human.clone(), None),
        (3, None, None),
    ];
    assert_eq!(entries(&editor, session), expected);
    assert_eq!(
        *heard.lock().unwrap(),
        [
            (1, Some(claude()), Some("fit hair sway".to_owned())),
            (2, human.clone(), None),
            (3, None, None),
        ]
    );

    let undo = by(Some(claude()), Some("back out the eye"));
    ok(send(&editor, undo, Command::Undo { session, if_rev: 3 }));
    ok(send(&editor, person, Command::Undo { session, if_rev: 4 }));
    ok(send(
        &editor,
        EditStamp::NONE,
        Command::Redo { session, if_rev: 5 },
    ));
    assert_eq!(
        entries(&editor, session),
        expected,
        "navigation moves no entry's author or note"
    );
    assert_eq!(
        heard.lock().unwrap()[3..],
        [
            (4, Some(claude()), Some("back out the eye".to_owned())),
            (5, human, None),
            (6, None, None),
        ],
        "a change event tells who moved through history"
    );
}

#[test]
fn a_batch_keeps_one_note_and_a_failed_edit_keeps_none() {
    let editor = Editor::new();
    let session = new_session(&editor);
    let batch = Command::EditApply {
        session,
        if_rev: 0,
        edits: ["brow-l", "brow-r"]
            .map(|id| EditOp::NodeAdd {
                parent: NodeId::new("root").unwrap(),
                kind: NodeKindArg::Group,
                name: None,
                node: NodeId::new(id).unwrap(),
            })
            .into(),
    };
    let stamp = by(Some(claude()), Some("  add the brows  "));
    assert_eq!(ok(send(&editor, stamp, batch)).0, Some(1));
    let refused = send(
        &editor,
        by(Some(claude()), Some("again")),
        Command::NodeDelete {
            session,
            node: NodeId::new("no-such-node").unwrap(),
        },
    );
    assert!(matches!(refused, Reply::Err { .. }), "{refused:?}");
    assert_eq!(
        entries(&editor, session),
        [
            (0, None, None),
            (1, Some(claude()), Some("add the brows".to_owned())),
        ]
    );
}

#[test]
fn restoring_a_version_is_an_edit_with_its_own_author() {
    let editor = Editor::new();
    let session = new_session(&editor);
    ok(editor.handle(Request::new(
        1,
        Command::VersionSave {
            session,
            label: None,
            summary: None,
            author: claude(),
            key: None,
        },
    )));
    ok(send(&editor, EditStamp::NONE, add_param(session, "sway")));
    let stamp = by(EditStamp::PERSON.author, Some("back to the first round"));
    ok(send(
        &editor,
        stamp.clone(),
        Command::VersionRestore {
            session,
            version: 1,
            if_rev: None,
        },
    ));
    assert_eq!(
        entries(&editor, session).pop().unwrap(),
        (2, stamp.author, stamp.note)
    );
}

#[test]
fn a_note_is_one_short_line_and_a_blank_one_is_none() {
    let editor = Editor::new();
    let session = new_session(&editor);
    for note in ["two\nlines", &"x".repeat(281)] {
        let reply = send(&editor, by(None, Some(note)), add_param(session, "refused"));
        let Reply::Err { code, .. } = reply else {
            panic!("{note:?} was taken: {reply:?}");
        };
        assert_eq!(code, ErrorCode::BadRequest);
    }
    ok(send(
        &editor,
        by(None, Some("   ")),
        add_param(session, "kept"),
    ));
    assert_eq!(entries(&editor, session)[1], (1, None, None));
}
