//! The viewport's tools driven by synthetic events against a real host: the
//! camera, picking, moving, the gizmo, and every way a gesture ends.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

mod common;

use std::f32::consts::FRAC_PI_2;

use catchlight_core::{Vec2, Vec3};
use catchlight_editor_protocol::{
    BindingAddArgs, BindingCellValue, BindingCellWrite, BindingCellsSetArgs, BindingParams,
    BindingTarget, Camera, Command, MeshSetArgs, NodeId, NodeKindArg, NodePatch, ParamId, Request,
    ResponseBody, SessionId, TextureEncoding,
};
use catchlight_editor_server::Attachments;
use catchlight_editor_workbench::camera::{self, FIT_PADDING};
use catchlight_editor_workbench::{
    Background, Button, Corner, Cursor, GestureKind, GizmoLayout, Handle, Key, KeyEvent, Modifiers,
    PointerEvent, Primitive, Replica, Tool, WheelEvent, WheelUnit, Workbench,
};

use common::{Bench, add_group, add_param, body, gated, root};

const PIXEL_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xff, 0xff, 0x3f,
    0x00, 0x05, 0xfe, 0x02, 0xfe, 0xdc, 0xcc, 0x59, 0xe7, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];

/// 800 by 600 logical pixels, at one world unit per pixel once [`Rig::pin`]
/// sets the camera: world `(x, y)` is at screen `(400 + x, 300 - y)`.
const SIZE: [u32; 2] = [800, 600];

/// - `Body`, a group at (100, 50), turned a quarter counter-clockwise and
///   scaled twice, holding `Arm`, a 20-unit square part at (10, 0) in
///   Body's frame: in the world, a 40-unit square centred at (100, 70).
/// - `Back` and then `Front`, 100-unit squares at (-200, 0); `Front` is
///   drawn over `Back`.
struct Rig {
    bench: Bench,
    session: SessionId,
    body: NodeId,
    arm: NodeId,
    back: NodeId,
    front: NodeId,
}

