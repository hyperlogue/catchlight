//! Record mode against a real host: entering and leaving it, arming a
//! recording, the gestures that record keypoints, the dock's data and
//! actions, and what stops a recording.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

mod common;

use std::path::Path;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{
    BindingAddArgs, BindingInfo, BindingParams, BindingTarget, Camera, Command, EditOp,
    MeshSetArgs, NodeId, NodeKind, NodeKindArg, NodePatch, ParamId, Request, ResponseBody,
    SessionId, TextureEncoding,
};
use catchlight_editor_server::Attachments;
use catchlight_editor_workbench::gizmo::{VERTEX_DOT_FILL, VERTEX_DOT_LIT_FILL};
use catchlight_editor_workbench::record::{
    Axis, Channel, InspectorBody, InspectorView, KeyLayout, KeysView, MOVED, NO_NODE, NO_PARAM,
    NO_VERTICES, RecordDock, RecordInspector, RecordedField, STOPPED, Step, display,
};
use catchlight_editor_workbench::{
    Color, Gizmo, Key, KeyEvent, Mode, Modifiers, NoticeLevel, OverlayStyle, PointerEvent,
    Primitive, RecordTool, Replica, Stroke, VertexLayout, Workbench,
};

use common::{Bench, add_group, body, gated, granted, root};

/// An opaque 4-texel square TGA.
fn artwork() -> Vec<u8> {
    let mut bytes = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 4, 0, 32, 0x28];
    for _ in 0..16 {
        bytes.extend_from_slice(&[40, 80, 160, 255]);
    }
    bytes
}

/// 800 by 600 logical pixels at one world unit per pixel: world `(x, y)` is
/// at screen `(400 + x, 300 - y)`.
const SIZE: [u32; 2] = [800, 600];

/// - `Panel`, a textured 100-unit square part centred on the origin, its
///   vertices counter-clockwise from the bottom-left.
/// - `Body`, an empty group.
/// - `Angle`, a param over -1..1 with its default at 0.
struct Rig {
    bench: Bench,
    session: SessionId,
    panel: NodeId,
    body: NodeId,
    angle: ParamId,
}

impl Rig {
    fn new() -> Self {
        let (host, storage) = gated();
        let mut bench = Bench::over(host, storage);
        let session = bench.workbench.new_session().unwrap();
        let top = root(&bench.workbench, session);
        let panel = part(&mut bench, session, &top, "Panel");
        let body = node(bench.workbench.send(add_group(session, top, "Body")));
        let angle = param(&mut bench.workbench, session, "Angle");
        let mut rig = Self {
            bench,
            session,
            panel,
            body,
            angle,
        };
        rig.replica_mut().set_viewport(SIZE);
        rig.replica_mut().set_camera(Camera {
            center: [0.0, 0.0],
            height: 600.0,
        });
        rig.frame();
        rig
    }

    const fn wb(&mut self) -> &mut Workbench {
        &mut self.bench.workbench
    }

    fn replica(&self) -> &Replica {
        self.bench.workbench.replica(self.session).unwrap()
    }

    fn replica_mut(&mut self) -> &mut Replica {
        let session = self.session;
        self.wb().replica_mut(session).unwrap()
    }

    fn frame(&self) -> Vec<Primitive> {
        let mut scene = self.replica().scene().lock();
        scene.view_mut().tick(0.0);
        let mut out = Vec::new();
        scene.overlay(&mut out);
        out
    }

    fn gizmo(&self) -> Gizmo {
        self.replica().scene().lock().gizmo().clone()
    }

    fn select(&mut self, node: &NodeId) {
        let session = self.session;
        self.wb().select(session, Some(node.clone())).unwrap();
    }

    fn pose(&mut self, value: f32) {
        let angle = self.angle.clone();
        assert!(self.replica_mut().set_param(&angle, value));
    }

    fn mode(&mut self, mode: Mode) {
        let session = self.session;
        self.wb().set_mode(session, mode).unwrap();
    }

    /// Selects the panel, poses `Angle` at 1 and arms a recording of `tool`.
    fn armed(tool: RecordTool) -> Self {
        let mut rig = Self::new();
        let panel = rig.panel.clone();
        rig.select(&panel);
        rig.pose(1.0);
        rig.mode(Mode::Record);
        let session = rig.session;
        rig.wb().set_record_tool(session, tool).unwrap();
        rig.wb().arm_recording(session).unwrap();
        assert!(rig.replica().recording());
        rig.frame();
        rig
    }

    fn down(&mut self, at: Vec2) {
        let session = self.session;
        self.wb()
            .pointer_down(session, PointerEvent::primary(at))
            .unwrap();
        self.frame();
    }

    fn drag(&mut self, at: Vec2) {
        let session = self.session;
        self.wb()
            .pointer_move(session, PointerEvent::primary(at))
            .unwrap();
        self.frame();
    }

    fn up(&mut self, at: Vec2) {
        let session = self.session;
        self.wb()
            .pointer_up(session, PointerEvent::primary(at))
            .unwrap();
        self.frame();
    }

