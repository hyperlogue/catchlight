#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

//! The Model tab: health, welds and extensions.

mod common;

use std::path::Path;

use catchlight_core::ExtensionKey;
use catchlight_editor_protocol::{
    Command, ExtensionRef, ExtensionSet, ExtensionValueInfo, NodeKindArg, ResponseBody, SessionId,
    SlotId,
};
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::panels::model::{ModelPanel, Opens};

use common::{Bench, add_param, gated, granted, root};

fn open(name: &str) -> (Bench, SessionId, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(Path::new(name).file_name().unwrap());
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(name),
        &file,
    )
    .unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.open_file(&file).unwrap();
    bench.settle();
    let session = bench.workbench.active().unwrap();
    (bench, session, dir)
}

fn empty() -> (Bench, SessionId) {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let session = bench.workbench.new_session().unwrap();
    (bench, session)
}

fn panel(wb: &Workbench, session: SessionId) -> ModelPanel {
    wb.model_panel(session).unwrap()
}

fn undo_steps(wb: &Workbench, session: SessionId) -> usize {
    wb.replica(session).unwrap().undo_steps()
}

#[test]
fn health_counts_and_passes_on_a_real_model() {
    let (bench, session, _dir) = open("assets/characters/lan.clm");
    let health = panel(&bench.workbench, session).health;
    let model = bench.workbench.replica(session).unwrap().model();
    assert_eq!(health.nodes, model.node_count());
    assert_eq!(health.textures, model.texture_ids().len());
    assert!(health.params > 0);
    assert!(health.warnings.is_empty() && health.summary.is_none());
}

#[test]
fn health_lists_what_opening_changed_then_the_check() {
    let (mut bench, session, _dir) = open("tests/models/legacy/format5_spines.clm");
    let opened = bench.workbench.tabs()[0].warnings.clone();
    assert!(!opened.is_empty(), "an older file is changed to open");
    let parent = root(&bench.workbench, session);
    bench
        .workbench
        .send(Command::NodeAdd {
            session,
            parent,
            kind: NodeKindArg::Part,
            name: Some("Blank".into()),
            node: None,
        })
        .unwrap();
    let health = panel(&bench.workbench, session).health;
    assert_eq!(health.warnings[..opened.len()], opened[..]);
    assert!(
        health.warnings[opened.len()..]
            .iter()
            .any(|w| w.contains("\"Blank\" has no texture")),
        "{health:?}"
    );
    assert_eq!(
        health.summary.unwrap(),
        format!("{} warnings", health.warnings.len())
    );
}

#[test]
fn a_weld_weight_is_one_edit_and_removing_it_another() {
    let (mut bench, session, _dir) = open("tests/models/welded_seam.clm");
    let wb = &mut bench.workbench;
    let welds = panel(wb, session).welds;
    assert!(welds.empty.is_none() && welds.can_connect);
    let row = welds.rows[0].clone();
    assert_eq!(row.title, "upper ↔ lower");
    assert_eq!(
        row.pairs.iter().map(|p| p.weight).collect::<Vec<_>>(),
        [1.0, 0.5, 0.0]
    );
    assert_eq!(row.pairs[1].label, "s1 → s1");
    let before = undo_steps(wb, session);

    wb.set_weld_weight(session, &row.a, &row.b, &row.pairs[1].a, 0.25)
        .unwrap();
    assert_eq!(undo_steps(wb, session), before + 1);
    let weights: Vec<_> = panel(wb, session).welds.rows[0]
        .pairs
        .iter()
        .map(|p| p.weight)
        .collect();
    assert_eq!(weights, [1.0, 0.25, 0.0]);
    wb.set_weld_weight(session, &row.a, &row.b, &row.pairs[2].a, 7.0)
        .unwrap();
    assert_eq!(
        panel(wb, session).welds.rows[0].pairs[2].weight,
        1.0,
        "clamped"
    );

    wb.remove_weld(session, &row.a, &row.b).unwrap();
    assert_eq!(undo_steps(wb, session), before + 3);
    let welds = panel(wb, session).welds;
    assert!(welds.rows.is_empty());
    assert_eq!(welds.empty.unwrap().title, "No connected parts");
}