impl Rig {
    fn new() -> Self {
        let (host, storage) = gated();
        let mut bench = Bench::over(host, storage);
        let session = bench.workbench.new_session().unwrap();
        let top = root(&bench.workbench, session);
        let body = node(
            bench
                .workbench
                .send(add_group(session, top.clone(), "Body")),
        );
        set(
            &mut bench.workbench,
            session,
            &body,
            NodePatch {
                translate: Some([100.0, 50.0, 0.0]),
                rotate: Some([0.0, 0.0, FRAC_PI_2]),
                scale: Some([2.0, 2.0]),
                ..NodePatch::default()
            },
        );
        let arm = part(&mut bench, session, &body, "Arm", 10.0, [10.0, 0.0]);
        let back = part(&mut bench, session, &top, "Back", 50.0, [-200.0, 0.0]);
        let front = part(&mut bench, session, &top, "Front", 50.0, [-200.0, 0.0]);
        let mut rig = Self {
            bench,
            session,
            body,
            arm,
            back,
            front,
        };
        rig.replica_mut().set_viewport(SIZE);
        rig.pin();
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

    /// One world unit per pixel, centred on the origin.
    fn pin(&mut self) {
        self.replica_mut().set_camera(Camera {
            center: [0.0, 0.0],
            height: 600.0,
        });
        self.frame();
    }

    /// Stands in for the render thread: advance the puppet, then lay out the
    /// overlay under the same lock.
    fn frame(&self) -> Vec<Primitive> {
        let mut scene = self.replica().scene().lock();
        scene.view_mut().tick(0.0);
        let mut out = Vec::new();
        scene.overlay(&mut out);
        out
    }

    fn layout(&self) -> Option<GizmoLayout> {
        self.frame();
        GizmoLayout::of(&self.replica().scene().lock())
    }

    fn down(&mut self, at: Vec2) {
        self.press(PointerEvent::primary(at));
    }

    fn press(&mut self, event: PointerEvent) {
        let session = self.session;
        self.wb().pointer_down(session, event).unwrap();
        self.frame();
    }

    fn drag(&mut self, at: Vec2) {
        self.drag_with(at, Modifiers::NONE);
    }

    fn drag_with(&mut self, at: Vec2, modifiers: Modifiers) {
        let session = self.session;
        let event = PointerEvent::primary(at).with_modifiers(modifiers);
        self.wb().pointer_move(session, event).unwrap();
        self.frame();
    }

    fn up(&mut self, at: Vec2) {
        let session = self.session;
        self.wb()
            .pointer_up(session, PointerEvent::primary(at))
            .unwrap();
        self.frame();
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) -> bool {
        let session = self.session;
        let used = self
            .wb()
            .key_down(session, KeyEvent::new(key, modifiers))
            .unwrap();
        self.frame();
        used
    }

    fn select(&mut self, node: &NodeId) {
        let session = self.session;
        self.wb().select(session, Some(node.clone())).unwrap();
        self.frame();
    }

    fn translation(&self, node: &NodeId) -> Vec3 {
        let t = self
            .replica()
            .model()
            .node(node)
            .unwrap()
            .properties
            .transform;
        Vec3::from_array(t.translation)
    }

    fn authored_rotation(&self, node: &NodeId) -> f32 {
        let t = self
            .replica()
            .model()
            .node(node)
            .unwrap()
            .properties
            .transform;
        t.rotation[2]
    }

    fn authored_scale(&self, node: &NodeId) -> Vec2 {
        let t = self
            .replica()
            .model()
            .node(node)
            .unwrap()
            .properties
            .transform;
        Vec2::from_array(t.scale)
    }

    fn scratch_translation(&self, node: &NodeId) -> Option<Vec3> {
        self.scratch(node).and_then(|s| s.translation)
    }

    fn scratch(&self, node: &NodeId) -> Option<catchlight_core::ScratchTransform> {
        let scene = self.replica().scene().lock();
        let puppet = scene.view().puppet();
        puppet
            .scratch_transform(puppet.node_idx(node).unwrap())
            .copied()
    }

    /// Where a world point is on screen.
    fn screen(&self, world: Vec2) -> Vec2 {
        let scene = self.replica().scene().lock();
        camera::screen_at(scene.camera(), scene.logical_size(), world)
    }

    /// The model, revision and history, which a cancelled gesture leaves.
    fn history(&self) -> (u64, usize, Vec3) {
        let replica = self.replica();
        (
            replica.rev(),
            replica.undo_steps(),
            self.translation(&self.arm),
        )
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

fn set(wb: &mut Workbench, session: SessionId, node: &NodeId, patch: NodePatch) {
    wb.send(Command::NodeSet {
        session,
        node: node.clone(),
        patch,
    })
    .unwrap();
}

/// A textured square part of half-side `half` at `at` in its parent's frame.
/// The texture goes through the host directly: the workbench sends no
/// attachments.
fn part(
    bench: &mut Bench,
    session: SessionId,
    parent: &NodeId,
    name: &str,
    half: f32,
    at: [f32; 2],
) -> NodeId {
    let wb = &mut bench.workbench;
    let part = node(wb.send(Command::NodeAdd {
        session,
        parent: parent.clone(),
        kind: NodeKindArg::Part,
        name: Some(name.into()),
        node: None,
    }));
    let wb = &mut bench.workbench;
    wb.send(Command::MeshSet {
        session,
        if_rev: None,
        edit: MeshSetArgs {
            node: part.clone(),
            verts: vec![[-half, -half], [half, -half], [half, half], [-half, half]],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            indices: vec![[0, 1, 2], [0, 2, 3]],
            origin: [0.0, 0.0],
            deform_mapping: None,
        },
    })
    .unwrap();
    set(
        wb,
        session,
        &part,
        NodePatch {
            translate: Some([at[0], at[1], 0.0]),
            ..NodePatch::default()
        },
    );
    // Last, so the part is first drawn where it ends up.
    let mut attachments = Attachments::none();
    attachments.insert("texture", PIXEL_PNG.to_vec());
    let (reply, _) = bench.host.handle_with(
        Request {
            id: 7000,
            command: Command::TextureAdd {
                session,
                node: part.clone(),
                encoding: TextureEncoding::default(),
                texture: None,
            },
        },
        attachments,
    );
    body(reply);
    bench.workbench.pump();
    part
}

/// Poses `node` through `param` at 1: turned to 0.5 rad and scaled to 1.5,
/// away from its authored transform.
fn pose(rig: &mut Rig, node: &NodeId) -> ParamId {
    let session = rig.session;
    let param = add_param(rig.wb(), session);
    for (target, value) in [
        (BindingTarget::Rz, 0.5),
        (BindingTarget::Sx, 1.5),
        (BindingTarget::Sy, 1.5),
    ] {
        rig.wb()
            .send(Command::BindingAdd {
                session,
                params: BindingParams::one(param.clone()),
                edit: BindingAddArgs {
                    node: node.clone(),
                    target,
                    key_positions: Some(vec![vec![0.0, 1.0]]),
                },
            })
            .unwrap();
        let if_rev = rig.replica().rev();
        rig.wb()
            .send(Command::BindingCellsSet {
                session,
                if_rev,
                params: BindingParams::one(param.clone()),
                edit: BindingCellsSetArgs {
                    node: node.clone(),
                    target,
                    cells: vec![BindingCellWrite {
                        cell: [1, 0],
                        value: BindingCellValue::Scalar(value),
                    }],
                },
            })
            .unwrap();
    }
    rig.replica_mut().set_param(&param, 1.0);
    rig.frame();
    param
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn close2(a: Vec2, b: Vec2) -> bool {
    (a - b).length() < 1e-3
}

fn close3(a: Vec3, b: Vec3) -> bool {
    (a - b).length() < 1e-3
}

const ARM_SCREEN: Vec2 = Vec2::new(500.0, 230.0);
const STACK_SCREEN: Vec2 = Vec2::new(200.0, 300.0);
const EMPTY_SCREEN: Vec2 = Vec2::new(700.0, 550.0);

#[test]
fn the_first_viewport_size_fits_the_model_once_and_a_fitted_view_refits_on_resize() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let session = bench.workbench.new_session().unwrap();
    let top = root(&bench.workbench, session);
    part(&mut bench, session, &top, "Square", 50.0, [0.0, 100.0]);
    let replica = bench.workbench.replica_mut(session).unwrap();
    assert_eq!(replica.zoom_percent(), 100, "before any fit");

    replica.set_viewport([800, 600]);
    let bounds = replica.scene().lock().view().bounds().unwrap();
    let fitted = replica.camera();
    assert_eq!(fitted.center, [0.0, 100.0]);
    assert!(close(fitted.height, 100.0 * (1.0 + FIT_PADDING)));
    assert_eq!(replica.zoom_percent(), 100);

    replica.set_viewport([200, 600]);
    let narrow = replica.camera();
    let expected = camera::fit(bounds, Vec2::new(200.0, 600.0)).unwrap();
    assert!(
        close(narrow.height, expected.height),
        "still fitted, so refitted"
    );
    assert!(narrow.height > fitted.height, "the width now covers");

    replica.zoom_in();
    assert_eq!(replica.zoom_percent(), 120);
    let zoomed = replica.camera();
    replica.set_viewport([800, 600]);
    assert!(
        camera::same(replica.camera(), zoomed),
        "a moved camera stays on resize"
    );

    // Once per session: a new part does not refit.
    let top = root(&bench.workbench, session);
    part(&mut bench, session, &top, "Far", 50.0, [900.0, 0.0]);
    assert!(camera::same(
        bench.workbench.replica(session).unwrap().camera(),
        zoomed
    ));
}

#[test]
fn an_empty_session_fits_when_its_first_artwork_arrives() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let session = bench.workbench.new_session().unwrap();
    let replica = bench.workbench.replica_mut(session).unwrap();
    replica.set_viewport([800, 600]);
    let before = replica.camera();
    let top = root(&bench.workbench, session);
    part(&mut bench, session, &top, "Square", 20.0, [300.0, 0.0]);
    let after = bench.workbench.replica(session).unwrap().camera();
    assert!(!camera::same(before, after));
    assert_eq!(after.center, [300.0, 0.0]);
}

#[test]
fn the_wheel_zooms_about_the_cursor_and_pans_move_by_world_distance() {
    let mut rig = Rig::new();
    let session = rig.session;
    let at = Vec2::new(620.0, 140.0);
    let under = rig.replica().world_at(at);
    rig.wb()
        .wheel(
            session,
            WheelEvent {
                position: at,
                delta_y: 300.0,
                unit: WheelUnit::Pixels,
            },
        )
        .unwrap();
    let zoomed = rig.replica().camera();
    assert!(
        close(zoomed.height, 600.0 * 1.1f32.powi(3)),
        "three notches out"
    );
    assert!(
        close2(rig.replica().world_at(at), under),
        "the point stays put"
    );
    rig.wb()
        .wheel(
            session,
            WheelEvent {
                position: at,
                delta_y: -1.0,
                unit: WheelUnit::Pages,
            },
        )
        .unwrap();
    assert!(close(rig.replica().camera().height, zoomed.height / 1.1));
    assert!(close2(rig.replica().world_at(at), under));

    // The middle button pans whatever the tool; 60 px right drags the world
    // with it, so the camera moves 60 units left.
    rig.pin();
    let from = Vec2::new(100.0, 100.0);
    rig.press(PointerEvent::primary(from).with_button(Button::Middle));
    assert_eq!(rig.replica().gesture(), GestureKind::Panning);
    assert_eq!(rig.bench.workbench.cursor(rig.session), Cursor::Grabbing);
    rig.drag(from + Vec2::new(60.0, -20.0));
    assert_eq!(rig.replica().camera().center, [-60.0, -20.0]);
    rig.up(from);
    assert_eq!(
        rig.replica().gesture(),
        GestureKind::Panning,
        "a primary release does not end a middle pan"
    );
    rig.wb()
        .pointer_up(
            session,
            PointerEvent::primary(from).with_button(Button::Middle),
        )
        .unwrap();
    assert_eq!(rig.replica().gesture(), GestureKind::Idle);
    assert_eq!(rig.replica().selection(), None, "a pan selects nothing");

    // Space turns the primary button into a pan, over a node too.
    rig.pin();
    assert!(rig.key(Key::Space, Modifiers::NONE));
    assert_eq!(rig.bench.workbench.cursor(rig.session), Cursor::Grab);
    rig.down(ARM_SCREEN);
    rig.drag(ARM_SCREEN + Vec2::new(0.0, 30.0));
    assert_eq!(rig.replica().camera().center, [0.0, 30.0]);
    rig.up(ARM_SCREEN);
    rig.wb()
        .key_up(session, KeyEvent::plain(Key::Space))
        .unwrap();
    assert_eq!(rig.replica().selection(), None);
    assert_eq!(rig.bench.workbench.cursor(rig.session), Cursor::Default);

    // So does the Hand tool, which hides the gizmo.
    rig.pin();
    rig.select(&rig.arm.clone());
    assert!(rig.layout().is_some());
    assert!(rig.key(Key::Char('h'), Modifiers::NONE));
    assert_eq!(rig.bench.workbench.tool(), Tool::Hand);
    assert!(rig.layout().is_none());
    assert_eq!(rig.bench.workbench.cursor(rig.session), Cursor::Grab);
    rig.down(ARM_SCREEN);
    rig.drag(ARM_SCREEN + Vec2::new(-10.0, 0.0));
    rig.up(ARM_SCREEN);
    assert_eq!(rig.replica().camera().center, [10.0, 0.0]);
    assert!(rig.key(Key::Char('V'), Modifiers::NONE));
    assert_eq!(rig.bench.workbench.tool(), Tool::Select);
}

#[test]
fn the_keys_zoom_by_a_step_fit_the_posed_bounds_and_toggle_the_grid() {
    let mut rig = Rig::new();
    assert!(rig.key(Key::Char('+'), Modifiers::NONE));
    assert!(close(rig.replica().camera().height, 500.0));
    assert!(rig.key(Key::Char('-'), Modifiers::NONE));
    assert!(rig.key(Key::Char('-'), Modifiers::NONE));
    assert!(close(rig.replica().camera().height, 720.0));
    assert_eq!(rig.replica().camera().center, [0.0, 0.0]);

    assert!(rig.key(Key::Char('f'), Modifiers::NONE));
    let bounds = rig.replica().scene().lock().view().bounds().unwrap();
    // Back/Front span x -250..-150, y -50..50; Arm spans x 80..120,
    // y 50..90. The box is 370 by 140; the 4:3 viewport is width-bound.
    assert!(close2(bounds.min, Vec2::new(-250.0, -50.0)));
    assert!(close2(bounds.max, Vec2::new(120.0, 90.0)));
    let fitted = rig.replica().camera();
    assert!(close(fitted.center[0], -65.0) && close(fitted.center[1], 20.0));
    assert!(close(fitted.height, 370.0 * 0.75 * (1.0 + FIT_PADDING)));
    assert_eq!(rig.replica().zoom_percent(), 100);
    let camera = rig.replica().camera().height;
    assert!(rig.key(Key::Char('f'), Modifiers::SHIFT), "focus mode");
    assert!(rig.bench.workbench.workspace(rig.session).unwrap().focus);
    assert!(close(rig.replica().camera().height, camera), "no fit");

    assert_eq!(rig.replica().scene().lock().background(), Background::Plain);
    assert!(rig.key(Key::Char('g'), Modifiers::NONE));
    assert_eq!(rig.replica().scene().lock().background(), Background::Dots);
    assert!(rig.key(Key::Char('g'), Modifiers::NONE));
    assert_eq!(rig.replica().scene().lock().background(), Background::Plain);
}

#[test]
fn a_click_selects_the_front_most_node_or_clears_and_is_never_an_edit() {
    let mut rig = Rig::new();
    let before = rig.history();
    rig.down(STACK_SCREEN);
    rig.up(STACK_SCREEN);
    assert_eq!(rig.replica().selection(), Some(&rig.front));
    rig.down(ARM_SCREEN);
    rig.up(ARM_SCREEN);
    assert_eq!(rig.replica().selection(), Some(&rig.arm));
    rig.down(EMPTY_SCREEN);
    rig.up(EMPTY_SCREEN);
    assert_eq!(rig.replica().selection(), None);
    assert_eq!(rig.history(), before, "no click made a history step");

    // A move under the threshold is still a click.
    rig.down(STACK_SCREEN);
    rig.drag(STACK_SCREEN + Vec2::new(0.005, 0.0));
    assert_eq!(rig.replica().gesture(), GestureKind::Pressing);
    rig.up(STACK_SCREEN);
    assert_eq!(rig.history(), before);
    assert_eq!(rig.scratch(&rig.front), None);

    // The secondary button selects nothing.
    rig.press(PointerEvent::primary(ARM_SCREEN).with_button(Button::Secondary));
    assert_eq!(rig.replica().selection(), Some(&rig.front));
    assert_ne!(rig.replica().selection(), Some(&rig.back));
}

#[test]
fn a_selected_group_stays_selected_when_a_press_lands_inside_it() {
    let mut rig = Rig::new();
    let body = rig.body.clone();
    rig.select(&body);
    rig.down(ARM_SCREEN);
    rig.up(ARM_SCREEN);
    assert_eq!(rig.replica().selection(), Some(&body), "the group is kept");
    rig.down(STACK_SCREEN);
    rig.up(STACK_SCREEN);
    assert_eq!(
        rig.replica().selection(),
        Some(&rig.front),
        "a hit outside it selects the hit"
    );

    // A selected part is not a group: a hit elsewhere moves the selection.
    let arm = rig.arm.clone();
    rig.select(&arm);
    rig.down(STACK_SCREEN);
    rig.up(STACK_SCREEN);
    assert_eq!(rig.replica().selection(), Some(&rig.front));

    // Dragging inside a kept group moves the group.
    rig.select(&body);
    let before = rig.translation(&body);
    rig.down(ARM_SCREEN);
    rig.drag(ARM_SCREEN + Vec2::new(20.0, 0.0));
    rig.up(ARM_SCREEN + Vec2::new(20.0, 0.0));
    assert!(close3(
        rig.translation(&body),
        before + Vec3::new(20.0, 0.0, 0.0)
    ));
}

#[test]
fn a_drag_previews_as_scratch_and_commits_one_authored_edit_under_a_turned_scaled_parent() {
    let mut rig = Rig::new();
    let arm = rig.arm.clone();
    let (rev, steps, start) = rig.history();
    assert_eq!(start, Vec3::new(10.0, 0.0, 0.0));

    rig.down(ARM_SCREEN);
    assert_eq!(rig.replica().selection(), Some(&arm));
    assert_eq!(rig.replica().gesture(), GestureKind::Pressing);
    assert_eq!(rig.bench.workbench.cursor(rig.session), Cursor::Default);
    // 30 px right is 30 world units right; the parent turns that a quarter
    // clockwise, to -y, and halves it.
    rig.drag(ARM_SCREEN + Vec2::new(10.0, 0.0));
    assert_eq!(rig.replica().gesture(), GestureKind::Moving);
    assert_eq!(rig.bench.workbench.cursor(rig.session), Cursor::Grabbing);
    assert!(close3(
        rig.scratch_translation(&arm).unwrap(),
        Vec3::new(10.0, -5.0, 0.0)
    ));
    rig.drag(ARM_SCREEN + Vec2::new(30.0, 0.0));
    assert!(close3(
        rig.scratch_translation(&arm).unwrap(),
        Vec3::new(10.0, -15.0, 0.0)
    ));
    let layout = rig.layout().unwrap();
    assert!(
        close2(
            (layout.min + layout.max) / 2.0,
            ARM_SCREEN + Vec2::new(30.0, 0.0)
        ),
        "the gizmo follows the scratch"
    );
    assert_eq!(rig.replica().rev(), rev, "nothing is sent while it moves");

    rig.up(ARM_SCREEN + Vec2::new(30.0, 0.0));
    assert!(close3(rig.translation(&arm), Vec3::new(10.0, -15.0, 0.0)));
    assert_eq!(rig.replica().rev(), rev + 1);
    assert_eq!(rig.replica().undo_steps(), steps + 1, "one history step");
    assert_eq!(rig.scratch(&arm), None, "the scratch is gone");
    assert_eq!(rig.replica().gesture(), GestureKind::Idle);
    let layout = rig.layout().unwrap();
    assert!(close2(
        (layout.min + layout.max) / 2.0,
        ARM_SCREEN + Vec2::new(30.0, 0.0)
    ));

    let session = rig.session;
    rig.wb().undo(session).unwrap();
    assert_eq!(rig.translation(&arm), start, "one undo takes it back");
}

#[test]
fn arrow_keys_nudge_the_selection_by_world_units() {
    let mut rig = Rig::new();
    let arm = rig.arm.clone();
    assert!(!rig.key(Key::Right, Modifiers::NONE), "nothing selected");
    rig.select(&arm);
    let steps = rig.replica().undo_steps();
    assert!(rig.key(Key::Right, Modifiers::NONE));
    assert!(close3(rig.translation(&arm), Vec3::new(10.0, -0.5, 0.0)));
    assert!(rig.key(Key::Up, Modifiers::SHIFT));
    assert!(close3(rig.translation(&arm), Vec3::new(15.0, -0.5, 0.0)));
    assert_eq!(rig.replica().undo_steps(), steps + 2);
}

/// Starts a move on Arm and leaves it moving with scratch.
fn moving(rig: &mut Rig) {
    rig.down(ARM_SCREEN);
    rig.drag(ARM_SCREEN + Vec2::new(25.0, 5.0));
    assert_eq!(rig.replica().gesture(), GestureKind::Moving);
    assert!(rig.scratch(&rig.arm).is_some());
}

fn assert_cancelled(rig: &mut Rig, before: (u64, usize, Vec3)) {
    assert_eq!(rig.replica().gesture(), GestureKind::Idle);
    assert_eq!(rig.scratch(&rig.arm), None);
    rig.up(ARM_SCREEN + Vec2::new(25.0, 5.0));
    assert_eq!(
        rig.history(),
        before,
        "the release after a cancel sends nothing"
    );
}

#[test]
fn escape_cancels_a_drag_and_then_clears_the_selection() {
    let mut rig = Rig::new();
    let before = rig.history();
    moving(&mut rig);
    assert!(rig.key(Key::Escape, Modifiers::NONE));
    assert_cancelled(&mut rig, before);
    assert_eq!(rig.replica().selection(), Some(&rig.arm));
    assert!(rig.key(Key::Escape, Modifiers::NONE));
    assert_eq!(rig.replica().selection(), None);
    assert!(!rig.key(Key::Escape, Modifiers::NONE));
}

#[test]
fn an_undo_request_during_a_drag_only_cancels_it() {
    let mut rig = Rig::new();
    let before = rig.history();
    assert!(before.1 > 0, "there is something to undo");
    moving(&mut rig);
    assert!(rig.key(Key::Char('z'), Modifiers::COMMAND));
    assert_cancelled(&mut rig, before);
    moving(&mut rig);
    assert!(rig.key(
        Key::Char('Z'),
        Modifiers {
            shift: true,
            ..Modifiers::COMMAND
        }
    ));
    assert_cancelled(&mut rig, before);

    // Outside a drag it undoes, through the workbench.
    assert!(rig.key(Key::Char('z'), Modifiers::COMMAND));
    assert_eq!(rig.replica().undo_steps(), before.1 - 1);
    assert_eq!(rig.replica().redo_steps(), 1);
}

#[test]
fn undo_and_redo_called_directly_during_a_drag_only_cancel_it() {
    let mut rig = Rig::new();
    let session = rig.session;
    let before = rig.history();
    moving(&mut rig);
    rig.wb().undo(session).unwrap();
    assert_cancelled(&mut rig, before);
    moving(&mut rig);
    rig.wb().redo(session).unwrap();
    assert_cancelled(&mut rig, before);

    rig.wb().undo(session).unwrap();
    assert_eq!(rig.replica().undo_steps(), before.1 - 1, "then it undoes");
    rig.wb().redo(session).unwrap();
    assert_eq!(rig.history(), (before.0 + 2, before.1, before.2));
}

#[test]
fn losing_focus_cancels_a_drag_and_releases_space() {
    let mut rig = Rig::new();
    let session = rig.session;
    let before = rig.history();
    rig.key(Key::Space, Modifiers::NONE);
    rig.wb().viewport_cancel(session).unwrap();
    assert_eq!(
        rig.bench.workbench.cursor(rig.session),
        Cursor::Default,
        "Space is up"
    );
    moving(&mut rig);
    rig.wb().viewport_cancel(session).unwrap();
    assert_cancelled(&mut rig, before);
}

#[test]
fn a_selection_change_cancels_a_drag_on_another_node() {
    let mut rig = Rig::new();
    let before = rig.history();
    moving(&mut rig);
    let arm = rig.arm.clone();
    rig.select(&arm);
    assert_eq!(
        rig.replica().gesture(),
        GestureKind::Moving,
        "selecting the dragged node again keeps the drag"
    );
    let front = rig.front.clone();
    rig.select(&front);
    assert_cancelled(&mut rig, before);

    // So does switching tools from the toolbar; the keys wait for the drag.
    moving(&mut rig);
    assert!(!rig.key(Key::Char('h'), Modifiers::NONE));
    assert_eq!(rig.replica().gesture(), GestureKind::Moving);
    rig.wb().set_tool(Tool::Hand);
    assert_cancelled(&mut rig, before);
}

#[test]
fn an_agents_edit_during_a_drag_keeps_the_scratch_and_the_commit_lands() {
    let mut rig = Rig::new();
    let session = rig.session;
    let arm = rig.arm.clone();
    let rev = rig.replica().rev();
    rig.down(ARM_SCREEN);
    rig.drag(ARM_SCREEN + Vec2::new(20.0, 0.0));
    let scratch = rig.scratch_translation(&arm).unwrap();

    let top = root(rig.wb(), session);
    body(rig.bench.agent(add_group(session, top.clone(), "Prop")));
    assert!(rig.wb().pump());
    assert_eq!(rig.replica().rev(), rev + 1);
    assert_eq!(rig.scratch_translation(&arm), Some(scratch));
    assert_eq!(rig.replica().gesture(), GestureKind::Moving);

    rig.drag(ARM_SCREEN + Vec2::new(40.0, 0.0));
    // Another one the app has not pumped yet: the release installs it first.
    body(rig.bench.agent(add_group(session, top, "Hat")));
    rig.up(ARM_SCREEN + Vec2::new(40.0, 0.0));
    assert_eq!(rig.replica().rev(), rev + 3);
    assert_eq!(rig.replica().model().node_count(), 7);
    assert!(close3(rig.translation(&arm), Vec3::new(10.0, -20.0, 0.0)));
    assert_eq!(rig.scratch(&arm), None);
    assert!(rig.wb().notices().is_empty(), "{:?}", rig.wb().notices());
}

#[test]
fn a_drag_whose_node_an_agent_deleted_ends_without_an_edit() {
    let mut rig = Rig::new();
    let session = rig.session;
    let arm = rig.arm.clone();
    let steps = rig.replica().undo_steps();
    rig.down(ARM_SCREEN);
    rig.drag(ARM_SCREEN + Vec2::new(20.0, 0.0));
    body(rig.bench.agent(Command::NodeDelete {
        session,
        node: arm.clone(),
    }));
    rig.up(ARM_SCREEN + Vec2::new(20.0, 0.0));
    assert!(rig.replica().model().node(&arm).is_none());
    assert_eq!(rig.replica().gesture(), GestureKind::Idle);
    assert_eq!(
        rig.replica().undo_steps(),
        steps + 1,
        "only the agent's edit"
    );
}

/// The world point a turn of `angle` about `pivot` takes `from` to.
fn turned(from: Vec2, pivot: Vec2, angle: f32) -> Vec2 {
    pivot + Vec2::from_angle(angle).rotate(from - pivot)
}

fn posed_rig() -> (Rig, NodeId) {
    let mut rig = Rig::new();
    let front = rig.front.clone();
    pose(&mut rig, &front);
    let local = rig
        .replica()
        .scene()
        .lock()
        .view()
        .node_local_transform(&front)
        .unwrap();
    assert!(close(local.rotation.z, 0.5), "posed: {local:?}");
    assert!(close2(local.scale, Vec2::splat(1.5)), "posed: {local:?}");
    rig.select(&front);
    (rig, front)
}

#[test]
fn the_rotation_handle_turns_the_posed_node_and_commits_to_the_authored_rotation() {
    for (snap, angle, landed) in [(false, 0.3, 0.3), (true, 0.3, std::f32::consts::PI / 12.0)] {
        let (mut rig, front) = posed_rig();
        let pivot = Vec2::new(-200.0, 0.0);
        let layout = rig.layout().unwrap();
        let handle = layout.center(Handle::Rotate);
        rig.drag(handle);
        assert_eq!(rig.replica().hovered_handle(), Some(Handle::Rotate));
        assert_eq!(rig.bench.workbench.cursor(rig.session), Cursor::Grab);
        rig.down(handle);
        assert_eq!(rig.replica().gesture(), GestureKind::Rotating);
        assert_eq!(
            rig.replica().selection(),
            Some(&front),
            "a handle never picks"
        );
        let from = rig.replica().world_at(handle);
        let to = rig.screen(turned(from, pivot, angle));
        let modifiers = if snap {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        };
        rig.drag_with(to, modifiers);
        assert_eq!(rig.bench.workbench.cursor(rig.session), Cursor::Grabbing);
        let scratch = rig.scratch(&front).unwrap().rotation.unwrap();
        assert!(
            close(scratch.z, 0.5 + landed),
            "on the posed value: {scratch}"
        );
        let steps = rig.replica().undo_steps();
        rig.up(to);
        assert!(
            close(rig.authored_rotation(&front), landed),
            "on the authored value"
        );
        assert_eq!(rig.replica().undo_steps(), steps + 1);
        assert_eq!(rig.scratch(&front), None);
    }
}

#[test]
fn a_corner_scales_the_posed_node_and_commits_to_the_authored_scale() {
    for (snap, ratio, landed) in [(false, 1.37, 1.37), (true, 1.37, 1.4), (false, 0.001, 0.02)] {
        let (mut rig, front) = posed_rig();
        let pivot = Vec2::new(-200.0, 0.0);
        let corner = rig
            .layout()
            .unwrap()
            .center(Handle::Corner(Corner::BottomRight));
        rig.drag(corner);
        assert_eq!(rig.bench.workbench.cursor(rig.session), Cursor::ResizeNwse);
        rig.down(corner);
        assert_eq!(rig.replica().gesture(), GestureKind::Scaling);
        let from = rig.replica().world_at(corner);
        let to = rig.screen(pivot + (from - pivot) * ratio);
        let modifiers = if snap {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        };
        rig.drag_with(to, modifiers);
        let scratch = rig.scratch(&front).unwrap().scale.unwrap();
        assert!(close2(scratch, Vec2::splat(1.5 * landed)), "{scratch}");
        rig.up(to);
        assert!(close2(rig.authored_scale(&front), Vec2::splat(landed)));
        assert_eq!(rig.scratch(&front), None);
    }

    // A press and release on a handle without a move is not an edit.
    let (mut rig, _) = posed_rig();
    let before = rig.replica().rev();
    let corner = rig
        .layout()
        .unwrap()
        .center(Handle::Corner(Corner::TopLeft));
    rig.down(corner);
    rig.up(corner);
    assert_eq!(rig.replica().rev(), before);
}

#[test]
fn escape_cancels_a_handle_drag() {
    let (mut rig, front) = posed_rig();
    let rev = rig.replica().rev();
    let handle = rig.layout().unwrap().center(Handle::Rotate);
    rig.down(handle);
    rig.drag(handle + Vec2::new(40.0, 0.0));
    assert!(rig.scratch(&front).is_some());
    rig.key(Key::Escape, Modifiers::NONE);
    assert_eq!(rig.scratch(&front), None);
    rig.up(handle + Vec2::new(40.0, 0.0));
    assert_eq!(rig.replica().rev(), rev);
    assert_eq!(rig.authored_rotation(&front), 0.0);
}

#[test]
fn tab_moves_focus_through_the_handles_and_arrows_step_the_focused_one() {
    let (mut rig, front) = posed_rig();
    let order = Handle::ALL;
    for handle in order {
        assert!(rig.key(Key::Tab, Modifiers::NONE));
        assert_eq!(rig.replica().focused_handle(), Some(handle));
    }
    assert!(
        !rig.key(Key::Tab, Modifiers::NONE),
        "focus leaves the gizmo"
    );
    assert_eq!(rig.replica().focused_handle(), None);
    assert!(rig.key(Key::Tab, Modifiers::SHIFT));
    assert_eq!(rig.replica().focused_handle(), Some(Handle::Rotate));

    let steps = rig.replica().undo_steps();
    assert!(rig.key(Key::Left, Modifiers::NONE));
    assert!(close(
        rig.authored_rotation(&front),
        std::f32::consts::PI / 12.0
    ));
    assert!(rig.key(Key::Right, Modifiers::NONE));
    assert!(close(rig.authored_rotation(&front), 0.0));
    // Up and down are not the rotation handle's: they nudge.
    assert!(rig.key(Key::Up, Modifiers::NONE));
    assert!(close3(rig.translation(&front), Vec3::new(-200.0, 1.0, 0.0)));

    assert!(rig.key(Key::Tab, Modifiers::SHIFT));
    assert_eq!(
        rig.replica().focused_handle(),
        Some(Handle::Corner(Corner::BottomLeft))
    );
    assert!(rig.key(Key::Up, Modifiers::NONE));
    assert!(close2(rig.authored_scale(&front), Vec2::splat(1.1)));
    assert!(rig.key(Key::Left, Modifiers::NONE));
    assert!(close2(rig.authored_scale(&front), Vec2::ONE));
    assert_eq!(rig.replica().undo_steps(), steps + 5);

    let primitives = rig.frame();
    assert!(
        primitives.iter().any(|p| matches!(
            p,
            Primitive::Rect { stroke: Some(s), fill: None, .. } if s.width == 2.0
        )),
        "the focus ring is drawn"
    );
    rig.select(&rig.back.clone());
    assert_eq!(
        rig.replica().focused_handle(),
        None,
        "a new selection drops focus"
    );
}

fn contains(primitive: &Primitive, point: Vec2) -> bool {
    match primitive {
        Primitive::Rect { min, max, .. } => {
            point.x >= min.x && point.x <= max.x && point.y >= min.y && point.y <= max.y
        }
        Primitive::Circle { center, radius, .. } => (point - *center).length() <= *radius,
        other => panic!("a handle is drawn as a rect or circle, not {other:?}"),
    }
}

#[test]
fn hit_testing_and_the_drawn_handles_agree_at_every_zoom() {
    let mut rig = Rig::new();
    rig.select(&rig.front.clone());
    for height in [300.0, 600.0, 1500.0] {
        rig.replica_mut().set_camera(Camera {
            center: [-150.0, 40.0],
            height,
        });
        let layout = rig.layout().unwrap();
        for (i, handle) in Handle::ALL.into_iter().enumerate() {
            let center = layout.center(handle);
            assert_eq!(layout.hit(center), Some(handle), "at height {height}");
            // Box, four corners, stem, rotation: the handles are 1..=4 and 6.
            let drawn = rig.frame();
            assert_eq!(drawn.len(), 7);
            let index = if i < 4 { 1 + i } else { 6 };
            assert!(contains(&drawn[index], center), "{handle:?} at {height}");

            // The pointer over it lights it in the next frame.
            rig.drag(center);
            assert_eq!(rig.replica().hovered_handle(), Some(handle));
            let lit = &rig.frame()[index];
            let width = match lit {
                Primitive::Rect { stroke, .. } | Primitive::Circle { stroke, .. } => {
                    stroke.unwrap().width
                }
                _ => unreachable!(),
            };
            assert_eq!(width, 3.0, "hovered stroke");
        }
        let session = rig.session;
        rig.wb().pointer_leave(session).unwrap();
        assert_eq!(rig.replica().hovered_handle(), None, "left the viewport");
        // The slop reaches just past the drawn edge, and no further.
        let corner = layout.center(Handle::Corner(Corner::TopLeft));
        assert!(layout.hit(corner - Vec2::splat(3.5)).is_some());
        assert!(layout.hit(corner - Vec2::splat(4.0)).is_none());
        let rotate = layout.center(Handle::Rotate);
        assert!(layout.hit(rotate + Vec2::new(0.0, -4.5)).is_some());
        assert!(layout.hit(rotate + Vec2::new(0.0, -5.0)).is_none());
    }
    // Sizes are logical pixels: a scale factor does not change them.
    rig.replica_mut().set_viewport([1600, 1200]);
    rig.replica_mut().set_scale_factor(2.0);
    rig.pin();
    let layout = rig.layout().unwrap();
    assert!(close2(layout.min, Vec2::new(150.0, 250.0)));
    assert!(close2(layout.max, Vec2::new(250.0, 350.0)));
}

#[test]
fn the_gizmo_covers_a_groups_enabled_parts_and_hides_without_a_selection() {
    let mut rig = Rig::new();
    assert!(rig.frame().is_empty());
    let top = root(&rig.bench.workbench, rig.session);
    rig.select(&top);
    let layout = rig.layout().unwrap();
    assert!(close2(layout.min, Vec2::new(150.0, 210.0)));
    assert!(close2(layout.max, Vec2::new(520.0, 350.0)));

    let session = rig.session;
    let front = rig.front.clone();
    let back = rig.back.clone();
    for node in [&front, &back] {
        set(
            rig.wb(),
            session,
            node,
            NodePatch {
                enabled: Some(false),
                ..NodePatch::default()
            },
        );
    }
    let layout = rig.layout().unwrap();
    assert!(close2(layout.min, Vec2::new(480.0, 210.0)), "only Arm");
}

/// lan.clm open in a workbench; the folder lives as long as the bench.
fn open_lan() -> (Bench, SessionId, tempfile::TempDir) {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/characters/lan.clm"
    ))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lan.clm");
    std::fs::write(&path, bytes).unwrap();
    let (host, storage) = common::granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.open_file(&path).unwrap();
    bench.settle();
    let session = bench.workbench.active().unwrap();
    (bench, session, dir)
}

