#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! The properties panel: the inspector's fields and commits, masks, slots,
//! the mesh summary and the motion response editor.

mod common;

use std::f32::consts::FRAC_PI_2;
use std::path::PathBuf;

use catchlight_editor_protocol::{
    BlendMode, Command, MaskMode, NodeId, NodeKindArg, ParamId, ResponseBody, SessionId,
};
use catchlight_editor_workbench::panels::properties::{
    self, Control, FlagField, NodeProperties, NumberField, PropertiesView, ResponseNumber,
    SourceKey,
};
use catchlight_editor_workbench::{Generate, Mode, Workbench};

use common::{Bench, gated, granted, root};

/// A 4 × 4 opaque red PNG.
const SOLID_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x04, 0x08, 0x06, 0x00, 0x00, 0x00, 0xa9, 0xf1, 0x9e,
    0x7e, 0x00, 0x00, 0x00, 0x12, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x19, 0x33, 0x90, 0x2e, 0x00, 0x00, 0x3c, 0x40, 0x1f, 0xe1, 0xe0, 0x81, 0x77, 0xb4, 0x00,
    0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

fn bench() -> (Bench, SessionId) {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let session = bench.workbench.new_session().unwrap();
    (bench, session)
}

fn add(wb: &mut Workbench, session: SessionId, kind: NodeKindArg, name: &str) -> NodeId {
    let parent = root(wb, session);
    match wb
        .send(Command::NodeAdd {
            session,
            parent,
            kind,
            name: Some(name.into()),
            node: None,
        })
        .unwrap()
        .body
    {
        ResponseBody::Node { node, .. } => node,
        other => panic!("expected Node, got {other:?}"),
    }
}

/// A part with art and a 2 × 2 grid mesh, imported as a person would.
fn part(bench: &mut Bench, session: SessionId, name: &str) -> NodeId {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(format!("{name}.png"));
    std::fs::write(&file, SOLID_PNG).unwrap();
    bench.workbench.import_artwork(session, vec![file]).unwrap();
    bench.settle();
    bench
        .workbench
        .replica(session)
        .unwrap()
        .selection()
        .cloned()
        .unwrap()
}

fn shown(wb: &Workbench, session: SessionId) -> NodeProperties {
    match wb.replica(session).unwrap().properties_panel() {
        PropertiesView::Node(node) => *node,
        PropertiesView::Empty(empty) => panic!("nothing shown: {empty:?}"),
    }
}

/// Every inspector row's label, section by section.
fn labels(view: &NodeProperties) -> Vec<Vec<&'static str>> {
    view.inspector
        .iter()
        .map(|section| section.rows.iter().map(|row| row.label).collect())
        .collect()
}

fn numbers(view: &NodeProperties, label: &str) -> Vec<(f32, String)> {
    let row = view
        .inspector
        .iter()
        .flat_map(|s| &s.rows)
        .find(|row| row.label == label)
        .unwrap();
    match &row.control {
        Control::Numbers(inputs) => inputs.iter().map(|i| (i.value, i.shown.clone())).collect(),
        other => panic!("{label} is {other:?}"),
    }
}

fn rev(wb: &Workbench, session: SessionId) -> u64 {
    wb.replica(session).unwrap().rev()
}

#[test]
fn nothing_selected_shows_the_empty_state() {
    let (bench, session) = bench();
    match bench.workbench.replica(session).unwrap().properties_panel() {
        PropertiesView::Empty(empty) => assert_eq!(empty, properties::NO_NODE_SELECTED),
        PropertiesView::Node(_) => panic!("a node is shown"),
    }
}