#[test]
fn connecting_two_parts_pairs_their_slots() {
    let (mut bench, session, _dir) = open("tests/models/welded_seam.clm");
    let wb = &mut bench.workbench;
    let row = panel(wb, session).welds.rows[0].clone();
    wb.remove_weld(session, &row.a, &row.b).unwrap();
    let before = undo_steps(wb, session);

    let replica = wb.replica_mut(session).unwrap();
    assert!(replica.start_connecting());
    let connect = panel(wb, session).welds.connecting.unwrap();
    assert_eq!(
        (connect.a.clone(), connect.b.clone()),
        (row.a.clone(), row.b.clone())
    );
    assert_eq!(connect.parts.len(), 2);
    assert_eq!(connect.second.len(), 1, "every part but the first");
    assert_eq!(connect.left.len(), 3);
    assert!(connect.warning.is_none() && !connect.can_create);
    assert!(wb.create_weld(session).is_err(), "nothing paired");

    let s = |id: &str| SlotId::new(id).unwrap();
    let replica = wb.replica_mut(session).unwrap();
    replica.connect_pair(s("s0"), Some(s("s1"))).unwrap();
    replica.connect_pair(s("s1"), Some(s("s0"))).unwrap();
    let connect = panel(wb, session).welds.connecting.unwrap();
    assert!(connect.can_create);
    assert_eq!(connect.left[0].paired, Some(s("s1")));
    assert_eq!(
        connect.left[2].options,
        [s("s2")],
        "slots another pair took are not offered"
    );

    // Choosing the second part as the first swaps them and starts over.
    wb.replica_mut(session)
        .unwrap()
        .connect_first(row.b.clone())
        .unwrap();
    let connect = panel(wb, session).welds.connecting.unwrap();
    assert_eq!(
        (connect.a.clone(), connect.b.clone()),
        (row.b.clone(), row.a.clone())
    );
    assert!(connect.left.iter().all(|c| c.paired.is_none()));

    wb.replica_mut(session)
        .unwrap()
        .connect_pair(s("s2"), Some(s("s2")))
        .unwrap();
    wb.create_weld(session).unwrap();
    assert_eq!(undo_steps(wb, session), before + 1);
    let welds = panel(wb, session).welds;
    assert!(welds.connecting.is_none());
    assert_eq!(welds.rows[0].title, "lower ↔ upper");
    assert_eq!(welds.rows[0].pairs[0].weight, 0.5);
}

#[test]
fn a_model_with_one_part_cannot_connect() {
    let (mut bench, session) = empty();
    let parent = root(&bench.workbench, session);
    bench
        .workbench
        .send(Command::NodeAdd {
            session,
            parent,
            kind: NodeKindArg::Part,
            name: Some("Only".into()),
            node: None,
        })
        .unwrap();
    assert!(!panel(&bench.workbench, session).welds.can_connect);
    assert!(
        !bench
            .workbench
            .replica_mut(session)
            .unwrap()
            .start_connecting()
    );
}

