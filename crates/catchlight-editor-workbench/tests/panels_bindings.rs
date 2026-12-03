#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! The bindings panel: adding and editing bindings, the key strips, the
//! cells and deform authoring.

mod common;

use catchlight_editor_protocol::{
    BindingCellValue, BindingParams, BindingTarget, Command, ErrorCode, Interpolate, NodeId,
    ParamId, ResponseBody, ScalarTarget, SessionId,
};
use catchlight_editor_workbench::panels::bindings::{
    self, BindingKey, BindingView, BindingsPanel, BindingsView, DeformField,
};
use catchlight_editor_workbench::{Mode, Workbench};

use common::{Bench, add_group, gated, root};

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

fn param(wb: &mut Workbench, session: SessionId, name: &str, min: f32, max: f32) -> ParamId {
    match wb
        .send(Command::ParamAdd {
            session,
            name: name.into(),
            min,
            max,
            default: 0.0,
            param: None,
        })
        .unwrap()
        .body
    {
        ResponseBody::Param { param } => param,
        other => panic!("{other:?}"),
    }
}

fn group(wb: &mut Workbench, session: SessionId, name: &str) -> NodeId {
    let parent = root(wb, session);
    match wb.send(add_group(session, parent, name)).unwrap().body {
        ResponseBody::Node { node, .. } => node,
        other => panic!("{other:?}"),
    }
}

fn panel(wb: &Workbench, session: SessionId) -> BindingsPanel {
    match wb.replica(session).unwrap().bindings_panel() {
        BindingsView::Panel(panel) => *panel,
        BindingsView::Empty(empty) => panic!("empty: {empty:?}"),
    }
}

fn binding(wb: &Workbench, session: SessionId, target: BindingTarget) -> BindingView {
    panel(wb, session)
        .bindings
        .into_iter()
        .find(|b| b.key.target == target)
        .unwrap()
}

/// A node bound along one param `Angle` (-30..30), with `target` added.
fn bound(target: ScalarTarget) -> (Bench, SessionId, NodeId, ParamId, BindingKey) {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let angle = param(wb, session, "Angle", -30.0, 30.0);
    let node = group(wb, session, "Head");
    wb.select(session, Some(node.clone())).unwrap();
    wb.replica_mut(session).unwrap().set_binding_target(target);
    wb.add_binding(session).unwrap();
    let key = BindingKey {
        target: target.into(),
        param: angle.clone(),
        param_y: None,
    };
    (bench, session, node, angle, key)
}

fn undo_steps(wb: &Workbench, session: SessionId) -> usize {
    wb.replica(session).unwrap().undo_steps()
}

fn rev(wb: &Workbench, session: SessionId) -> u64 {
    wb.replica(session).unwrap().rev()
}

#[test]
fn the_panel_asks_for_a_node_then_a_param() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let empty = |wb: &Workbench| match wb.replica(session).unwrap().bindings_panel() {
        BindingsView::Empty(empty) => Some(empty),
        BindingsView::Panel(_) => None,
    };
    assert_eq!(empty(wb), Some(bindings::NO_NODE_SELECTED));
    let node = group(wb, session, "Head");
    wb.select(session, Some(node)).unwrap();
    assert_eq!(empty(wb), Some(bindings::NO_PARAMS));

    let angle = param(wb, session, "Angle", -1.0, 1.0);
    let blink = param(wb, session, "Blink", 0.0, 1.0);
    let shown = panel(wb, session);
    assert_eq!(shown.param, angle, "the first param when none is selected");
    assert_eq!(shown.node_name, "Head");
    assert_eq!(shown.add.targets.len(), 16);
    assert_eq!(shown.add.targets[0].1, "Position X");
    assert_eq!(shown.add.seconds.len(), 2, "one param, or × Blink");
    assert_eq!(shown.add.seconds[1].1, "× Blink");
    assert!(shown.deform.is_none(), "a group has no mesh");

    // The selected param shows; a choice here holds until it changes.
    let replica = wb.replica_mut(session).unwrap();
    replica.select_param(Some(blink.clone()));
    assert_eq!(panel(wb, session).param, blink);
    wb.replica_mut(session)
        .unwrap()
        .choose_binding_param(angle.clone());
    assert_eq!(panel(wb, session).param, angle);
    wb.replica_mut(session).unwrap().select_param(Some(angle));
    wb.replica_mut(session)
        .unwrap()
        .select_param(Some(blink.clone()));
    assert_eq!(panel(wb, session).param, blink);
}