#[test]
fn lan_picks_and_moves_a_real_part() {
    let (mut bench, session, _dir) = open_lan();
    let replica = bench.workbench.replica_mut(session).unwrap();
    replica.set_viewport([800, 1000]);
    let fitted = replica.camera();
    assert_eq!(replica.zoom_percent(), 100);
    replica.scene().lock().view_mut().tick(0.0);

    // The middle of the fitted view lands on the character.
    let middle = Vec2::new(400.0, 500.0);
    bench
        .workbench
        .pointer_down(session, PointerEvent::primary(middle))
        .unwrap();
    let picked = bench
        .workbench
        .replica(session)
        .unwrap()
        .selection()
        .cloned()
        .unwrap();
    let rev = bench.workbench.replica(session).unwrap().rev();
    let to = middle + Vec2::new(12.0, 0.0);
    bench
        .workbench
        .pointer_move(session, PointerEvent::primary(to))
        .unwrap();
    bench
        .workbench
        .pointer_up(session, PointerEvent::primary(to))
        .unwrap();
    let replica = bench.workbench.replica(session).unwrap();
    assert_eq!(replica.rev(), rev + 1, "{:?}", bench.workbench.notices());
    assert!(camera::same(replica.camera(), fitted));
    let scene = replica.scene().lock();
    let puppet = scene.view().puppet();
    assert!(
        puppet
            .scratch_transform(puppet.node_idx(&picked).unwrap())
            .is_none()
    );
}