    fn key(&mut self, key: Key) -> bool {
        let session = self.session;
        let used = self.wb().key_down(session, KeyEvent::plain(key)).unwrap();
        self.frame();
        used
    }

    fn bindings(&self, node: &NodeId) -> Vec<BindingInfo> {
        let session = self.session;
        match self
            .replica()
            .query(&Command::BindingList {
                session,
                node: node.clone(),
            })
            .unwrap()
            .as_ref()
        {
            ResponseBody::Bindings { bindings } => bindings.clone(),
            other => panic!("expected Bindings, got {other:?}"),
        }
    }

    /// The panel's evaluated vertex, in world units.
    fn vertex(&self, index: usize) -> Vec2 {
        let mut scene = self.replica().scene().lock();
        scene.view_mut().tick(0.0);
        scene.view().node_vertices(&self.panel).unwrap()[index]
    }

    fn dock(&self) -> RecordDock {
        self.replica().record_dock().unwrap()
    }

    fn inspector(&self) -> RecordInspector {
        match self.dock().inspector {
            InspectorView::Ready(inspector) => *inspector,
            InspectorView::Empty(empty) => panic!("expected an inspector, got {empty:?}"),
        }
    }

    fn notices(&self) -> Vec<(NoticeLevel, String)> {
        self.bench
            .workbench
            .notices()
            .iter()
            .map(|n| (n.level, n.text.clone()))
            .collect()
    }

    fn last_notice(&self) -> (NoticeLevel, String) {
        self.notices().pop().unwrap()
    }
}

fn node(
    sent: Result<catchlight_editor_workbench::Done, catchlight_editor_workbench::Refusal>,
) -> NodeId {
    match sent.unwrap().body {
        ResponseBody::Node { node, .. } => node,
        other => panic!("expected Node, got {other:?}"),
    }
}

fn param(wb: &mut Workbench, session: SessionId, name: &str) -> ParamId {
    match wb
        .send(Command::ParamAdd {
            session,
            name: name.into(),
            min: -1.0,
            max: 1.0,
            default: 0.0,
            param: None,
        })
        .unwrap()
        .body
    {
        ResponseBody::Param { param } => param,
        other => panic!("expected Param, got {other:?}"),
    }
}

/// A textured 100-unit square part at the origin of `parent`. The texture
/// goes through the host directly: the workbench sends no attachments.
fn part(bench: &mut Bench, session: SessionId, parent: &NodeId, name: &str) -> NodeId {
    let wb = &mut bench.workbench;
    let part = node(wb.send(Command::NodeAdd {
        session,
        parent: parent.clone(),
        kind: NodeKindArg::Part,
        name: Some(name.into()),
        node: None,
    }));
    bench
        .workbench
        .send(Command::MeshSet {
            session,
            if_rev: None,
            edit: MeshSetArgs {
                node: part.clone(),
                verts: vec![[-50.0, -50.0], [50.0, -50.0], [50.0, 50.0], [-50.0, 50.0]],
                uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
                indices: vec![[0, 1, 2], [0, 2, 3]],
                origin: [0.0, 0.0],
                deform_mapping: None,
            },
        })
        .unwrap();
    let mut attachments = Attachments::none();
    attachments.insert("texture", artwork());
    let (reply, _) = bench.host.handle_with(
        Request {
            id: 7000,
            command: Command::TextureAdd {
                session,
                node: part.clone(),
                encoding: TextureEncoding::Tga,
                texture: None,
            },
        },
        attachments,
    );
    body(reply);
    bench.workbench.pump();
    part
}

fn screen(world: Vec2) -> Vec2 {
    Vec2::new(400.0 + world.x, 300.0 - world.y)
}

fn near(a: Vec2, b: Vec2) -> bool {
    a.distance(b) < 1e-3
}

#[test]
fn record_mode_needs_only_a_session_and_arming_needs_a_node_and_a_param() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    wb.set_mode(session, Mode::Record).unwrap();
    let replica = wb.replica(session).unwrap();
    assert_eq!(replica.mode(), Mode::Record);
    let dock = replica.record_dock().unwrap();
    match dock.inspector {
        InspectorView::Empty(empty) => assert_eq!(empty.title, "Choose what to record"),
        InspectorView::Ready(_) => panic!("no node is selected"),
    }
    match dock.keys {
        KeysView::Empty(empty) => assert_eq!(empty.text, NO_PARAM),
        KeysView::Shelf(_) => panic!("the model has no param"),
    }
    assert_eq!(dock.bar.node, "Choose a node");
    assert_eq!(
        dock.bar.detail,
        "Choose a param to define the recording destination"
    );
    assert!(!dock.bar.button.enabled);
    assert_eq!(wb.arm_recording(session).unwrap_err().message, NO_NODE);

    let top = root(wb, session);
    let part = part(&mut bench, session, &top, "Panel");
    let wb = &mut bench.workbench;
    wb.select(session, Some(part)).unwrap();
    assert_eq!(wb.arm_recording(session).unwrap_err().message, NO_PARAM);
    assert!(!wb.replica(session).unwrap().recording());

    param(wb, session, "Angle");
    let dock = wb.replica(session).unwrap().record_dock().unwrap();
    assert!(dock.bar.button.enabled);
    assert_eq!(dock.bar.detail, "Angle 0 · Mesh shape");
    wb.arm_recording(session).unwrap();
    let replica = wb.replica(session).unwrap();
    assert!(replica.recording());
    let dock = replica.record_dock().unwrap();
    assert_eq!(dock.bar.title, "Recording keypoint");
    assert_eq!(dock.bar.button.label, "Stop recording");
    assert!(wb.replica(session).unwrap().mode_buttons()[2].recording);
}