#[test]
fn an_extension_is_added_edited_with_valid_and_invalid_json_and_deleted() {
    let (mut bench, session) = empty();
    let wb = &mut bench.workbench;
    assert!(panel(wb, session).extensions.rows.is_empty());
    wb.replica_mut(session).unwrap().new_extension();
    let editor = panel(wb, session).extensions.editor.unwrap();
    assert!(editor.key_editable && !editor.read_only);
    assert_eq!(editor.value, "{\n  \n}");
    let rev = wb.replica(session).unwrap().rev();

    assert!(wb.save_extension(session, "notes", "{}").is_err());
    let editor = panel(wb, session).extensions.editor.unwrap();
    assert_eq!(
        editor.problem.as_deref(),
        Some("A key has a dot, such as editor.notes.")
    );
    assert!(
        wb.save_extension(session, "editor.notes", "{ nope")
            .is_err()
    );
    let editor = panel(wb, session).extensions.editor.unwrap();
    assert_eq!(
        editor.problem.as_deref(),
        Some("Enter valid JSON before saving.")
    );
    assert_eq!(wb.replica(session).unwrap().rev(), rev, "nothing was sent");
    assert!(wb.notices().is_empty(), "a problem shows in the editor");

    let before = undo_steps(wb, session);
    wb.save_extension(session, " editor.notes ", r#"{"todo": 1}"#)
        .unwrap();
    assert_eq!(undo_steps(wb, session), before + 1);
    let extensions = panel(wb, session).extensions;
    assert!(extensions.editor.is_none());
    let row = &extensions.rows[0];
    assert_eq!(
        (
            row.key.as_str(),
            row.description.as_str(),
            row.opens,
            row.can_delete
        ),
        ("editor.notes", "JSON", Some(Opens::Edit), true)
    );

    assert!(
        wb.replica_mut(session)
            .unwrap()
            .open_extension("editor.notes")
    );
    let editor = panel(wb, session).extensions.editor.unwrap();
    assert_eq!(
        (editor.key.as_str(), editor.key_editable),
        ("editor.notes", false)
    );
    assert_eq!(editor.value, "{\n  \"todo\": 1\n}");
    wb.save_extension(session, "ignored.key", r#"{"todo": 2}"#)
        .unwrap();
    assert_eq!(undo_steps(wb, session), before + 2);
    let model = wb.replica(session).unwrap().model();
    assert_eq!(model.extensions().len(), 1);

    wb.delete_extension(session, "editor.notes").unwrap();
    assert_eq!(undo_steps(wb, session), before + 3);
    assert!(panel(wb, session).extensions.rows.is_empty());
}

#[test]
fn a_maintained_extension_keeps_its_references_through_an_edit() {
    let (mut bench, session) = empty();
    let wb = &mut bench.workbench;
    let param = add_param(wb, session);
    wb.send(Command::ExtensionSet {
        session,
        key: ExtensionKey::new("rig.notes").unwrap(),
        value: ExtensionSet::Maintained {
            version: 3,
            refs: vec![ExtensionRef::Param(param.clone())],
            value: Some(serde_json::json!({"a": 1})),
        },
    })
    .unwrap();
    let row = panel(wb, session).extensions.rows[0].clone();
    assert_eq!(row.description, "Version 3, 1 reference");
    assert!(wb.replica_mut(session).unwrap().open_extension("rig.notes"));
    let editor = panel(wb, session).extensions.editor.unwrap();
    assert_eq!(editor.value_label, "JSON payload");
    let maintained = editor.maintained.unwrap();
    assert!(maintained.text.starts_with("Version 3."));
    assert_eq!(maintained.refs, [format!("Param {param}")]);

    wb.save_extension(session, "", r#"{"a": 2}"#).unwrap();
    let session_extensions = match wb
        .replica(session)
        .unwrap()
        .query(&Command::Extensions { session })
        .unwrap()
        .as_ref()
        .clone()
    {
        ResponseBody::Extensions { extensions } => extensions,
        other => panic!("{other:?}"),
    };
    assert!(matches!(
        &session_extensions[0].value,
        ExtensionValueInfo::Maintained { version: 3, refs, value: Some(v), .. }
            if refs == &[ExtensionRef::Param(param)] && v == &serde_json::json!({"a": 2})
    ));
}

#[test]
fn the_formats_own_extensions_are_view_only() {
    let (mut bench, session, _dir) = open("assets/characters/lan.clm");
    let wb = &mut bench.workbench;
    let rows = panel(wb, session).extensions.rows;
    let humanoid = rows
        .iter()
        .find(|r| r.key == "catchlight.humanoid")
        .unwrap();
    assert_eq!(
        (humanoid.opens, humanoid.can_delete),
        (Some(Opens::View), false)
    );
    assert!(humanoid.description.starts_with("Version "));

    assert!(
        wb.replica_mut(session)
            .unwrap()
            .open_extension("catchlight.humanoid")
    );
    let editor = panel(wb, session).extensions.editor.unwrap();
    assert!(editor.read_only);
    assert_eq!((editor.dismiss_label, editor.save_label), ("Close", None));
    assert!(!editor.maintained.unwrap().refs.is_empty());
    let rev = wb.replica(session).unwrap().rev();
    assert!(wb.save_extension(session, "", "{}").is_err());
    assert!(wb.delete_extension(session, "catchlight.humanoid").is_err());
    assert_eq!(wb.replica(session).unwrap().rev(), rev);
    wb.replica_mut(session).unwrap().close_extension();
    assert!(panel(wb, session).extensions.editor.is_none());
}
