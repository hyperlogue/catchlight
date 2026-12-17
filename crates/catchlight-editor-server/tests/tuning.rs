//! A session's tuning controls through the editor host, while it holds the
//! Project: read, updated as one undoable edit and previewed, as
//! `catchlight-cli project tuning` does on a closed file.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use catchlight_core::{Model, ModelNodeKind, NodeId};
use catchlight_editor_core::{Manifest, ModelManifestExt, TextureData};
use catchlight_editor_protocol::*;
use catchlight_editor_server::{Attachments, Editor, FileStorage};
use catchlight_project::tuning::{
    self, Control, Property, Sample, Target, TuningDefinition, TuningEdit,
};
use catchlight_project::{Contents, Project};
use catchlight_project_file::ClpFile;
use serde_json::{Value, json};

fn face() -> NodeId {
    NodeId::new("face").unwrap()
}

/// A red square, 64 world units on a side, centred on the origin.
fn model() -> Model {
    let mut img = image::RgbaImage::new(64, 64);
    for px in img.pixels_mut() {
        *px = image::Rgba([220, 40, 40, 255]);
    }
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let manifest = Manifest::from_json(
        r#"{"textures":[{"id":"red","path":"red.png"}],
            "nodes":[{"id":"face","kind":"part","texture":"red","mesh":{"auto":"quad"}}]}"#,
    )
    .unwrap();
    let data = HashMap::from([(
        "red".to_string(),
        TextureData {
            encoding: catchlight_core::formats::clm::TextureEncoding::Png,
            bytes: png.into_inner().into(),
        },
    )]);
    let mut model = Model::from_manifest(&manifest, &data).unwrap();
    let part = model
        .nodes_in_order()
        .into_iter()
        .find(|id| matches!(model.node(id).unwrap().kind, ModelNodeKind::Part(_)))
        .unwrap();
    model.rename_node_id(&part, face()).unwrap();
    model
}

/// `shift` slides the face 50 units right as it goes from 0 to 1.
fn shift() -> TuningDefinition {
    TuningDefinition {
        id: "shift".into(),
        name: "Shift".into(),
        description: "How far right the face sits".into(),
        control: Control::Slider {
            keys: vec![0.0, 1.0],
            default: 0.0,
        },
        targets: vec![Target {
            property: Property::Translation(face()),
            samples: vec![
                Sample::Numbers(vec![0.0, 0.0]),
                Sample::Numbers(vec![50.0, 0.0]),
            ],
        }],
    }
}

/// A Project at `dir/t.clp` holding the face with its tuning, opened in an
/// editor that owns its store.
fn opened(dir: &Path) -> (Editor, SessionId) {
    let path = dir.join("t.clp");
    {
        let file = ClpFile::create(&path).unwrap();
        let mut contents = Contents::default();
        let id = contents.add("face", model());
        let held = contents.models.get_mut(&id).unwrap();
        tuning::install(held, vec![shift()], json!({"name": "test"})).unwrap();
        Project::create(&file, &contents).unwrap();
    }
    let editor = Editor::with_storage(Arc::new(FileStorage::new(dir).unwrap()));
    let session = match ok(
        &editor,
        Command::SessionOpen {
            path: "t.clp".into(),
            unlocked: false,
        },
    ) {
        ResponseBody::Session { session, .. } => session,
        other => panic!("{other:?}"),
    };
    (editor, session)
}

fn send(editor: &Editor, command: Command) -> (Reply, Option<Vec<u8>>) {
    let (reply, payload) = editor.handle_with(Request { id: 1, command }, Attachments::none());
    (reply, payload.map(|p| p.bytes))
}

fn ok(editor: &Editor, command: Command) -> ResponseBody {
    match send(editor, command).0 {
        Reply::Ok { body, .. } => body,
        other => panic!("{other:?}"),
    }
}

fn report(body: ResponseBody) -> Value {
    match body {
        ResponseBody::Tuning { report } => report,
        other => panic!("{other:?}"),
    }
}

fn rev(editor: &Editor, session: SessionId) -> u64 {
    editor.revision(session).unwrap()
}

fn get(editor: &Editor, session: SessionId) -> Value {
    report(ok(
        editor,
        Command::TuningGet {
            session,
            definition: None,
        },
    ))
}

fn translation(editor: &Editor, session: SessionId) -> [f32; 2] {
    editor
        .with_model(session, |model| {
            let t = model
                .node(&face())
                .unwrap()
                .properties
                .transform
                .translation;
            [t[0], t[1]]
        })
        .unwrap()
}

const fn update(session: SessionId, if_rev: u64, update: Value) -> Command {
    Command::TuningUpdate {
        session,
        if_rev,
        update,
    }
}