#[test]
fn r_enters_record_mode_then_starts_and_stops_recording() {
    let mut rig = Rig::new();
    let panel = rig.panel.clone();
    rig.select(&panel);
    assert!(rig.key(Key::Char('r')));
    assert_eq!(rig.replica().mode(), Mode::Record);
    assert!(!rig.replica().recording());
    assert_eq!(rig.gizmo().node, None, "no gizmo until recording");

    assert!(rig.key(Key::Char('r')));
    assert!(rig.replica().recording());
    let gizmo = rig.gizmo();
    assert_eq!(gizmo.node.as_ref(), Some(&panel));
    assert!(gizmo.recording);
    assert!(gizmo.vertices.is_some(), "the mesh shape's handles");

    assert!(rig.key(Key::Char('r')));
    assert!(!rig.replica().recording());
    assert_eq!(rig.replica().mode(), Mode::Record);
}

#[test]
fn a_shape_drag_records_one_keypoint_that_undo_reverts() {
    let mut rig = Rig::armed(RecordTool::Shape);
    let (rev, steps) = (rig.replica().rev(), rig.replica().undo_steps());
    let corner = screen(Vec2::new(50.0, 50.0));
    rig.down(corner);
    rig.drag(corner + Vec2::new(20.0, 0.0));
    assert_eq!(rig.replica().rev(), rev, "a drag edits nothing yet");
    assert!(near(rig.vertex(2), Vec2::new(70.0, 50.0)), "scratch");
    assert_eq!(rig.gizmo().vertices.unwrap().active, Some(2));

    rig.up(corner + Vec2::new(20.0, 0.0));
    assert_eq!(rig.replica().rev(), rev + 1);
    assert_eq!(rig.replica().undo_steps(), steps + 1, "one history step");
    let panel = rig.panel.clone();
    let bindings = rig.bindings(&panel);
    assert_eq!(bindings.len(), 1);
    let deform = &bindings[0];
    assert_eq!(deform.target, BindingTarget::Deform);
    assert_eq!(deform.param, rig.angle);
    assert_eq!(deform.key_positions, vec![vec![0.0, 0.5, 1.0]]);
    assert_eq!(
        deform.authored,
        vec![vec![false, true, true]],
        "rest and keypoint"
    );
    assert!(near(rig.vertex(2), Vec2::new(70.0, 50.0)), "the keypoint");
    assert!(rig.replica().recording(), "recording carries on");
    rig.pose(0.0);
    assert!(near(rig.vertex(2), Vec2::new(50.0, 50.0)), "the rest");
    rig.pose(1.0);

    let session = rig.session;
    rig.wb().arm_recording(session).unwrap();
    rig.wb().undo(session).unwrap();
    assert!(rig.bindings(&panel).is_empty());
    assert_eq!(rig.replica().undo_steps(), steps);
    assert!(near(rig.vertex(2), Vec2::new(50.0, 50.0)));
    assert!(!rig.replica().recording(), "an undo stops recording");
}

#[test]
fn undo_and_redo_called_directly_during_a_record_drag_only_cancel_it() {
    let mut rig = Rig::armed(RecordTool::Shape);
    let session = rig.session;
    let (rev, steps) = (rig.replica().rev(), rig.replica().undo_steps());
    assert!(steps > 0, "there is something to undo");
    let corner = screen(Vec2::new(50.0, 50.0));
    for redo in [false, true] {
        rig.down(corner);
        rig.drag(corner + Vec2::new(20.0, 0.0));
        assert!(near(rig.vertex(2), Vec2::new(70.0, 50.0)), "scratch");
        if redo {
            rig.wb().redo(session).unwrap();
        } else {
            rig.wb().undo(session).unwrap();
        }
        assert_eq!(
            rig.replica().gesture(),
            catchlight_editor_workbench::GestureKind::Idle
        );
        assert!(near(rig.vertex(2), Vec2::new(50.0, 50.0)), "scratch gone");
        assert!(rig.replica().recording(), "only the drag ended");
        rig.up(corner + Vec2::new(20.0, 0.0));
        assert_eq!(
            (rig.replica().rev(), rig.replica().undo_steps()),
            (rev, steps)
        );
    }

    rig.wb().undo(session).unwrap();
    assert_eq!(rig.replica().undo_steps(), steps - 1, "then it undoes");
    assert!(!rig.replica().recording(), "and stops recording");
}