#[test]
fn the_inspector_shows_what_each_kind_carries() {
    let (mut bench, session) = bench();
    let common = [
        vec!["Name"],
        vec!["Position", "Rotation", "Scale", "Z order", "Lock to root"],
    ];

    let wb = &mut bench.workbench;
    let root = root(wb, session);
    let group = add(wb, session, NodeKindArg::Group, "Group");
    wb.select(session, Some(group.clone())).unwrap();
    let view = shown(wb, session);
    assert_eq!(labels(&view)[..2], common);
    assert_eq!(labels(&view)[2], ["Enabled"]);
    assert_eq!(labels(&view).len(), 3);
    assert!(view.masks.is_none() && view.mesh.is_none() && view.slots.is_none());
    assert!(!view.replace_artwork);
    assert_eq!((view.kind_label, view.icon), ("Group", "group"));
    let wide: Vec<&str> = view
        .inspector
        .iter()
        .flat_map(|s| &s.rows)
        .filter(|row| row.wide())
        .map(|row| row.label)
        .collect();
    assert_eq!(wide, ["Position", "Rotation"], "three axes span the row");
    assert_eq!(
        view.identity,
        [("Node ID", group.to_string()), ("Parent", root.to_string())]
    );

    let composite = add(wb, session, NodeKindArg::Composite, "Composite");
    wb.select(session, Some(composite)).unwrap();
    let view = shown(wb, session);
    let all = labels(&view);
    assert!(
        all[2].contains(&"Opacity") && all[2].contains(&"Blend"),
        "{all:?}"
    );
    assert!(!all[2].contains(&"Texture"));
    assert_eq!(all[3], ["Propagate mesh group"]);
    assert!(view.masks.is_some(), "a composite takes masks");
    assert!(view.slots.is_none());

    let mesh_group = add(wb, session, NodeKindArg::MeshGroup, "Mesh group");
    wb.select(session, Some(mesh_group)).unwrap();
    let view = shown(wb, session);
    assert_eq!(labels(&view).last().unwrap(), &["Translate children"]);
    assert!(
        view.mesh.as_ref().unwrap().edit_on_artwork.is_none(),
        "only a part edits on art"
    );
    assert!(view.masks.is_none());

    let response = add(wb, session, NodeKindArg::MotionResponse, "Spring");
    wb.select(session, Some(response)).unwrap();
    let view = shown(wb, session);
    assert!(view.motion_response.is_some());
    assert_eq!(view.kind_label, "Motion response");

    let bare = add(wb, session, NodeKindArg::Part, "Bare");
    wb.select(session, Some(bare)).unwrap();
    let view = shown(wb, session);
    let all = labels(&view);
    assert_eq!(
        all[2],
        [
            "Enabled",
            "Opacity",
            "Mask threshold",
            "Blend",
            "Tint",
            "Screen tint",
            "Texture"
        ]
    );
    assert!(view.replace_artwork && view.slots.is_some() && view.masks.is_some());
    let mesh = view.mesh.unwrap();
    assert_eq!(
        mesh.edit_on_artwork,
        Some(false),
        "no art to edit a mesh on"
    );
    assert_eq!(
        mesh.hint,
        Some("Add artwork to generate a mesh from its silhouette.")
    );

    let art = part(&mut bench, session, "Art");
    bench.workbench.select(session, Some(art)).unwrap();
    let view = shown(&bench.workbench, session);
    let mesh = view.mesh.unwrap();
    assert_eq!((mesh.vertices, mesh.triangles), (9, 8));
    assert_eq!(mesh.badge, "9 vertices");
    assert_eq!((mesh.edit_on_artwork, mesh.hint), (Some(true), None));
    let texture = view
        .inspector
        .iter()
        .flat_map(|s| &s.rows)
        .find_map(|row| match &row.control {
            Control::Texture { value, options } => Some((value.clone(), options.clone())),
            _ => None,
        })
        .unwrap();
    assert!(texture.0.is_some());
    assert_eq!(texture.1[0], (None, "none".to_owned()));
    assert_eq!(texture.1[1].1, format!("{} (4×4)", texture.0.unwrap()));
}

