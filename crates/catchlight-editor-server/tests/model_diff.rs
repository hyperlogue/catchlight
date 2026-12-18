//! What changed between two of a session's models: saved versions, kept
//! revisions and the live model, tuning included.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

use std::path::Path;
use std::sync::Arc;

use catchlight_core::{Model, ModelNodeKind, NodeId};
use catchlight_editor_core::{Manifest, ModelManifestExt};
use catchlight_editor_protocol::*;
use catchlight_editor_server::{Attachments, Editor, FileStorage};
use catchlight_project::tuning::{self, Control, Property, Sample, Target, TuningDefinition};
use catchlight_project::{Contents, Project};
use catchlight_project_file::ClpFile;
use serde_json::json;

fn face() -> NodeId {
    NodeId::new("face").unwrap()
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

/// A Project at `dir/t.clp` holding one group with its tuning, opened.
fn opened(dir: &Path) -> (Editor, SessionId) {
    let path = dir.join("t.clp");
    {
        let manifest = Manifest::from_json(r#"{"nodes":[{"id":"face","kind":"group"}]}"#).unwrap();
        let mut model = Model::from_manifest(&manifest, &Default::default()).unwrap();
        let group = model
            .nodes_in_order()
            .into_iter()
            .find(|id| matches!(model.node(id).unwrap().kind, ModelNodeKind::Group))
            .unwrap();
        model.rename_node_id(&group, face()).unwrap();
        let file = ClpFile::create(&path).unwrap();
        let mut contents = Contents::default();
        let id = contents.add("face", model);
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

fn send(editor: &Editor, command: Command) -> Reply {
    editor
        .handle_with(Request::new(1, command), Attachments::none())
        .0
}

fn ok(editor: &Editor, command: Command) -> ResponseBody {
    match send(editor, command) {
        Reply::Ok { body, .. } => body,
        other => panic!("{other:?}"),
    }
}

fn rev(editor: &Editor, session: SessionId) -> u64 {
    editor.revision(session).unwrap()
}

fn save(editor: &Editor, session: SessionId) -> u64 {
    match ok(
        editor,
        Command::VersionSave {
            session,
            label: None,
            summary: None,
            author: ReviewAuthor::Human {
                id: None,
                name: None,
            },
            key: None,
        },
    ) {
        ResponseBody::Version { version } => version.version,
        other => panic!("{other:?}"),
    }
}

fn diff(
    editor: &Editor,
    session: SessionId,
    from: ModelAt,
    to: Option<ModelAt>,
) -> (Vec<ModelChange>, Vec<String>) {
    match ok(editor, Command::ModelDiff { session, from, to }) {
        ResponseBody::ModelDiff {
            changes, summary, ..
        } => (changes, summary),
        other => panic!("{other:?}"),
    }
}

/// `(kind, item, change)` of each change.
fn named(changes: &[ModelChange]) -> Vec<(ModelItemKind, String, ModelChangeKind)> {
    changes
        .iter()
        .map(|c| (c.kind, c.item.clone().unwrap_or_default(), c.change))
        .collect()
}

fn field<'a>(changes: &'a [ModelChange], kind: ModelItemKind, name: &str) -> &'a FieldChange {
    changes
        .iter()
        .filter(|c| c.kind == kind)
        .flat_map(|c| &c.fields)
        .find(|f| f.field == name)
        .unwrap_or_else(|| panic!("no {kind:?} field {name} in {changes:#?}"))
}

/// A param, a node, a clip, an expression and a tuning selection, each one
/// edit; the revision before each.
fn edit(editor: &Editor, session: SessionId) -> Vec<u64> {
    let mut before = Vec::new();
    let mut step = |command: Command| {
        before.push(rev(editor, session));
        ok(editor, command);
    };
    step(Command::ParamAdd {
        session,
        name: "Smile".into(),
        min: 0.0,
        max: 1.0,
        default: 0.0,
        param: Some(ParamId::new("smile").unwrap()),
    });
    step(Command::NodeAdd {
        session,
        parent: face(),
        kind: NodeKindArg::Group,
        name: Some("Hair".into()),
        node: Some(NodeId::new("hair").unwrap()),
    });
    step(Command::ClipSet {
        session,
        clip: serde_json::from_value(json!({
            "name": "grin",
            "timestep": 0.1,
            "length": 10,
            "lanes": [{"param": "smile", "interpolation": "Linear",
                       "keyframes": [{"frame": 0, "value": 0.0}, {"frame": 9, "value": 1.0}]}]
        }))
        .unwrap(),
    });
    step(Command::ExpressionSet {
        session,
        group: ExpressionGroup::Expression,
        name: "happy".into(),
        settings: vec![ExpressionSetting {
            control: None,
            param: Some(ParamId::new("smile").unwrap()),
            value: 0.8,
        }],
        nonstandard: false,
    });
    let at = rev(editor, session);
    step(Command::TuningUpdate {
        session,
        if_rev: at,
        update: json!({"selections": {"shift": {"slider": 1.0}}}),
    });
    before
}

#[test]
fn a_version_and_the_live_model_differ_by_each_edit_since() {
    let dir = tempfile::tempdir().unwrap();
    let (editor, session) = opened(dir.path());
    let first = save(&editor, session);
    edit(&editor, session);

    let (changes, summary) = diff(&editor, session, ModelAt::Version { version: first }, None);
    let named = named(&changes);
    for want in [
        (ModelItemKind::Param, "smile", ModelChangeKind::Added),
        (ModelItemKind::Node, "hair", ModelChangeKind::Added),
        (ModelItemKind::Node, "face", ModelChangeKind::Changed),
        (ModelItemKind::Animation, "grin", ModelChangeKind::Added),
        (ModelItemKind::Expression, "happy", ModelChangeKind::Added),
        (ModelItemKind::Tuning, "shift", ModelChangeKind::Changed),
    ] {
        assert!(
            named.contains(&(want.0, want.1.to_owned(), want.2)),
            "{want:?} in {named:#?}"
        );
    }
    let value = field(&changes, ModelItemKind::Tuning, "value");
    assert_eq!(
        (value.before.as_deref(), value.after.as_deref()),
        (Some("0"), Some("1"))
    );
    for line in [
        "added param Smile",
        "added node Hair",
        "added animation \"grin\"",
        "added expression \"happy\"",
        "Shift: tuning value 0 → 1",
    ] {
        assert!(
            summary.iter().any(|l| l == line),
            "{line:?} in {summary:#?}"
        );
    }

    let second = save(&editor, session);
    let saved = diff(
        &editor,
        session,
        ModelAt::Version { version: first },
        Some(ModelAt::Version { version: second }),
    );
    assert_eq!(saved.0, changes, "the version saved now is the live model");
    let (back, _) = diff(
        &editor,
        session,
        ModelAt::Version { version: second },
        Some(ModelAt::Version { version: first }),
    );
    assert!(
        self::named(&back).contains(&(
            ModelItemKind::Param,
            "smile".into(),
            ModelChangeKind::Removed
        )),
        "{back:#?}"
    );
    assert_eq!(
        diff(&editor, session, ModelAt::Live, None),
        (Vec::new(), Vec::new())
    );
}

#[test]
fn two_revisions_differ_by_the_edits_between_them_tuning_included() {
    let dir = tempfile::tempdir().unwrap();
    let (editor, session) = opened(dir.path());
    let before = edit(&editor, session);
    let (opened_at, param_at, tuned_at) = (before[0], before[1], before[4]);

    let (changes, summary) = diff(
        &editor,
        session,
        ModelAt::Revision {
            revision: opened_at,
        },
        Some(ModelAt::Revision { revision: param_at }),
    );
    assert_eq!(
        named(&changes),
        [(
            ModelItemKind::Param,
            "smile".to_owned(),
            ModelChangeKind::Added
        )]
    );
    assert_eq!(summary, ["added param Smile"]);
    let plain = match ok(
        &editor,
        Command::ModelDiff {
            session,
            from: ModelAt::Revision {
                revision: opened_at,
            },
            to: Some(ModelAt::Revision { revision: param_at }),
        },
    ) {
        ResponseBody::ModelDiff { plain, .. } => plain,
        other => panic!("{other:?}"),
    };
    assert_eq!(plain, ["Smile: control added"]);

    let last = rev(&editor, session);
    let tuned = diff(
        &editor,
        session,
        ModelAt::Revision { revision: tuned_at },
        Some(ModelAt::Revision { revision: last }),
    );
    assert!(
        tuned.1.iter().any(|l| l == "Shift: tuning value 0 → 1"),
        "{tuned:#?}"
    );

    // Gone back before the tuning, the session keeps the tuned entry's own.
    ok(
        &editor,
        Command::Undo {
            session,
            if_rev: last,
        },
    );
    let (_, summary) = diff(&editor, session, ModelAt::Revision { revision: last }, None);
    assert!(
        summary.iter().any(|l| l == "Shift: tuning value 1 → 0"),
        "{summary:#?}"
    );
}

#[test]
fn a_side_the_session_does_not_have_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (editor, session) = opened(dir.path());
    for (from, code) in [
        (ModelAt::Version { version: 9 }, ErrorCode::NoVersion),
        (
            ModelAt::Revision { revision: 99 },
            ErrorCode::RevisionUnavailable,
        ),
    ] {
        match send(
            &editor,
            Command::ModelDiff {
                session,
                from,
                to: None,
            },
        ) {
            Reply::Err { code: got, .. } => assert_eq!(got, code, "{from:?}"),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_side_is_tagged_by_where_it_is() {
    let wire = serde_json::to_value(Command::ModelDiff {
        session: SessionId(1),
        from: ModelAt::Version { version: 3 },
        to: Some(ModelAt::Revision { revision: 7 }),
    })
    .unwrap();
    assert_eq!(
        wire,
        json!({"cmd": "model_diff", "session": 1,
               "from": {"at": "version", "version": 3},
               "to": {"at": "revision", "revision": 7}})
    );
    let live: Command =
        serde_json::from_value(json!({"cmd": "model_diff", "session": 1, "from": {"at": "live"}}))
            .unwrap();
    assert!(matches!(
        live,
        Command::ModelDiff {
            from: ModelAt::Live,
            to: None,
            ..
        }
    ));
}