#[test]
fn a_transform_drag_records_the_pose_and_leaves_the_base_value() {
    let mut rig = Rig::armed(RecordTool::Transform);
    let steps = rig.replica().undo_steps();
    let center = screen(Vec2::ZERO);
    rig.down(center);
    rig.drag(center + Vec2::new(30.0, 0.0));
    rig.up(center + Vec2::new(30.0, 0.0));
    assert_eq!(rig.replica().undo_steps(), steps + 1);
    let panel = rig.panel.clone();
    let base = rig
        .replica()
        .model()
        .node(&panel)
        .unwrap()
        .properties
        .transform;
    assert_eq!(base.translation, [0.0, 0.0, 0.0], "the base value stays");
    let targets: Vec<BindingTarget> = rig.bindings(&panel).iter().map(|b| b.target).collect();
    assert_eq!(targets, vec![BindingTarget::Tx]);
    assert!(near(rig.vertex(0), Vec2::new(-20.0, -50.0)));
    rig.pose(-1.0);
    assert!(
        near(rig.vertex(0), Vec2::new(-50.0, -50.0)),
        "derived back to rest"
    );
}

#[test]
fn the_rotation_handle_records_a_turn() {
    let mut rig = Rig::armed(RecordTool::Transform);
    // The box is (350, 250)..(450, 350); the handle sits 24 px over its top.
    let handle = Vec2::new(400.0, 226.0);
    rig.down(handle);
    rig.drag(Vec2::new(474.0, 300.0));
    rig.up(Vec2::new(474.0, 300.0));
    let panel = rig.panel.clone();
    let targets: Vec<BindingTarget> = rig.bindings(&panel).iter().map(|b| b.target).collect();
    assert_eq!(targets, vec![BindingTarget::Rz]);
    let base = rig
        .replica()
        .model()
        .node(&panel)
        .unwrap()
        .properties
        .transform;
    assert_eq!(base.rotation, [0.0, 0.0, 0.0]);
}

#[test]
fn an_agent_edit_mid_gesture_refuses_the_commit_and_drops_the_scratch() {
    let mut rig = Rig::armed(RecordTool::Shape);
    let corner = screen(Vec2::new(50.0, 50.0));
    rig.down(corner);
    rig.drag(corner + Vec2::new(20.0, 0.0));
    let session = rig.session;
    let body = rig.body.clone();
    body_of(rig.bench.agent(Command::NodeSet {
        session,
        node: body,
        patch: NodePatch {
            translate: Some([5.0, 0.0, 0.0]),
            ..NodePatch::default()
        },
    }));
    let steps = rig
        .bench
        .host
        .with_model_status(session, |_, s| s.undo_steps)
        .unwrap();
    rig.up(corner + Vec2::new(20.0, 0.0));
    let panel = rig.panel.clone();
    assert!(rig.bindings(&panel).is_empty(), "nothing recorded");
    assert_eq!(rig.replica().undo_steps(), steps);
    assert!(
        near(rig.vertex(2), Vec2::new(50.0, 50.0)),
        "scratch dropped"
    );
    assert_eq!(rig.last_notice(), (NoticeLevel::Error, MOVED.into()));
    assert!(!rig.replica().recording());
}

#[test]
fn a_record_at_a_stale_revision_is_refused_by_the_host() {
    let mut rig = Rig::armed(RecordTool::Transform);
    let session = rig.session;
    let body = rig.body.clone();
    // Not yet pumped: the replica still holds the older revision.
    body_of(rig.bench.agent(Command::NodeSet {
        session,
        node: body,
        patch: NodePatch {
            translate: Some([5.0, 0.0, 0.0]),
            ..NodePatch::default()
        },
    }));
    assert!(rig.key(Key::Right));
    let panel = rig.panel.clone();
    assert!(rig.bindings(&panel).is_empty());
    assert_eq!(rig.last_notice().0, NoticeLevel::Error);
    assert!(!rig.replica().recording());
}

fn body_of(reply: catchlight_editor_protocol::Reply) {
    body(reply);
}

#[test]
fn keys_record_the_focused_vertex_and_nudge_the_transform() {
    let mut rig = Rig::armed(RecordTool::Shape);
    assert!(!rig.key(Key::Right), "no vertex has focus");
    assert!(rig.key(Key::Tab));
    assert_eq!(rig.gizmo().vertices.unwrap().focused, Some(0));
    let steps = rig.replica().undo_steps();
    let session = rig.session;
    rig.wb()
        .key_down(session, KeyEvent::new(Key::Left, Modifiers::SHIFT))
        .unwrap();
    assert_eq!(rig.replica().undo_steps(), steps + 1);
    assert!(near(rig.vertex(0), Vec2::new(-60.0, -50.0)));

    let session = rig.session;
    rig.wb()
        .set_record_tool(session, RecordTool::Transform)
        .unwrap();
    rig.wb().arm_recording(session).unwrap();
    assert!(rig.key(Key::Up));
    let panel = rig.panel.clone();
    assert!(
        rig.bindings(&panel)
            .iter()
            .any(|b| b.target == BindingTarget::Ty)
    );
    assert_eq!(rig.replica().undo_steps(), steps + 2);
}