#[test]
fn a_commit_with_no_change_sends_nothing() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let node = add(wb, session, NodeKindArg::Part, "Part");
    wb.select(session, Some(node.clone())).unwrap();
    let before = rev(wb, session);

    wb.commit_node_name(session, node.clone(), "Part").unwrap();
    wb.commit_node_number(session, node.clone(), NumberField::Translate(0), "0")
        .unwrap();
    wb.commit_node_number(session, node.clone(), NumberField::Translate(0), "")
        .unwrap();
    wb.commit_node_number(session, node.clone(), NumberField::Translate(0), "left")
        .unwrap();
    wb.commit_node_number(session, node.clone(), NumberField::Opacity, "1.5")
        .unwrap();
    wb.commit_node_flag(session, node.clone(), FlagField::Enabled, true)
        .unwrap();
    wb.commit_blend_mode(session, node.clone(), BlendMode::Normal)
        .unwrap();
    wb.commit_texture(session, node.clone(), None).unwrap();
    assert_eq!(rev(wb, session), before);

    wb.commit_node_number(session, node.clone(), NumberField::Translate(1), "12.5")
        .unwrap();
    wb.commit_node_number(session, node.clone(), NumberField::Opacity, "0.25")
        .unwrap();
    wb.commit_node_number(session, node.clone(), NumberField::Tint(1), "0.5")
        .unwrap();
    wb.commit_blend_mode(session, node.clone(), BlendMode::ColorDodge)
        .unwrap();
    wb.commit_node_flag(session, node.clone(), FlagField::LockToRoot, true)
        .unwrap();
    assert_eq!(rev(wb, session), before + 5, "one edit each");
    let view = shown(wb, session);
    assert_eq!(numbers(&view, "Position")[1].0, 12.5);
    assert_eq!(numbers(&view, "Opacity")[0].0, 0.25);
    assert_eq!(
        numbers(&view, "Tint")
            .iter()
            .map(|n| n.0)
            .collect::<Vec<_>>(),
        [1.0, 0.5, 1.0],
        "the other channels are kept"
    );
    let blend = view
        .inspector
        .iter()
        .flat_map(|s| &s.rows)
        .find_map(|row| match &row.control {
            Control::Blend { value, options } => Some((*value, options[2].1.clone())),
            _ => None,
        })
        .unwrap();
    assert_eq!(blend, (BlendMode::ColorDodge, "Color dodge".to_owned()));

    let before = rev(wb, session);
    wb.commit_node_number(session, node, NumberField::Translate(1), "12.5")
        .unwrap();
    assert_eq!(rev(wb, session), before);
}

#[test]
fn rotations_are_shown_and_entered_in_degrees() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let node = add(wb, session, NodeKindArg::Group, "Group");
    wb.select(session, Some(node.clone())).unwrap();
    wb.commit_node_number(session, node.clone(), NumberField::Rotate(2), "90")
        .unwrap();
    let replica = wb.replica(session).unwrap();
    let stored = replica
        .model()
        .node(&node)
        .unwrap()
        .properties
        .transform
        .rotation;
    assert!((stored[2] - FRAC_PI_2).abs() < 1e-6, "{stored:?}");
    let view = shown(wb, session);
    let rotation = numbers(&view, "Rotation");
    assert_eq!(rotation[2].1, "90");
    assert!((rotation[2].0 - 90.0).abs() < 1e-4);

    let before = rev(wb, session);
    wb.commit_node_number(session, node.clone(), NumberField::Rotate(2), "90")
        .unwrap();
    assert_eq!(rev(wb, session), before, "the shown value is no change");
    wb.commit_node_number(session, node.clone(), NumberField::Rotate(2), "-45.5")
        .unwrap();
    let stored = wb
        .replica(session)
        .unwrap()
        .model()
        .node(&node)
        .unwrap()
        .properties
        .transform
        .rotation;
    assert!((stored[2] - (-45.5_f32).to_radians()).abs() < 1e-6);
}

#[test]
fn a_mask_mode_change_rewrites_every_mask_in_one_edit() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let target = add(wb, session, NodeKindArg::Part, "Target");
    let a = add(wb, session, NodeKindArg::Part, "A");
    let b = add(wb, session, NodeKindArg::Part, "B");
    wb.select(session, Some(target.clone())).unwrap();
    let masks = shown(wb, session).masks.unwrap();
    assert_eq!(
        masks
            .sources
            .iter()
            .map(|(_, n)| n.as_str())
            .collect::<Vec<_>>(),
        ["A", "B"]
    );
    assert!(!masks.can_add && !masks.open_by_default);
    assert!(masks.hint.is_some());

    let before = rev(wb, session);
    wb.add_mask(session, target.clone()).unwrap();
    assert_eq!(rev(wb, session), before, "no source chosen");
    for source in [&a, &b] {
        wb.replica_mut(session)
            .unwrap()
            .choose_mask_source(&target, Some(source.clone()));
        assert!(shown(wb, session).masks.unwrap().can_add);
        wb.add_mask(session, target.clone()).unwrap();
    }
    let masks = shown(wb, session).masks.unwrap();
    assert_eq!(masks.chosen, None, "the choice clears once added");
    assert!(masks.open_by_default && masks.hint.is_none());
    assert_eq!(
        masks
            .rows
            .iter()
            .map(|r| (r.source_name.as_str(), r.mode))
            .collect::<Vec<_>>(),
        [("A", MaskMode::Mask), ("B", MaskMode::Mask)]
    );

    let steps = wb.replica(session).unwrap().undo_steps();
    wb.set_mask_mode(session, target.clone(), 0, MaskMode::Dodge)
        .unwrap();
    assert_eq!(wb.replica(session).unwrap().undo_steps(), steps + 1);
    let masks = shown(wb, session).masks.unwrap();
    assert_eq!(
        masks
            .rows
            .iter()
            .map(|r| (r.source.clone(), r.mode))
            .collect::<Vec<_>>(),
        [(a, MaskMode::Dodge), (b.clone(), MaskMode::Mask)],
        "order kept"
    );
    wb.undo(session).unwrap();
    assert_eq!(
        shown(wb, session).masks.unwrap().rows[0].mode,
        MaskMode::Mask,
        "one undo"
    );

    wb.remove_mask(session, target, 0).unwrap();
    let rows = shown(wb, session).masks.unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].source, b);
    assert_eq!(rows[0].remove_label, "Remove mask 1");
}