/// At the rest pose lan's pitch variants are faded to a residue of
/// opacity; a press on the skirt or the chest must select what is drawn
/// there instead.
#[test]
fn lan_picks_the_drawn_part_over_a_faded_variant() {
    let (mut bench, session, _dir) = open_lan();
    let replica = bench.workbench.replica_mut(session).unwrap();
    replica.set_viewport([822, 610]);
    replica.set_scale_factor(1.0);
    replica.scene().lock().view_mut().tick(0.0);
    for at in [Vec2::new(411.0, 270.0), Vec2::new(411.0, 160.0)] {
        bench
            .workbench
            .pointer_down(session, PointerEvent::primary(at))
            .unwrap();
        bench
            .workbench
            .pointer_up(session, PointerEvent::primary(at))
            .unwrap();
        let replica = bench.workbench.replica(session).unwrap();
        let picked = replica.selection().cloned().unwrap();
        let scene = replica.scene().lock();
        let puppet = scene.view().puppet();
        let node = puppet.get(puppet.node_idx(&picked).unwrap()).unwrap();
        let catchlight_core::NodeKind::Part(part) = &node.kind else {
            panic!("{picked} at {at} is not a part");
        };
        // Judged apart from the culling rule under test: the garment
        // itself is drawn opaque.
        assert!(
            part.opacity > 0.5,
            "{picked} at {at} barely draws: opacity {}",
            part.opacity
        );
    }
}