#[test]
fn a_pose_or_selection_change_stops_recording_with_a_notice() {
    let mut rig = Rig::armed(RecordTool::Shape);
    let before = rig.notices().len();
    rig.pose(0.5);
    assert!(!rig.replica().recording());
    assert_eq!(rig.gizmo().node, None);
    rig.wb().pump();
    assert_eq!(rig.notices().len(), before + 1);
    assert_eq!(rig.last_notice(), (NoticeLevel::Info, STOPPED.into()));

    let session = rig.session;
    rig.wb().arm_recording(session).unwrap();
    let body = rig.body.clone();
    rig.select(&body);
    assert!(!rig.replica().recording());
    rig.wb().pump();
    assert_eq!(rig.notices().len(), before + 2);

    let panel = rig.panel.clone();
    rig.select(&panel);
    rig.wb()
        .set_record_tool(session, RecordTool::Shape)
        .unwrap();
    rig.wb().arm_recording(session).unwrap();
    let angle = rig.angle.clone();
    rig.wb().choose_record_param(session, angle).unwrap();
    assert!(!rig.replica().recording());
    rig.wb().pump();
    assert_eq!(rig.notices().len(), before + 2, "the person's own choice");
}

#[test]
fn an_agent_edit_elsewhere_keeps_the_recording() {
    let mut rig = Rig::armed(RecordTool::Shape);
    let session = rig.session;
    let body = rig.body.clone();
    body_of(rig.bench.agent(Command::NodeSet {
        session,
        node: body,
        patch: NodePatch {
            translate: Some([5.0, 0.0, 0.0]),
            ..NodePatch::default()
        },
    }));
    rig.wb().pump();
    assert!(rig.replica().recording());
    body_of(rig.bench.agent(Command::NodeDelete {
        session,
        node: rig.panel.clone(),
    }));
    rig.wb().pump();
    assert!(!rig.replica().recording(), "its node is gone");
    assert_eq!(rig.last_notice(), (NoticeLevel::Info, STOPPED.into()));
}

#[test]
fn leaving_record_mode_by_each_route() {
    let mut rig = Rig::armed(RecordTool::Shape);
    assert!(rig.key(Key::Escape), "Escape stops the recording");
    assert!(!rig.replica().recording());
    assert_eq!(rig.replica().mode(), Mode::Record, "and stays in the mode");
    assert!(rig.key(Key::Escape), "then clears the selection");
    assert_eq!(rig.replica().selection(), None);

    let panel = rig.panel.clone();
    rig.select(&panel);
    let session = rig.session;
    rig.wb().arm_recording(session).unwrap();
    let corner = screen(Vec2::new(50.0, 50.0));
    rig.down(corner);
    rig.drag(corner + Vec2::new(20.0, 0.0));
    let rev = rig.replica().rev();
    rig.mode(Mode::Arrange);
    assert_eq!(rig.replica().mode(), Mode::Arrange);
    assert!(!rig.replica().recording());
    assert_eq!(rig.replica().rev(), rev, "the drag edits nothing");
    assert!(
        near(rig.vertex(2), Vec2::new(50.0, 50.0)),
        "scratch dropped"
    );
    assert!(!rig.gizmo().recording);
    assert!(rig.replica().record_dock().is_none());

    rig.mode(Mode::Record);
    rig.wb().arm_recording(session).unwrap();
    rig.mode(Mode::Mesh);
    assert_eq!(rig.replica().mode(), Mode::Mesh);

    rig.mode(Mode::Record);
    rig.wb().arm_recording(session).unwrap();
    rig.wb().new_tab().unwrap();
    rig.wb().switch_to(session).unwrap();
    assert_eq!(rig.replica().mode(), Mode::Record, "the tab keeps its mode");
    assert!(rig.replica().recording(), "and its recording");
}