#[test]
fn bindings_are_added_interpolated_inverted_and_deleted() {
    let (mut bench, session, _, angle, ry) = bound(ScalarTarget::Ry);
    let wb = &mut bench.workbench;
    let view = binding(wb, session, BindingTarget::Ry);
    assert_eq!(view.label, "Rotation Y");
    assert_eq!(view.interpolate, Interpolate::Linear);
    assert_eq!(view.axes.len(), 1);
    assert_eq!(view.rows.len(), 1);
    assert!(
        view.rows[0]
            .iter()
            .all(|cell| !cell.authored && cell.shown.is_empty())
    );
    assert_eq!(view.rows[0][0].placeholder, "Auto");
    assert!(
        view.rows[0][0].title.contains("degrees"),
        "{}",
        view.rows[0][0].title
    );

    // A two-param binding shows under either param.
    let blink = param(wb, session, "Blink", 0.0, 1.0);
    let replica = wb.replica_mut(session).unwrap();
    replica.set_binding_target(ScalarTarget::Tx);
    replica.set_binding_second(Some(blink.clone()));
    wb.add_binding(session).unwrap();
    let tx = binding(wb, session, BindingTarget::Tx);
    assert_eq!(tx.second_label.as_deref(), Some("× Blink"));
    assert_eq!(tx.delete_title, "Delete the tx binding");
    assert_eq!(tx.axes.len(), 2);
    assert!(tx.rows.len() > 1);
    wb.replica_mut(session).unwrap().choose_binding_param(blink);
    assert_eq!(panel(wb, session).bindings.len(), 1);
    wb.replica_mut(session).unwrap().choose_binding_param(angle);

    wb.set_binding_interpolation(session, &ry, Interpolate::Cubic)
        .unwrap();
    assert_eq!(
        binding(wb, session, BindingTarget::Ry).interpolate,
        Interpolate::Cubic
    );

    wb.commit_cell(session, &ry, [0, 0], "10").unwrap();
    wb.commit_cell(session, &ry, [1, 0], "-20").unwrap();
    let steps = undo_steps(wb, session);
    wb.invert_binding(session, &ry).unwrap();
    assert_eq!(undo_steps(wb, session), steps + 1, "one edit");
    let row = &binding(wb, session, BindingTarget::Ry).rows[0];
    assert_eq!(
        (row[0].shown.as_str(), row[1].shown.as_str()),
        ("-10", "20")
    );

    wb.delete_binding(session, &ry).unwrap();
    assert_eq!(panel(wb, session).bindings.len(), 1);
}