/// Red where the face covers the centre of a frame on the origin, white
/// where it has slid away.
fn centre_is_red(png: &[u8]) -> bool {
    let img = image::load_from_memory(png).unwrap().to_rgba8();
    let px = img.get_pixel(img.width() / 2, img.height() / 2);
    px[0] > 150 && px[1] < 100
}

fn small_frame() -> PreviewOptions {
    PreviewOptions {
        size: Some([64, 64]),
        camera: Some(Camera {
            center: [0.0, 0.0],
            height: 100.0,
        }),
        ..PreviewOptions::default()
    }
}

#[test]
fn tuning_get_reports_the_controls_as_the_file_cli_does() {
    let dir = tempfile::tempdir().unwrap();
    let (editor, session) = opened(dir.path());
    let got = get(&editor, session);
    assert_eq!(got["tuning"]["controls"]["shift"]["name"], "Shift");
    assert_eq!(got["tuning"]["selections"], json!({}));
    assert_eq!(got["conflicts"], json!([]));
    assert_eq!(got["revision"], rev(&editor, session));
    assert_eq!(got["preview"], false);
    assert!(got["model"].is_string(), "{got}");
    assert!(got.get("definition").is_none());

    let defined = report(ok(
        &editor,
        Command::TuningGet {
            session,
            definition: Some("shift".into()),
        },
    ));
    assert_eq!(
        defined["definition"]["targets"][0]["samples"][1],
        json!({"numbers": [50.0, 0.0]})
    );
    match send(
        &editor,
        Command::TuningGet {
            session,
            definition: Some("nothing".into()),
        },
    )
    .0
    {
        Reply::Err { code, message, .. } => {
            assert_eq!(code, ErrorCode::Edit);
            assert!(message.contains("unknown tuning nothing"), "{message}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_tuning_update_is_one_undoable_edit_guarded_by_the_revision() {
    let dir = tempfile::tempdir().unwrap();
    let (editor, session) = opened(dir.path());
    let at = rev(&editor, session);
    let select = json!({"selections": {"shift": {"slider": 1.0}}});

    match send(&editor, update(session, at + 1, select.clone())).0 {
        Reply::Err { code, .. } => assert_eq!(code, ErrorCode::RevisionConflict),
        other => panic!("a stale if_revision must be refused: {other:?}"),
    }
    assert_eq!(rev(&editor, session), at);
    assert_eq!(translation(&editor, session), [0.0, 0.0]);

    let updated = report(ok(&editor, update(session, at, select)));
    assert_eq!(rev(&editor, session), at + 1);
    assert_eq!(updated["revision"], at + 1);
    assert_eq!(
        updated["tuning"]["selections"]["shift"],
        json!({"slider": 1.0})
    );
    assert_eq!(translation(&editor, session), [50.0, 0.0]);

    // A hand edit pauses the control until it is reviewed.
    ok(
        &editor,
        Command::NodeSet {
            session,
            node: face(),
            patch: NodePatch {
                translate: Some([60.0, 0.0, 0.0]),
                ..NodePatch::default()
            },
        },
    );
    let edited = get(&editor, session);
    assert_eq!(edited["conflicts"][0]["id"], "shift", "{edited}");
    assert_eq!(
        edited["conflicts"][0]["kind"],
        json!({"numeric": {"last": [50.0, 0.0], "live": [60.0, 0.0]}})
    );

    // Undo brings the tuning back with the model: no conflict, and before
    // the update no selection either.
    let undo = |editor: &Editor| {
        let if_rev = rev(editor, session);
        ok(editor, Command::Undo { session, if_rev });
    };
    undo(&editor);
    assert_eq!(get(&editor, session)["conflicts"], json!([]));
    undo(&editor);
    let before = get(&editor, session);
    assert_eq!(translation(&editor, session), [0.0, 0.0]);
    assert_eq!(before["tuning"]["selections"], json!({}));
    assert_eq!(before["conflicts"], json!([]));
    let if_rev = rev(&editor, session);
    ok(&editor, Command::Redo { session, if_rev });
    let redone = get(&editor, session);
    assert_eq!(translation(&editor, session), [50.0, 0.0]);
    assert_eq!(
        redone["tuning"]["selections"]["shift"],
        json!({"slider": 1.0})
    );
    assert_eq!(redone["conflicts"], json!([]));

    // The hand edit again, kept as an offset this time.
    let if_rev = rev(&editor, session);
    ok(
        &editor,
        Command::EditApply {
            session,
            if_rev,
            edits: vec![EditOp::NodeSet {
                node: face(),
                patch: NodePatch {
                    translate: Some([60.0, 0.0, 0.0]),
                    ..NodePatch::default()
                },
            }],
        },
    );
    let at = rev(&editor, session);
    ok(
        &editor,
        update(
            session,
            at,
            json!({"keep_offsets": ["shift"], "selections": {"shift": null}}),
        ),
    );
    assert_eq!(translation(&editor, session), [10.0, 0.0]);
    assert_eq!(get(&editor, session)["conflicts"], json!([]));

    ok(
        &editor,
        Command::Save {
            session,
            path: None,
        },
    );
    let file = ClpFile::open_read_only(dir.path().join("t.clp")).unwrap();
    let (_, contents) = Project::open(&file).unwrap();
    let held = contents.models.values().next().unwrap();
    let saved = tuning::read(held, &file).unwrap().unwrap();
    assert!(saved.selections.is_empty(), "{saved:?}");
    assert_eq!(
        Property::Translation(face()).capture(&held.model).unwrap(),
        Sample::Numbers(vec![10.0, 0.0])
    );
}

/// Its default leaves the face as it is, so adding it changes only the
/// tuning.
fn fade() -> TuningDefinition {
    TuningDefinition {
        id: "fade".into(),
        name: "Fade".into(),
        description: String::new(),
        control: Control::Slider {
            keys: vec![0.0, 1.0],
            default: 1.0,
        },
        targets: vec![Target {
            property: Property::Opacity(face()),
            samples: vec![Sample::Numbers(vec![0.0]), Sample::Numbers(vec![1.0])],
        }],
    }
}

#[test]
fn an_update_that_changes_only_the_tuning_is_still_an_undoable_edit() {
    let dir = tempfile::tempdir().unwrap();
    let (editor, session) = opened(dir.path());
    let at = rev(&editor, session);
    let added = serde_json::to_value(TuningEdit {
        definitions: vec![fade()],
        ..TuningEdit::default()
    })
    .unwrap();
    let updated = report(ok(&editor, update(session, at, added)));
    assert_eq!(rev(&editor, session), at + 1);
    assert_eq!(updated["tuning"]["controls"]["fade"]["name"], "Fade");

    let if_rev = rev(&editor, session);
    ok(&editor, Command::Undo { session, if_rev });
    let undone = get(&editor, session);
    assert!(
        undone["tuning"]["controls"].get("fade").is_none(),
        "{undone}"
    );
    assert_eq!(undone["tuning"]["controls"]["shift"]["name"], "Shift");

    let at = rev(&editor, session);
    match send(
        &editor,
        update(
            session,
            at,
            json!({"selections": {"nothing": {"slider": 1.0}}}),
        ),
    )
    .0
    {
        Reply::Err { .. } => {}
        other => panic!("an unknown control is refused: {other:?}"),
    }
    assert_eq!(rev(&editor, session), at);
    assert_eq!(get(&editor, session)["tuning"], undone["tuning"]);
}

#[test]
fn a_tuning_preview_changes_nothing_and_can_render_what_it_would_leave() {
    let dir = tempfile::tempdir().unwrap();
    let (editor, session) = opened(dir.path());
    let at = rev(&editor, session);
    let select = json!({"selections": {"shift": {"slider": 1.0}}});

    let (reply, png) = send(
        &editor,
        Command::TuningPreview {
            session,
            if_rev: at,
            update: select.clone(),
            render: None,
        },
    );
    let previewed = match reply {
        Reply::Ok {
            body: ResponseBody::Tuning { report },
            ..
        } => report,
        other => panic!("{other:?}"),
    };
    assert!(png.is_none(), "no render was asked for");
    assert_eq!(previewed["preview"], true);
    assert_eq!(
        previewed["tuning"]["selections"]["shift"],
        json!({"slider": 1.0})
    );
    assert_eq!(rev(&editor, session), at);
    assert_eq!(translation(&editor, session), [0.0, 0.0]);
    assert_eq!(get(&editor, session)["tuning"]["selections"], json!({}));

    let (reply, png) = send(
        &editor,
        Command::TuningPreview {
            session,
            if_rev: at,
            update: select.clone(),
            render: Some(small_frame()),
        },
    );
    assert!(matches!(reply, Reply::Ok { .. }), "{reply:?}");
    assert!(
        !centre_is_red(&png.unwrap()),
        "the preview shows the face slid away"
    );
    let (_, now) = send(
        &editor,
        Command::Preview {
            session,
            options: small_frame(),
        },
    );
    assert!(
        centre_is_red(&now.unwrap()),
        "the session's own model is unmoved"
    );

    match send(
        &editor,
        Command::TuningPreview {
            session,
            if_rev: at + 1,
            update: select,
            render: None,
        },
    )
    .0
    {
        Reply::Err { code, .. } => assert_eq!(code, ErrorCode::RevisionConflict),
        other => panic!("{other:?}"),
    }
    match send(
        &editor,
        Command::TuningPreview {
            session,
            if_rev: at,
            update: json!({"if_revision": at}),
            render: None,
        },
    )
    .0
    {
        Reply::Err { code, message, .. } => {
            assert_eq!(code, ErrorCode::BadRequest);
            assert!(message.contains("if_revision"), "{message}");
        }
        other => panic!("{other:?}"),
    }
}