#[test]
fn the_dock_shows_the_key_strip_and_its_keypoints() {
    let mut rig = Rig::new();
    let panel = rig.panel.clone();
    rig.select(&panel);
    rig.mode(Mode::Record);
    let dock = rig.dock();
    let KeysView::Shelf(shelf) = &dock.keys else {
        panic!("a param exists");
    };
    assert_eq!(shelf.node, "Panel");
    assert_eq!(shelf.what, "Mesh shape");
    assert_eq!(shelf.sliders.len(), 1);
    let KeyLayout::Strip(keys) = &shelf.keys else {
        panic!("one param shows a strip");
    };
    let values: Vec<&str> = keys.iter().map(|k| k.value.as_str()).collect();
    assert_eq!(values, ["-1", "0", "+1"]);
    assert!(keys[1].selected);
    assert!(keys.iter().all(|k| !k.authored));
    let inspector = rig.inspector();
    assert_eq!(
        inspector.target.state,
        "Derived · no keypoint authored here"
    );
    assert!(inspector.tools[0].enabled && inspector.tools[0].pressed);

    let session = rig.session;
    rig.wb().choose_key(session, 2, 0).unwrap();
    assert_eq!(rig.replica().param_value(&rig.angle), Some(1.0));
    rig.wb().arm_recording(session).unwrap();
    let corner = screen(Vec2::new(50.0, 50.0));
    rig.down(corner);
    rig.drag(corner + Vec2::new(0.0, -10.0));
    rig.up(corner + Vec2::new(0.0, -10.0));

    let KeysView::Shelf(shelf) = rig.dock().keys else {
        panic!("a param exists");
    };
    let KeyLayout::Strip(keys) = shelf.keys else {
        panic!("one param shows a strip");
    };
    let states: Vec<&str> = keys.iter().map(|k| k.state).collect();
    assert_eq!(states, ["Derived", "Authored", "Authored"]);
    assert!(keys[2].selected && keys[2].recording);
    let inspector = rig.inspector();
    assert_eq!(inspector.target.heading, "Recording here");
    assert_eq!(inspector.target.state, "Authored keypoint");
    let InspectorBody::Shape(actions) = &inspector.body else {
        panic!("the mesh shape's actions");
    };
    assert!(actions.neutral_enabled && actions.clear_enabled);

    rig.wb().set_neutral_key(session).unwrap();
    assert!(!rig.replica().recording(), "a key action stops recording");
    assert!(near(rig.vertex(2), Vec2::new(50.0, 50.0)), "zero offsets");
    assert!(rig.inspector().target.authored);
    rig.wb().clear_key(session).unwrap();
    assert!(!rig.inspector().target.authored, "back to interpolation");
    assert_eq!(
        rig.bindings(&panel)[0].authored,
        vec![vec![false, true, false]]
    );
    assert!(
        rig.wb().clear_key(session).is_err(),
        "nothing left to clear"
    );
}

#[test]
fn recorded_fields_show_the_pose_and_record_an_edit() {
    let mut rig = Rig::armed(RecordTool::Transform);
    let InspectorBody::Fields(fields) = rig.inspector().body else {
        panic!("the transform's fields");
    };
    assert!(fields.enabled);
    assert_eq!(fields.position, [0.0, 0.0]);
    assert_eq!(fields.scale, [1.0, 1.0]);
    let labels = |groups: Vec<catchlight_editor_workbench::record::FieldGroup>| {
        groups
            .into_iter()
            .flat_map(|g| {
                g.inputs
                    .into_iter()
                    .map(move |i| (g.label, i.label, i.prefix, i.unit, i.value))
            })
            .collect::<Vec<_>>()
    };
    let transform = labels(fields.transform());
    assert_eq!(
        transform[0],
        ("Position", "Recorded position X", Some("X"), None, 0.0)
    );
    assert_eq!(
        transform[2],
        ("Rotation", "Recorded rotation", None, Some("°"), 0.0)
    );
    assert_eq!(
        transform[5],
        ("Draw order", "Recorded draw order", None, None, 0.0)
    );
    let look = labels(fields.appearance_groups().unwrap());
    assert_eq!(
        look[0],
        ("Opacity", "Recorded opacity", None, Some("%"), 100.0)
    );
    assert_eq!(look[2].1, "Recorded Tint green");
    assert_eq!((look[6].0, look[6].2), ("Screen", Some("B")));
    let appearance = fields.appearance.unwrap();
    assert_eq!(appearance.opacity, 100.0);

    let session = rig.session;
    rig.wb()
        .set_recorded_field(session, RecordedField::PositionX, 12.0)
        .unwrap();
    rig.wb()
        .set_recorded_field(session, RecordedField::Opacity, 40.0)
        .unwrap();
    rig.wb()
        .set_recorded_field(session, RecordedField::Tint(Channel::Green), 0.5)
        .unwrap();
    let InspectorBody::Fields(fields) = rig.inspector().body else {
        panic!("the transform's fields");
    };
    assert!((fields.position[0] - 12.0).abs() < 1e-4);
    let appearance = fields.appearance.unwrap();
    assert!((appearance.opacity - 40.0).abs() < 1e-3);
    assert!((appearance.tint[1] - 0.5).abs() < 1e-4);
    let panel = rig.panel.clone();
    let base = rig
        .replica()
        .model()
        .node(&panel)
        .unwrap()
        .properties
        .transform;
    assert_eq!(base.translation, [0.0, 0.0, 0.0]);
    assert_eq!(rig.inspector().target.state, "3 properties keyed");

    rig.wb().stop_recording(session).unwrap();
    let InspectorBody::Fields(fields) = rig.inspector().body else {
        panic!("the transform's fields");
    };
    assert!(!fields.enabled);
    assert!(
        rig.wb()
            .set_recorded_field(session, RecordedField::PositionY, 1.0)
            .is_err()
    );
}

#[test]
fn a_node_with_no_mesh_records_its_transform() {
    let mut rig = Rig::new();
    let body = rig.body.clone();
    rig.select(&body);
    rig.mode(Mode::Record);
    assert_eq!(rig.replica().record_tool(), RecordTool::Transform);
    let inspector = rig.inspector();
    assert!(!inspector.tools[0].enabled);
    assert!(!inspector.edit_mesh_enabled);
    let session = rig.session;
    assert_eq!(
        rig.wb()
            .set_record_tool(session, RecordTool::Shape)
            .unwrap_err()
            .message,
        NO_VERTICES
    );
    let panel = rig.panel.clone();
    rig.select(&panel);
    assert!(rig.inspector().edit_mesh_enabled);
    assert!(
        rig.bench
            .workbench
            .replica(rig.session)
            .unwrap()
            .mode_buttons()[1]
            .enabled
    );
}