#[test]
fn a_cell_commits_in_display_units_and_no_change_sends_nothing() {
    let (mut bench, session, node, _, rz) = bound(ScalarTarget::Rz);
    let wb = &mut bench.workbench;
    let steps = undo_steps(wb, session);
    wb.commit_cell(session, &rz, [1, 0], "90").unwrap();
    assert_eq!(undo_steps(wb, session), steps + 1);
    let cell = binding(wb, session, BindingTarget::Rz).rows[0][1].clone();
    assert!(cell.authored);
    assert_eq!(cell.shown, "90");
    let stored = wb
        .replica(session)
        .unwrap()
        .query(&Command::BindingCellsGet {
            session,
            if_rev: None,
            params: BindingParams::one(rz.param.clone()),
            node,
            target: BindingTarget::Rz,
            cells: vec![[1, 0]],
            include_derived: false,
            vertices: None,
        });
    match &*stored.unwrap() {
        ResponseBody::BindingCells { cells, .. } => match cells[0].value {
            Some(BindingCellValue::Scalar(v)) => {
                assert!((v - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
            }
            ref other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }

    let before = rev(wb, session);
    wb.commit_cell(session, &rz, [1, 0], "90").unwrap();
    wb.commit_cell(session, &rz, [0, 0], "").unwrap();
    wb.commit_cell(session, &rz, [0, 0], "a lot").unwrap();
    assert_eq!(rev(wb, session), before);

    wb.delete_binding(session, &rz).unwrap();
    assert!(panel(wb, session).bindings.is_empty());
}

#[test]
fn a_click_poses_and_the_selected_cell_resets_unsets_and_copies() {
    let (mut bench, session, _, angle, sx) = bound(ScalarTarget::Sx);
    let wb = &mut bench.workbench;
    let width = binding(wb, session, BindingTarget::Sx).rows[0].len();
    assert!(width >= 2);
    let last = u32::try_from(width - 1).unwrap();
    wb.click_cell(session, &sx, [last, 0]).unwrap();
    let view = binding(wb, session, BindingTarget::Sx);
    assert!(view.rows[0][width - 1].selected);
    assert_eq!(view.cell_actions.as_ref().unwrap().cell, [last, 0]);
    assert_eq!(
        wb.replica(session).unwrap().param_value(&angle),
        Some(30.0),
        "posed at the last key"
    );

    wb.reset_cell(session).unwrap();
    assert_eq!(
        binding(wb, session, BindingTarget::Sx).rows[0][width - 1].shown,
        "1",
        "scale's identity"
    );
    wb.commit_cell(session, &sx, [last, 0], "2.5").unwrap();

    // Copy the last cell into the first.
    wb.replica_mut(session).unwrap().toggle_cell_copy();
    let actions = binding(wb, session, BindingTarget::Sx)
        .cell_actions
        .unwrap();
    assert_eq!(
        (actions.copy_armed, actions.copy_label),
        (true, "Pick a cell")
    );
    let steps = undo_steps(wb, session);
    wb.click_cell(session, &sx, [0, 0]).unwrap();
    assert_eq!(undo_steps(wb, session), steps + 1);
    let view = binding(wb, session, BindingTarget::Sx);
    assert_eq!(view.rows[0][0].shown, "2.5");
    assert!(!panel(wb, session).copying, "a copy lands once");
    assert!(view.rows[0][width - 1].selected, "and leaves the selection");

    // Another node's grid starts afresh, and so does this one's on return.
    let node = panel(wb, session).node;
    wb.replica_mut(session).unwrap().toggle_cell_copy();
    let other = group(wb, session, "Other");
    wb.select(session, Some(other)).unwrap();
    wb.select(session, Some(node)).unwrap();
    assert!(!panel(wb, session).copying);
    assert!(
        binding(wb, session, BindingTarget::Sx)
            .cell_actions
            .is_none()
    );
    wb.click_cell(session, &sx, [last, 0]).unwrap();

    // A click on another binding cancels an armed copy.
    wb.replica_mut(session)
        .unwrap()
        .set_binding_target(ScalarTarget::Tx);
    wb.add_binding(session).unwrap();
    let tx = binding(wb, session, BindingTarget::Tx).key;
    wb.replica_mut(session).unwrap().toggle_cell_copy();
    let before = rev(wb, session);
    wb.click_cell(session, &tx, [0, 0]).unwrap();
    assert_eq!(rev(wb, session), before);
    assert!(!panel(wb, session).copying);
    assert!(binding(wb, session, BindingTarget::Tx).rows[0][0].selected);

    wb.click_cell(session, &sx, [0, 0]).unwrap();
    wb.unset_cell(session).unwrap();
    let cell = binding(wb, session, BindingTarget::Sx).rows[0][0].clone();
    assert!(!cell.authored);
    assert!(cell.title.ends_with("interpolated"), "{}", cell.title);
}

#[test]
fn a_key_moves_between_its_neighbours_as_one_edit_at_the_held_revision() {
    let (mut bench, session, node, angle, ty) = bound(ScalarTarget::Ty);
    let wb = &mut bench.workbench;
    let positions = |wb: &Workbench| -> Vec<f32> {
        binding(wb, session, BindingTarget::Ty).axes[0]
            .markers
            .iter()
            .map(|m| m.position)
            .collect()
    };
    let start = positions(wb);
    assert_eq!(start, [0.0, 1.0], "a new binding keys both ends");

    // Insert a key where the param is posed: mid-range.
    let strip = binding(wb, session, BindingTarget::Ty).axes[0].clone();
    assert!(
        strip.can_insert && !strip.can_delete,
        "posed at 0, between the keys"
    );
    wb.insert_key(session, &ty, &angle).unwrap();
    assert_eq!(positions(wb), [0.0, 0.5, 1.0]);
    let strip = binding(wb, session, BindingTarget::Ty).axes[0].clone();
    assert!(!strip.can_insert && strip.can_delete && strip.markers[1].current);

    // A click poses at the key.
    wb.replica_mut(session).unwrap().click_key(&ty, &angle, 2);
    assert_eq!(wb.replica(session).unwrap().param_value(&angle), Some(30.0));

    // Dragged past its neighbour, it stops short of it.
    let replica = wb.replica_mut(session).unwrap();
    replica.begin_key_drag(&ty, &angle, 1);
    replica.drag_key(1.5);
    let dragging = binding(wb, session, BindingTarget::Ty).axes[0].markers[1].clone();
    assert!(dragging.dragging);
    assert!((dragging.position - (1.0 - 1e-4)).abs() < 1e-6);
    wb.replica_mut(session).unwrap().drag_key(0.75);
    let steps = undo_steps(wb, session);
    wb.end_key_drag(session).unwrap();
    assert_eq!(undo_steps(wb, session), steps + 1, "one edit");
    assert_eq!(positions(wb), [0.0, 0.75, 1.0]);
    assert_eq!(
        wb.replica(session).unwrap().param_value(&angle),
        Some(15.0),
        "posed there"
    );

    // A drag that ends where it began only poses.
    let before = rev(wb, session);
    let replica = wb.replica_mut(session).unwrap();
    replica.begin_key_drag(&ty, &angle, 0);
    wb.end_key_drag(session).unwrap();
    assert_eq!(rev(wb, session), before);
    assert_eq!(
        wb.replica(session).unwrap().param_value(&angle),
        Some(-30.0)
    );

    // Another client's edit after the drag began refuses the move.
    wb.replica_mut(session)
        .unwrap()
        .begin_key_drag(&ty, &angle, 1);
    wb.replica_mut(session).unwrap().drag_key(0.25);
    let parent = node;
    let reply = bench.agent(add_group(session, parent, "Elsewhere"));
    common::body(reply);
    let wb = &mut bench.workbench;
    let refusal = wb.end_key_drag(session).unwrap_err();
    assert_eq!(refusal.code, ErrorCode::RevisionConflict);
    assert_eq!(positions(wb), [0.0, 0.75, 1.0], "unmoved");
    assert!(!binding(wb, session, BindingTarget::Ty).axes[0].markers[1].dragging);

    // Delete the key the pose sits on.
    wb.replica_mut(session).unwrap().click_key(&ty, &angle, 1);
    wb.delete_key(session, &ty, &angle).unwrap();
    assert_eq!(positions(wb), [0.0, 1.0]);
}

/// Each vertex's offset after turning the rest mesh `degrees` and scaling
/// it by `scale` about `origin`, then moving it by `(x, y)`: written out
/// with a rotation matrix rather than the panel's sine and cosine pair.
fn expected_offsets(
    verts: &[[f32; 2]],
    origin: [f32; 2],
    (x, y): (f32, f32),
    degrees: f64,
    scale: f64,
) -> Vec<[f32; 2]> {
    let turn = degrees.to_radians();
    let matrix = [[turn.cos(), -turn.sin()], [turn.sin(), turn.cos()]];
    verts
        .iter()
        .map(|&[vx, vy]| {
            let local = [f64::from(vx - origin[0]), f64::from(vy - origin[1])];
            let moved = [
                scale * (matrix[0][0] * local[0] + matrix[0][1] * local[1]),
                scale * (matrix[1][0] * local[0] + matrix[1][1] * local[1]),
            ];
            #[expect(clippy::cast_possible_truncation, reason = "offsets are f32")]
            let offset = [
                (moved[0] - local[0]) as f32 + x,
                (moved[1] - local[1]) as f32 + y,
            ];
            offset
        })
        .collect()
}

#[test]
fn a_mesh_deform_is_authored_at_a_key() {
    let (mut bench, session) = bench();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Cheek.png");
    std::fs::write(&file, SOLID_PNG).unwrap();
    bench.workbench.import_artwork(session, vec![file]).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let part = wb.replica(session).unwrap().selection().cloned().unwrap();
    let puff = param(wb, session, "Puff", 0.0, 2.0);

    let deform = panel(wb, session).deform.unwrap();
    assert_eq!(
        deform
            .keys
            .iter()
            .map(|(_, l)| l.as_str())
            .collect::<Vec<_>>(),
        ["0", "2"],
        "a new binding's keys"
    );
    assert_eq!(
        (deform.x, deform.y, deform.rotate, deform.scale),
        (0.0, 0.0, 0.0, 1.0)
    );

    let replica = wb.replica_mut(session).unwrap();
    replica.choose_deform_key(1);
    assert_eq!(replica.param_value(&puff), Some(2.0), "posed at the key");
    replica.commit_deform_number(DeformField::X, "3");
    replica.commit_deform_number(DeformField::Y, "-1.5");
    replica.commit_deform_number(DeformField::Rotate, "30");
    replica.commit_deform_number(DeformField::Scale, "1.25");
    let deform = panel(wb, session).deform.unwrap();
    assert_eq!(
        (deform.key, deform.x, deform.y, deform.rotate, deform.scale),
        (1, 3.0, -1.5, 30.0, 1.25)
    );

    let steps = undo_steps(wb, session);
    wb.set_deform_key(session).unwrap();
    assert_eq!(undo_steps(wb, session), steps + 1);

    let replica = wb.replica(session).unwrap();
    let mesh = match &*replica
        .query(&Command::MeshGet {
            session,
            node: part.clone(),
            if_rev: None,
        })
        .unwrap()
    {
        ResponseBody::MeshInfo { mesh, .. } => mesh.clone(),
        other => panic!("{other:?}"),
    };
    let expected = expected_offsets(&mesh.verts, mesh.origin, (3.0, -1.5), 30.0, 1.25);
    let written = match &*replica
        .query(&Command::BindingCellsGet {
            session,
            if_rev: None,
            params: BindingParams::one(puff),
            node: part,
            target: BindingTarget::Deform,
            cells: vec![[1, 0]],
            include_derived: false,
            vertices: None,
        })
        .unwrap()
    {
        ResponseBody::BindingCells { cells, .. } => match &cells[0].value {
            Some(BindingCellValue::Offsets(offsets)) => offsets.clone(),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    assert_eq!(written.len(), expected.len());
    for (got, want) in written.iter().zip(&expected) {
        assert!(
            (got[0] - want[0]).abs() < 1e-4 && (got[1] - want[1]).abs() < 1e-4,
            "{got:?} against {want:?}"
        );
    }

    let view = binding(wb, session, BindingTarget::Deform);
    let cells = &view.rows[0];
    assert!(cells[1].authored && cells[1].read_only);
    assert_eq!((cells[0].placeholder, cells[1].placeholder), ("—", "Set"));
    let before = rev(wb, session);
    wb.commit_cell(session, &view.key, [0, 0], "1").unwrap();
    assert_eq!(rev(wb, session), before, "a deform cell takes no number");
    assert_eq!(view.label, "Mesh deform");
}

#[test]
fn mesh_mode_holds_the_bindings() {
    let (mut bench, session) = bench();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Arm.png");
    std::fs::write(&file, SOLID_PNG).unwrap();
    bench.workbench.import_artwork(session, vec![file]).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let angle = param(wb, session, "Angle", -1.0, 1.0);
    wb.add_binding(session).unwrap();
    let tx = binding(wb, session, BindingTarget::Tx).key;
    assert!(!panel(wb, session).inert);

    wb.set_mode(session, Mode::Mesh).unwrap();
    assert!(panel(wb, session).inert);
    let rev = rev(wb, session);
    assert!(wb.commit_cell(session, &tx, [0, 0], "5").is_err());
    assert!(wb.add_binding(session).is_err());
    assert!(wb.set_deform_key(session).is_err());
    assert!(!wb.replica_mut(session).unwrap().click_key(&tx, &angle, 1));
    assert_eq!(wb.replica(session).unwrap().rev(), rev);
}