#[test]
fn slots_add_fill_clear_and_delete() {
    let (mut bench, session) = bench();
    let node = part(&mut bench, session, "Arm");
    let wb = &mut bench.workbench;
    wb.add_slot(session, node.clone()).unwrap();
    wb.add_slot(session, node.clone()).unwrap();
    let slots = shown(wb, session).slots.unwrap();
    assert_eq!(slots.rows.len(), 2);
    assert!(!slots.open_by_default);
    let first = slots.rows[0].clone();
    let name = first.slot.to_string();
    assert_eq!(
        [&first.vertex_label, &first.clear_label, &first.delete_label],
        [
            &format!("{name} vertex"),
            &format!("Clear {name}"),
            &format!("Delete {name}")
        ]
    );
    assert_eq!(
        (first.vertex, first.shown, first.can_fill),
        (None, 0, Some(true))
    );
    assert_eq!(first.rule.max, Some(8.0), "nine vertices");

    let before = rev(wb, session);
    wb.commit_slot_vertex(session, node.clone(), first.slot.clone(), "0")
        .unwrap();
    wb.commit_slot_vertex(session, node.clone(), first.slot.clone(), "9")
        .unwrap();
    wb.commit_slot_vertex(session, node.clone(), first.slot.clone(), "2.5")
        .unwrap();
    assert_eq!(
        rev(wb, session),
        before,
        "unchanged, past the last vertex, or not whole"
    );
    wb.commit_slot_vertex(session, node.clone(), first.slot.clone(), "4")
        .unwrap();
    wb.fill_slot(session, node.clone(), slots.rows[1].slot.clone(), 0)
        .unwrap();
    let rows = shown(wb, session).slots.unwrap().rows;
    assert_eq!((rows[0].vertex, rows[0].can_fill), (Some(4), None));
    assert_eq!(rows[1].vertex, Some(0));

    wb.clear_slot(session, node.clone(), first.slot.clone())
        .unwrap();
    assert_eq!(shown(wb, session).slots.unwrap().rows[0].vertex, None);
    wb.delete_slot(session, node, first.slot).unwrap();
    let rows = shown(wb, session).slots.unwrap().rows;
    assert_eq!(rows.len(), 1);

    assert!(shown(wb, session).emptied_warning.is_none());
}

#[test]
fn a_mesh_apply_that_empties_slots_asks_for_them_until_another_mode() {
    let (mut bench, session) = bench();
    let node = part(&mut bench, session, "Arm");
    let wb = &mut bench.workbench;
    wb.add_slot(session, node.clone()).unwrap();
    let slot = shown(wb, session).slots.unwrap().rows[0].slot.clone();
    wb.fill_slot(session, node, slot.clone(), 8).unwrap();

    wb.set_mode(session, Mode::Mesh).unwrap();
    bench
        .workbench
        .generate_mesh(session, Generate::Grid { cols: 3, rows: 3 })
        .unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    wb.apply_mesh(session).unwrap();
    assert_eq!(wb.replica(session).unwrap().mode(), Mode::Arrange);
    assert_eq!(
        shown(wb, session).emptied_warning.unwrap(),
        format!("Mesh applied. Reassign slots: {slot}. Open the Slots section below.")
    );
    assert_eq!(shown(wb, session).slots.unwrap().rows[0].vertex, None);

    wb.set_mode(session, Mode::Mesh).unwrap();
    wb.set_mode(session, Mode::Arrange).unwrap();
    assert!(
        shown(wb, session).emptied_warning.is_none(),
        "entering mesh mode clears it"
    );
}