#[test]
fn a_pair_shows_a_matrix_and_records_on_both_params() {
    let mut rig = Rig::new();
    let session = rig.session;
    let tilt = param(rig.wb(), session, "Tilt");
    let panel = rig.panel.clone();
    let angle = rig.angle.clone();
    let add = rig.replica().batch(vec![EditOp::BindingAdd {
        params: BindingParams::two(angle.clone(), tilt.clone()),
        edit: BindingAddArgs {
            node: panel.clone(),
            target: BindingTarget::Deform,
            key_positions: None,
        },
    }]);
    rig.wb().send(add).unwrap();
    rig.select(&panel);
    rig.mode(Mode::Record);
    let inspector = rig.inspector();
    let note = inspector.paired_with.unwrap();
    assert_eq!((note.lead, note.name.as_str()), ("Paired with", "Tilt"));
    assert_eq!(
        (inspector.param_label, inspector.pair_label),
        ("Driven by", "Param pair")
    );
    assert_eq!(inspector.edit_mesh, "Edit base mesh…");
    assert!(inspector.pairs.is_empty(), "one pair is not a choice");
    let KeysView::Shelf(shelf) = rig.dock().keys else {
        panic!("params exist");
    };
    assert_eq!(shelf.sliders.len(), 2);
    assert_eq!(shelf.sliders[1].value_label, "Tilt recording value");
    let KeyLayout::Matrix(matrix) = shelf.keys else {
        panic!("a pair shows a matrix");
    };
    assert_eq!(matrix.x_label, "Angle →");
    assert_eq!(matrix.y_label, "Tilt ↑");
    assert_eq!(matrix.rows.first().unwrap().label, "+1", "the top row");
    assert_eq!(rig.dock().bar.detail, "Angle 0 × Tilt 0 · Mesh shape");

    rig.wb().choose_key(session, 2, 2).unwrap();
    rig.wb().arm_recording(session).unwrap();
    let corner = screen(Vec2::new(50.0, 50.0));
    rig.down(corner);
    rig.drag(corner + Vec2::new(10.0, 0.0));
    rig.up(corner + Vec2::new(10.0, 0.0));
    let binding = rig
        .bindings(&panel)
        .into_iter()
        .find(|b| b.target == BindingTarget::Deform)
        .unwrap();
    assert_eq!(binding.param_y.as_ref(), Some(&tilt));
    assert!(binding.authored.last().unwrap().last().copied().unwrap());
    assert!(rig.wb().choose_record_pair(session, tilt, angle).is_err());
}

#[test]
fn many_key_positions_show_steppers() {
    let mut rig = Rig::new();
    let panel = rig.panel.clone();
    let angle = rig.angle.clone();
    let positions: Vec<f32> = (0..300).map(|i| i as f32 / 299.0).collect();
    let add = rig.replica().batch(vec![EditOp::BindingAdd {
        params: BindingParams::one(angle.clone()),
        edit: BindingAddArgs {
            node: panel.clone(),
            target: BindingTarget::Deform,
            key_positions: Some(vec![positions]),
        },
    }]);
    rig.wb().send(add).unwrap();
    rig.select(&panel);
    rig.mode(Mode::Record);
    let KeysView::Shelf(shelf) = rig.dock().keys else {
        panic!("a param exists");
    };
    let KeyLayout::Steppers { steppers, .. } = shelf.keys else {
        panic!("too many to show together");
    };
    assert_eq!(steppers.len(), 1);
    assert_eq!(steppers[0].label, "Angle · 301 positions");
    assert!(steppers[0].previous && steppers[0].next);
    assert_eq!(
        (steppers[0].previous_label, steppers[0].next_label),
        ("Previous", "Next")
    );
    let session = rig.session;
    rig.wb().step_key(session, Axis::X, Step::Next).unwrap();
    let value = rig.replica().param_value(&angle).unwrap();
    assert!(
        (value - (-1.0 + 2.0 * 150.0 / 299.0)).abs() < 1e-5,
        "{value}"
    );
    assert!(rig.wb().step_key(session, Axis::Y, Step::Next).is_err());
}

/// A theme's record colour, unlike the default.
const RECORD: Color = Color::hex(0x00ff00);

fn themed(rig: &mut Rig) {
    rig.replica_mut().with_scene(|scene| {
        scene.set_style(OverlayStyle {
            record: RECORD,
            ..OverlayStyle::default()
        });
    });
}

#[test]
fn the_overlay_draws_a_recording_in_the_styles_record_colour() {
    let mut rig = Rig::armed(RecordTool::Shape);
    themed(&mut rig);
    let out = rig.frame();
    let dots = out
        .iter()
        .filter(|p| matches!(p, Primitive::Circle { fill: Some(c), .. } if *c == VERTEX_DOT_FILL))
        .count();
    assert_eq!(dots, 4);
    let lines = out
        .iter()
        .filter(|p| matches!(p, Primitive::Line { color, .. } if color.g == RECORD.g && color.r == RECORD.r))
        .count();
    assert_eq!(lines, 5, "each edge of two triangles once");
    assert!(out.iter().any(|p| matches!(
        p,
        Primitive::Rect { stroke: Some(Stroke { color, .. }), .. } if *color == RECORD
    )));
    let layout = VertexLayout::of(&rig.replica().scene().lock()).unwrap();
    assert_eq!(
        layout.hit(screen(Vec2::new(50.0, 50.0)) + Vec2::new(8.0, 0.0)),
        Some(2)
    );
    assert_eq!(layout.hit(screen(Vec2::ZERO)), None);

    let mut rig = rig;
    rig.drag(screen(Vec2::new(-50.0, 50.0)));
    assert!(rig.frame().iter().any(
        |p| matches!(p, Primitive::Circle { fill: Some(c), .. } if *c == VERTEX_DOT_LIT_FILL)
    ));

    let mut rig = Rig::armed(RecordTool::Transform);
    themed(&mut rig);
    let out = rig.frame();
    let red = out
        .iter()
        .filter(|p| {
            matches!(
                p,
                Primitive::Rect { stroke: Some(Stroke { color, .. }), .. } if *color == RECORD
            )
        })
        .count();
    assert_eq!(red, 5, "the box and its four corners");
}

#[test]
fn numbers_print_as_the_web_prints_them() {
    assert_eq!(display(0.0), "0");
    assert_eq!(display(-0.0), "0");
    assert_eq!(display(0.5), "+0.5");
    assert_eq!(display(-1.0), "-1");
    assert_eq!(display(1234.5), "+1,234.5");
    assert_eq!(display(0.123_456_7), "+0.12346");
    assert_eq!(display(0.000_001), "0");
}

#[test]
fn recording_on_lan_writes_one_keypoint() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lan.clm");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan.clm"),
        &file,
    )
    .unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.open_file(&file).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let session = wb.active().unwrap();
    let replica = wb.replica(session).unwrap();
    let model = replica.model();
    let part = model
        .node_ids()
        .find(|id| {
            replica
                .query(&Command::NodeInfo {
                    session,
                    node: (*id).clone(),
                })
                .ok()
                .is_some_and(|body| match body.as_ref() {
                    ResponseBody::NodeInfo { node } => {
                        node.kind == NodeKind::Part && node.vertex_count.unwrap_or(0) > 2
                    }
                    _ => false,
                })
        })
        .unwrap()
        .clone();
    let param = match replica
        .query(&Command::ParamList { session })
        .unwrap()
        .as_ref()
    {
        ResponseBody::Params { params } => params
            .iter()
            .find(|p| p.driven_by.is_none() && p.max > p.min)
            .unwrap()
            .id
            .clone(),
        other => panic!("expected Params, got {other:?}"),
    };
    let max = model.param(&param).unwrap().max;
    let before = bindings_on(replica, session, &part, &param);

    let replica = wb.replica_mut(session).unwrap();
    replica.set_viewport(SIZE);
    replica.fit_view();
    replica.set_param(&param, max);
    wb.select(session, Some(part.clone())).unwrap();
    wb.set_mode(session, Mode::Record).unwrap();
    wb.choose_record_param(session, param.clone()).unwrap();
    wb.arm_recording(session).unwrap();
    let steps = wb.replica(session).unwrap().undo_steps();
    let at = {
        let mut scene = wb.replica(session).unwrap().scene().lock();
        scene.view_mut().tick(0.0);
        VertexLayout::of(&scene).unwrap().points[0]
    };
    wb.pointer_down(session, PointerEvent::primary(at)).unwrap();
    let to = at + Vec2::new(15.0, 0.0);
    wb.pointer_move(session, PointerEvent::primary(to)).unwrap();
    wb.pointer_up(session, PointerEvent::primary(to)).unwrap();

    let replica = wb.replica(session).unwrap();
    assert_eq!(replica.undo_steps(), steps + 1);
    let after = bindings_on(replica, session, &part, &param);
    let deform = after
        .iter()
        .find(|b| b.target == BindingTarget::Deform && b.param_y.is_none())
        .unwrap();
    let last = deform.key_positions[0].len() - 1;
    assert_eq!(deform.key_positions[0][last], 1.0);
    assert!(deform.authored[0][last], "a keypoint at the param's max");
    wb.undo(session).unwrap();
    assert_eq!(
        bindings_on(wb.replica(session).unwrap(), session, &part, &param),
        before
    );
}

fn bindings_on(
    replica: &Replica,
    session: SessionId,
    node: &NodeId,
    param: &ParamId,
) -> Vec<BindingInfo> {
    match replica
        .query(&Command::BindingList {
            session,
            node: node.clone(),
        })
        .unwrap()
        .as_ref()
    {
        ResponseBody::Bindings { bindings } => bindings
            .iter()
            .filter(|b| &b.param == param)
            .cloned()
            .collect(),
        other => panic!("expected Bindings, got {other:?}"),
    }
}