#[test]
fn mesh_mode_holds_the_properties() {
    let (mut bench, session) = bench();
    let node = part(&mut bench, session, "Arm");
    let wb = &mut bench.workbench;
    assert!(!shown(wb, session).inert);
    wb.set_mode(session, Mode::Mesh).unwrap();
    assert!(shown(wb, session).inert);
    let before = wb.replica(session).unwrap().rev();
    let refusal = wb
        .commit_node_number(session, node.clone(), NumberField::Opacity, "0.5")
        .unwrap_err();
    assert!(refusal.message.contains("Apply or cancel your mesh"));
    assert!(wb.add_slot(session, node).is_err());
    assert_eq!(wb.replica(session).unwrap().rev(), before);
}

fn new_param(wb: &mut Workbench, session: SessionId, name: &str, default: f32) -> ParamId {
    match wb
        .send(Command::ParamAdd {
            session,
            name: name.into(),
            min: -1.0,
            max: 1.0,
            default,
            param: None,
        })
        .unwrap()
        .body
    {
        ResponseBody::Param { param } => param,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_motion_response_editor() {
    let (mut bench, session) = bench();
    let arm = part(&mut bench, session, "Arm");
    let wb = &mut bench.workbench;
    wb.add_slot(session, arm.clone()).unwrap();
    let slot = shown(wb, session).slots.unwrap().rows[0].slot.clone();
    let angle = new_param(wb, session, "Angle", 0.0);
    new_param(wb, session, "Lean", 0.5);
    let sway = new_param(wb, session, "Sway", 0.0);
    let spring = add(wb, session, NodeKindArg::MotionResponse, "Spring");
    wb.select(session, Some(spring.clone())).unwrap();

    let view = shown(wb, session).motion_response.unwrap();
    assert!(view.inputs.is_empty());
    assert_eq!(
        view.choices
            .iter()
            .map(|c| c.label.as_str())
            .collect::<Vec<_>>(),
        ["Angle", "Lean", "Sway", &format!("Arm / {slot}")]
    );
    assert_eq!(
        view.outputs
            .iter()
            .map(|(_, l)| l.as_str())
            .collect::<Vec<_>>(),
        ["No art output", "Angle", "Sway"],
        "only params resting at zero"
    );

    wb.add_response_input(session, spring.clone(), &SourceKey::Param(angle.clone()))
        .unwrap();
    wb.set_response_output(session, spring.clone(), Some(sway.clone()))
        .unwrap();
    let view = shown(wb, session).motion_response.unwrap();
    assert_eq!(view.inputs[0].source, SourceKey::Param(angle.clone()));
    assert_eq!(view.inputs[0].gain, 1.0);
    assert_eq!(view.inputs[0].gain_label, "Input 1 gain");
    let chosen = view.inputs[0].chosen.unwrap();
    assert_eq!(view.choices[chosen].key, view.inputs[0].source);
    assert_eq!(view.output, Some(sway.clone()));
    assert_eq!(
        view.outputs
            .iter()
            .map(|(_, l)| l.as_str())
            .collect::<Vec<_>>(),
        ["No art output", "Sway"],
        "a pose input is no output"
    );
    assert!(
        !view
            .choices
            .iter()
            .any(|c| c.key == SourceKey::Param(sway.clone())),
        "a driven param is no input"
    );

    let before = rev(wb, session);
    wb.commit_response_number(session, spring.clone(), ResponseNumber::Period, "0")
        .unwrap();
    wb.commit_response_number(session, spring.clone(), ResponseNumber::Gain(0), "1")
        .unwrap();
    assert_eq!(rev(wb, session), before, "below the minimum, or unchanged");
    wb.commit_response_number(session, spring.clone(), ResponseNumber::Period, "0.8")
        .unwrap();
    wb.commit_response_number(session, spring.clone(), ResponseNumber::DampingRatio, "0.3")
        .unwrap();
    wb.commit_response_number(session, spring.clone(), ResponseNumber::Gain(0), "-2")
        .unwrap();

    let key = SourceKey::Slot(arm, slot);
    wb.set_response_source(session, spring.clone(), 0, &key)
        .unwrap();
    wb.commit_response_number(session, spring.clone(), ResponseNumber::Angle(0), "30")
        .unwrap();
    wb.commit_response_number(
        session,
        spring.clone(),
        ResponseNumber::ReferenceLength(0),
        "50",
    )
    .unwrap();
    let view = shown(wb, session).motion_response.unwrap();
    assert_eq!((view.period_s, view.damping_ratio), (0.8, 0.3));
    assert_eq!(view.inputs[0].source, key);
    assert_eq!(view.inputs[0].gain, -2.0, "a new source keeps the gain");
    assert_eq!(view.inputs[0].slot, Some((30.0, 50.0)));
    assert!(view.outputs.iter().any(|(p, _)| p.as_ref() == Some(&angle)));

    // A child response may listen to its parent.
    let child = match wb
        .send(Command::NodeAdd {
            session,
            parent: spring.clone(),
            kind: NodeKindArg::MotionResponse,
            name: Some("Tip".into()),
            node: None,
        })
        .unwrap()
        .body
    {
        ResponseBody::Node { node, .. } => node,
        other => panic!("{other:?}"),
    };
    wb.select(session, Some(child)).unwrap();
    let view = shown(wb, session).motion_response.unwrap();
    assert_eq!(view.choices[0].key, SourceKey::Parent);
    assert_eq!(view.choices[0].label, "Parent response");
    assert!(
        !view.outputs.iter().any(|(p, _)| p.as_ref() == Some(&sway)),
        "another response drives it"
    );

    wb.select(session, Some(spring.clone())).unwrap();
    wb.remove_response_input(session, spring, 0).unwrap();
    assert!(
        shown(wb, session)
            .motion_response
            .unwrap()
            .inputs
            .is_empty()
    );
}

#[test]
fn a_parts_artwork_is_replaced_from_a_file_on_a_job() {
    let (mut bench, session) = bench();
    let node = part(&mut bench, session, "Face");
    let old = shown(&bench.workbench, session)
        .inspector
        .iter()
        .flat_map(|s| s.rows.clone())
        .find_map(|row| match row.control {
            Control::Texture { value, .. } => value,
            _ => None,
        })
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file: PathBuf = dir.path().join("face.tga");
    let refusal = bench
        .workbench
        .replace_artwork(session, node.clone(), dir.path().join("face.jpg"))
        .unwrap_err();
    assert!(
        refusal
            .message
            .starts_with("Choose PNG, TGA or WebP artwork.")
    );
    std::fs::write(&file, b"not a targa").unwrap();
    bench
        .workbench
        .replace_artwork(session, node.clone(), file)
        .unwrap();
    bench.settle();
    let notice = bench.workbench.notices().last().unwrap().text.clone();
    assert!(!notice.is_empty());

    let png = dir.path().join("face.png");
    std::fs::write(&png, SOLID_PNG).unwrap();
    bench.workbench.replace_artwork(session, node, png).unwrap();
    bench.settle();
    let view = shown(&bench.workbench, session);
    let artwork = bench.workbench.replica(session).unwrap().artwork_panel();
    assert_eq!(artwork.rows.len(), 1, "the old texture went");
    assert_ne!(artwork.rows[0].texture, old);
    assert_eq!(artwork.rows[0].owners[0].0, view.node);
}

#[test]
fn every_node_of_a_real_model_is_described() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/characters/lan.clm"
    );
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench
        .workbench
        .open_file(std::path::Path::new(path))
        .unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let session = wb.active().unwrap();
    let nodes: Vec<NodeId> = wb
        .replica(session)
        .unwrap()
        .structure_panel()
        .rows
        .iter()
        .map(|row| row.node.clone())
        .collect();
    assert!(nodes.len() > 20);
    let mut responses = 0;
    for node in nodes {
        wb.select(session, Some(node.clone())).unwrap();
        let view = shown(wb, session);
        assert_eq!(view.node, node);
        let info = wb
            .replica(session)
            .unwrap()
            .model()
            .node(&node)
            .unwrap()
            .properties
            .clone();
        let rotation = numbers(&view, "Rotation");
        assert!((rotation[2].0 - info.transform.rotation[2].to_degrees()).abs() < 1e-3);
        responses += usize::from(view.motion_response.is_some());
    }
    assert!(responses > 0, "lan has motion responses");
}
