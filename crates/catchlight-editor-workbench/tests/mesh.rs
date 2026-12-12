//! Mesh mode driven by synthetic events against a real host: entering and
//! leaving, the mesh tools, the draft's own history, applying, staleness,
//! the guard, the canvas overlay and generation.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

mod common;

use std::path::Path;

use catchlight_core::Vec2;
use catchlight_core::formats::clm::ClmIndices;
use catchlight_editor_protocol::{
    Camera, Command, ErrorCode, MeshSetArgs, NodeId, NodeKindArg, NodePatch, Request, ResponseBody,
    SessionId, TextureEncoding,
};
use catchlight_editor_server::Attachments;
use catchlight_editor_workbench::camera;
use catchlight_editor_workbench::chrome::WindowAction;
use catchlight_editor_workbench::mesh::{
    CONTOUR_MARGIN_MAX, CONTOUR_SPACING_MIN, GRID_MAX, GRID_MIN, GenerateField, GenerateMethod,
    MeshView, OPACITY_MIN, SelectionView,
};
use catchlight_editor_workbench::vertices::{
    HIT_RADIUS, SELECTED_RADIUS, TRIANGLE_STROKE, VERTEX_RADIUS,
};
use catchlight_editor_workbench::workspace::SidePanel;
use catchlight_editor_workbench::{
    Answer, AnswerError, Background, Content, Cursor, Generate, GestureKind, Guarded, Key,
    KeyEvent, MeshLayout, MeshMode, MeshTool, Mode, Modifiers, NoticeLevel, PointerEvent,
    Primitive, PromptKind, Replica, Workbench,
};

use common::{Bench, add_group, body, gated, granted, root};

/// 800 by 600 logical pixels.
const SIZE: [u32; 2] = [800, 600];

/// An uncompressed, top-left-origin 32-bit TGA, opaque where `opaque` says.
fn tga(width: u16, height: u16, opaque: impl Fn(u16, u16) -> bool) -> Vec<u8> {
    let mut bytes = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    bytes.extend_from_slice(&width.to_le_bytes());
    bytes.extend_from_slice(&height.to_le_bytes());
    bytes.extend_from_slice(&[32, 0x28]);
    for y in 0..height {
        for x in 0..width {
            let alpha = if opaque(x, y) { 255 } else { 0 };
            bytes.extend_from_slice(&[40, 80, 160, alpha]);
        }
    }
    bytes
}

/// A 64-texel square texture whose art is the middle 48 texels.
fn framed_art() -> Vec<u8> {
    tga(64, 64, |x, y| (8..56).contains(&x) && (8..56).contains(&y))
}

fn node(
    sent: Result<catchlight_editor_workbench::Done, catchlight_editor_workbench::Refusal>,
) -> NodeId {
    match sent.unwrap().body {
        ResponseBody::Node { node, .. } => node,
        other => panic!("expected Node, got {other:?}"),
    }
}

/// A square part of half-side `half` at `at`, its UVs flipped left to right
/// when `flipped`, with `art` as its texture if given.
fn part(
    bench: &mut Bench,
    session: SessionId,
    name: &str,
    half: f32,
    at: [f32; 2],
    flipped: bool,
    art: Option<Vec<u8>>,
) -> NodeId {
    let top = root(&bench.workbench, session);
    let wb = &mut bench.workbench;
    let part = node(wb.send(Command::NodeAdd {
        session,
        parent: top,
        kind: NodeKindArg::Part,
        name: Some(name.into()),
        node: None,
    }));
    let (left, right) = if flipped { (1.0, 0.0) } else { (0.0, 1.0) };
    wb.send(Command::MeshSet {
        session,
        if_rev: None,
        edit: MeshSetArgs {
            node: part.clone(),
            verts: vec![[-half, -half], [half, -half], [half, half], [-half, half]],
            uvs: vec![[left, 1.0], [right, 1.0], [right, 0.0], [left, 0.0]],
            indices: vec![[0, 1, 2], [0, 2, 3]],
            origin: [0.0, 0.0],
            deform_mapping: None,
        },
    })
    .unwrap();
    wb.send(Command::NodeSet {
        session,
        node: part.clone(),
        patch: NodePatch {
            translate: Some([at[0], at[1], 0.0]),
            ..NodePatch::default()
        },
    })
    .unwrap();
    if let Some(art) = art {
        let mut attachments = Attachments::none();
        attachments.insert("texture", art);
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
    }
    part
}

/// - `Square`: a 64-unit square part at (100, 50) over [`framed_art`].
/// - `Flipped`: the same, its texture mirrored left to right.
/// - `Blank`: the same over a texture with nothing opaque.
/// - `Bare`: a part with no texture.
/// - `Body`: a group.
struct Canvas {
    bench: Bench,
    session: SessionId,
    square: NodeId,
    flipped: NodeId,
    blank: NodeId,
    bare: NodeId,
    body: NodeId,
}

impl Canvas {
    fn new() -> Self {
        let (host, storage) = gated();
        let mut bench = Bench::over(host, storage);
        let session = bench.workbench.new_session().unwrap();
        let top = root(&bench.workbench, session);
        let body = node(bench.workbench.send(add_group(session, top, "Body")));
        let square = part(
            &mut bench,
            session,
            "Square",
            32.0,
            [100.0, 50.0],
            false,
            Some(framed_art()),
        );
        let flipped = part(
            &mut bench,
            session,
            "Flipped",
            32.0,
            [-200.0, 0.0],
            true,
            Some(framed_art()),
        );
        let blank = part(
            &mut bench,
            session,
            "Blank",
            32.0,
            [0.0, -200.0],
            false,
            Some(tga(16, 16, |_, _| false)),
        );
        let bare = part(&mut bench, session, "Bare", 32.0, [0.0, 200.0], false, None);
        let mut canvas = Self {
            bench,
            session,
            square,
            flipped,
            blank,
            bare,
            body,
        };
        canvas.replica_mut().set_viewport(SIZE);
        canvas.replica_mut().set_camera(Self::ARRANGE);
        canvas
    }

    const ARRANGE: Camera = Camera {
        center: [0.0, 0.0],
        height: 600.0,
    };

    const fn wb(&mut self) -> &mut Workbench {
        &mut self.bench.workbench
    }

    fn replica(&self) -> &Replica {
        self.bench.workbench.replica(self.session).unwrap()
    }

    fn workspace(&self) -> catchlight_editor_workbench::workspace::Workspace {
        self.bench.workbench.workspace(self.session).unwrap()
    }

    fn replica_mut(&mut self) -> &mut Replica {
        let session = self.session;
        self.wb().replica_mut(session).unwrap()
    }

    fn mesh(&self) -> &MeshMode {
        self.replica().mesh().expect("in mesh mode")
    }

    fn view(&self) -> MeshView {
        self.replica().mesh_view().expect("in mesh mode")
    }

    fn select(&mut self, node: &NodeId) {
        let session = self.session;
        self.wb().select(session, Some(node.clone())).unwrap();
    }

    /// Selects `node` and enters mesh mode on it, with the mesh camera at
    /// one local unit per pixel: local `(x, y)` is at screen
    /// `(400 + x, 300 - y)`.
    fn enter(&mut self, node: &NodeId) {
        self.select(node);
        let session = self.session;
        self.wb().set_mode(session, Mode::Mesh).unwrap();
        self.pin(600.0);
    }

    fn pin(&mut self, height: f32) {
        self.replica_mut().set_camera(Camera {
            center: [0.0, 0.0],
            height,
        });
    }

    fn frame(&self) -> Vec<Primitive> {
        let mut scene = self.replica().scene().lock();
        scene.view_mut().tick(0.0);
        let mut out = Vec::new();
        scene.overlay(&mut out);
        out
    }

    fn press(&mut self, event: PointerEvent) {
        let session = self.session;
        self.wb().pointer_down(session, event).unwrap();
    }

    fn click(&mut self, at: Vec2) {
        self.press(PointerEvent::primary(at));
        self.up(at);
    }

    fn shift_click(&mut self, at: Vec2) {
        let event = PointerEvent::primary(at).with_modifiers(Modifiers::SHIFT);
        self.press(event);
        self.up(at);
    }

    fn drag(&mut self, at: Vec2) {
        let session = self.session;
        self.wb()
            .pointer_move(session, PointerEvent::primary(at))
            .unwrap();
    }

    fn up(&mut self, at: Vec2) {
        let session = self.session;
        self.wb()
            .pointer_up(session, PointerEvent::primary(at))
            .unwrap();
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) -> bool {
        let session = self.session;
        self.wb()
            .key_down(session, KeyEvent::new(key, modifiers))
            .unwrap()
    }

    fn position(&self, index: u32) -> Vec2 {
        self.mesh().position(index).unwrap()
    }

    fn positions(&self) -> Vec<Vec2> {
        (0..self.mesh().vertex_count() as u32)
            .map(|i| self.position(i))
            .collect()
    }

    /// The part's mesh in the model.
    fn model_verts(&self, node: &NodeId) -> Vec<f32> {
        self.replica()
            .model()
            .node(node)
            .unwrap()
            .mesh()
            .unwrap()
            .verts
            .clone()
    }

    /// The session's revision and history, which a draft leaves alone.
    fn history(&self) -> (u64, usize, usize) {
        let replica = self.replica();
        (replica.rev(), replica.undo_steps(), replica.redo_steps())
    }

    fn the_prompt(&self) -> (catchlight_editor_workbench::PromptId, PromptKind) {
        let prompt = self.bench.workbench.prompts().next().expect("a prompt");
        (prompt.id, prompt.kind.clone())
    }

    fn last_notice(&self) -> &str {
        &self
            .bench
            .workbench
            .notices()
            .last()
            .expect("a notice")
            .text
    }

    /// An agent's edit on another thread, installed by a pump.
    fn agent_edit(&mut self) {
        let session = self.session;
        let body = self.body.clone();
        self.bench.agent(Command::NodeSet {
            session,
            node: body,
            patch: NodePatch {
                translate: Some([5.0, 0.0, 0.0]),
                ..NodePatch::default()
            },
        });
        self.wb().pump();
    }
}

/// Square's corners on the pinned mesh camera, in vertex order.
const V0: Vec2 = Vec2::new(368.0, 332.0);
const V1: Vec2 = Vec2::new(432.0, 332.0);
const V2: Vec2 = Vec2::new(432.0, 268.0);
const V3: Vec2 = Vec2::new(368.0, 268.0);
const EMPTY: Vec2 = Vec2::new(700.0, 100.0);

fn close2(a: Vec2, b: Vec2) -> bool {
    (a - b).length() < 1e-3
}

#[test]
fn mesh_mode_needs_a_selected_part_with_artwork() {
    let mut canvas = Canvas::new();
    let session = canvas.session;
    let refused = canvas.wb().set_mode(session, Mode::Mesh).unwrap_err();
    assert_eq!(refused.message, "Select a textured part to edit its mesh.");
    assert_eq!(canvas.last_notice(), refused.message, "shown as a notice");
    assert_eq!(canvas.replica().mode(), Mode::Arrange);

    let body = canvas.body.clone();
    canvas.select(&body);
    assert!(canvas.key(Key::Char('m'), Modifiers::NONE));
    assert_eq!(canvas.replica().mode(), Mode::Arrange);
    assert_eq!(
        canvas.last_notice(),
        "Select a textured part to edit its mesh."
    );

    let bare = canvas.bare.clone();
    canvas.select(&bare);
    let refused = canvas.wb().set_mode(session, Mode::Mesh).unwrap_err();
    assert_eq!(refused.message, "Import artwork before editing this mesh.");
    assert_eq!(canvas.replica().mode(), Mode::Arrange);
    assert_eq!(canvas.replica().scene().lock().content(), Content::Model);
}

#[test]
fn mesh_mode_holds_the_pose_and_swaps_the_canvas_until_it_is_left() {
    let mut canvas = Canvas::new();
    let session = canvas.session;
    let square = canvas.square.clone();
    canvas.select(&square);
    assert!(
        canvas
            .frame()
            .iter()
            .any(|p| matches!(p, Primitive::Rect { .. })),
        "the gizmo shows"
    );
    assert!(canvas.replica().scene().lock().view().motion_running());

    assert!(canvas.key(Key::Char('m'), Modifiers::NONE));
    assert_eq!(canvas.replica().mode(), Mode::Mesh);
    {
        let scene = canvas.replica().scene().lock();
        assert!(!scene.view().motion_running(), "the pose is held");
        assert_eq!(scene.content(), Content::Nothing);
        assert_eq!(scene.background(), Background::Checker);
        // Fitted to the vertices in local space, wherever the part is.
        let camera = scene.camera();
        assert_eq!(camera.center, [0.0, 0.0]);
        assert!((camera.height - 64.0 * 1.35).abs() < 1e-3, "{camera:?}");
    }
    assert_eq!(canvas.replica().zoom_percent(), 100);
    let frame = canvas.frame();
    assert!(
        !frame.iter().any(|p| matches!(p, Primitive::Rect { .. })),
        "no gizmo"
    );
    assert!(matches!(frame[0], Primitive::Image { opacity, .. } if opacity == 1.0));
    let mesh = canvas.mesh();
    assert_eq!((mesh.vertex_count(), mesh.triangle_count()), (4, 2));
    assert_eq!(mesh.node(), &square);
    assert!(!mesh.dirty() && !mesh.stale());

    // F fits the mesh, not the model.
    canvas.pin(10.0);
    assert!(canvas.key(Key::Char('f'), Modifiers::NONE));
    assert!((canvas.replica().camera().height - 64.0 * 1.35).abs() < 1e-3);
    // G toggles the grid mesh mode returns to, not its checkerboard.
    assert!(canvas.key(Key::Char('g'), Modifiers::NONE));
    assert_eq!(
        canvas.replica().scene().lock().background(),
        Background::Checker
    );

    assert!(canvas.key(Key::Escape, Modifiers::NONE));
    assert_eq!(canvas.replica().mode(), Mode::Arrange);
    let scene = canvas.replica().scene().lock();
    assert!(scene.view().motion_running());
    assert_eq!(scene.content(), Content::Model);
    assert_eq!(scene.background(), Background::Dots);
    assert!(scene.mesh().is_none());
    assert!(
        camera::same(scene.camera(), Canvas::ARRANGE),
        "the arrange camera is back"
    );
    drop(scene);
    assert_eq!(
        canvas.replica().selection(),
        Some(&square),
        "Escape left mesh mode first"
    );
    assert!(
        canvas
            .frame()
            .iter()
            .any(|p| matches!(p, Primitive::Rect { .. }))
    );

    // Record mode holds the pose too, and only names itself for now.
    canvas.wb().set_mode(session, Mode::Record).unwrap();
    assert!(!canvas.replica().scene().lock().view().motion_running());
    assert_eq!(canvas.replica().scene().lock().content(), Content::Model);
    canvas.wb().set_mode(session, Mode::Mesh).unwrap();
    assert_eq!(canvas.replica().mode(), Mode::Mesh);
    canvas.wb().set_mode(session, Mode::Arrange).unwrap();
    assert!(canvas.replica().scene().lock().view().motion_running());
}

#[test]
fn undo_and_redo_called_directly_during_a_vertex_drag_only_cancel_it() {
    let mut canvas = Canvas::new();
    let square = canvas.square.clone();
    canvas.enter(&square);
    let session = canvas.session;
    let before = canvas.history();
    canvas.press(PointerEvent::primary(V2));
    canvas.drag(V2 + Vec2::new(10.0, 0.0));
    canvas.up(V2 + Vec2::new(10.0, 0.0));
    let committed = canvas.positions();

    for redo in [false, true] {
        canvas.press(PointerEvent::primary(V2 + Vec2::new(10.0, 0.0)));
        canvas.drag(V2 + Vec2::new(20.0, -5.0));
        assert_eq!(canvas.replica().gesture(), GestureKind::Moving);
        if redo {
            canvas.wb().redo(session).unwrap();
        } else {
            canvas.wb().undo(session).unwrap();
        }
        assert_eq!(canvas.replica().gesture(), GestureKind::Idle);
        assert_eq!(canvas.positions(), committed, "the drag is dropped");
        assert!(canvas.mesh().can_undo(), "the draft's step stays");
        canvas.up(V2 + Vec2::new(20.0, -5.0));
        assert_eq!(canvas.positions(), committed);
    }

    canvas.wb().undo(session).unwrap();
    assert!(!canvas.mesh().can_undo(), "then it steps the draft");
    assert_ne!(canvas.positions(), committed);
    assert_eq!(
        canvas.history(),
        before,
        "the session's history is untouched"
    );
}

#[test]
fn the_move_tool_selects_and_drags_vertices_as_one_step_of_the_draft() {
    let mut canvas = Canvas::new();
    let square = canvas.square.clone();
    canvas.enter(&square);
    let before = canvas.history();

    // A press on a vertex selects it; a drag moves it.
    canvas.press(PointerEvent::primary(V2));
    assert_eq!(canvas.mesh().selection(), &[2]);
    assert_eq!(canvas.replica().gesture(), GestureKind::Pressing);
    assert_eq!(canvas.bench.workbench.cursor(canvas.session), Cursor::Move);
    canvas.drag(V2 + Vec2::new(5.0, 0.0));
    canvas.drag(V2 + Vec2::new(10.0, -4.0));
    assert_eq!(canvas.replica().gesture(), GestureKind::Moving);
    assert!(close2(canvas.position(2), Vec2::new(42.0, 36.0)));
    canvas.up(V2 + Vec2::new(10.0, -4.0));
    assert!(canvas.mesh().dirty());
    assert!(canvas.mesh().can_undo());

    // Shift adds to the selection; a drag moves all of it.
    canvas.shift_click(V1);
    assert_eq!(canvas.mesh().selection(), &[2, 1]);
    let start = canvas.positions();
    canvas.press(PointerEvent::primary(V1));
    canvas.drag(V1 + Vec2::new(0.0, 6.0));
    canvas.up(V1 + Vec2::new(0.0, 6.0));
    let moved = canvas.positions();
    assert!(close2(moved[1], start[1] - Vec2::new(0.0, 6.0)));
    assert!(close2(moved[2], start[2] - Vec2::new(0.0, 6.0)));
    assert_eq!(moved[0], start[0]);

    // Each drag was one step: one undo puts both vertices back.
    assert!(canvas.key(Key::Char('z'), Modifiers::COMMAND));
    assert_eq!(canvas.positions(), start);
    assert!(canvas.key(Key::Char('z'), Modifiers::COMMAND));
    assert!(!canvas.mesh().dirty());
    assert!(!canvas.replica().can_undo());
    assert!(canvas.key(
        Key::Char('Z'),
        Modifiers {
            shift: true,
            ..Modifiers::COMMAND
        }
    ));
    assert!(close2(canvas.position(2), Vec2::new(42.0, 36.0)));
    assert_eq!(
        canvas.history(),
        before,
        "the session's history is untouched"
    );

    // Shift on a selected vertex takes it out; a press on nothing clears.
    canvas.shift_click(V3);
    canvas.shift_click(V3);
    assert_eq!(canvas.mesh().selection(), &[2, 1]);
    canvas.shift_click(EMPTY);
    assert_eq!(canvas.mesh().selection(), &[2, 1], "Shift keeps it");
    canvas.click(EMPTY);
    assert!(canvas.mesh().selection().is_empty());
    assert_eq!(canvas.history(), before);
}

#[test]
fn add_connect_delete_select_all_and_nudge() {
    let mut canvas = Canvas::new();
    let square = canvas.square.clone();
    canvas.enter(&square);
    let before = canvas.history();

    // Add: a click on empty canvas adds a selected vertex there.
    canvas.replica_mut().set_mesh_tool(MeshTool::Add);
    assert_eq!(
        canvas.bench.workbench.cursor(canvas.session),
        Cursor::Crosshair
    );
    canvas.click(Vec2::new(410.0, 305.0));
    let mesh = canvas.mesh();
    assert_eq!(mesh.vertex_count(), 5);
    assert_eq!(mesh.selection(), &[4]);
    assert_eq!(mesh.selected_vertex(), Some((4, Vec2::new(10.0, -5.0))));
    assert_eq!(mesh.triangle_count(), 4);
    assert!(canvas.key(Key::Char('z'), Modifiers::COMMAND));
    assert_eq!(canvas.mesh().vertex_count(), 4);
    assert!(
        canvas.mesh().selection().is_empty(),
        "a vertex undone leaves the selection"
    );

    // Connect: two vertices in turn toggle the edge between them. The
    // part's own edges start pinned.
    canvas.replica_mut().set_mesh_tool(MeshTool::Connect);
    let pinned = |canvas: &Canvas| {
        canvas
            .replica()
            .scene()
            .lock()
            .mesh()
            .unwrap()
            .constraints
            .clone()
    };
    assert!(pinned(&canvas).contains(&[0, 2]));
    canvas.click(V0);
    canvas.click(V2);
    assert!(!pinned(&canvas).contains(&[0, 2]), "disconnected");
    assert_eq!(canvas.mesh().selection(), &[2]);
    canvas.click(V0);
    assert!(
        pinned(&canvas).contains(&[0, 2]),
        "connected again from the last vertex"
    );
    canvas.click(V1);
    canvas.click(V3);
    assert_eq!(
        canvas.mesh().error(),
        Some("constraint edges may not cross")
    );
    assert!(!pinned(&canvas).contains(&[1, 3]));

    // Select all, then nudge by 1 and, with Shift, by 10.
    canvas.replica_mut().set_mesh_tool(MeshTool::Move);
    assert!(canvas.key(Key::Char('a'), Modifiers::COMMAND));
    assert_eq!(canvas.mesh().selection(), &[0, 1, 2, 3]);
    let start = canvas.positions();
    assert!(canvas.key(Key::Left, Modifiers::NONE));
    assert!(canvas.key(Key::Up, Modifiers::SHIFT));
    let nudged = canvas.positions();
    for (a, b) in start.iter().zip(&nudged) {
        assert!(close2(*b, *a + Vec2::new(-1.0, 10.0)));
    }
    assert!(canvas.key(Key::Char('z'), Modifiers::COMMAND));
    for (a, b) in start.iter().zip(canvas.positions()) {
        assert!(
            close2(b, *a + Vec2::new(-1.0, 0.0)),
            "each nudge is one step"
        );
    }

    // The single selected vertex's position, read and set.
    canvas.click(EMPTY);
    canvas.click(V0 + Vec2::new(-1.0, 0.0));
    let (index, at) = canvas.mesh().selected_vertex().unwrap();
    assert_eq!((index, at), (0, Vec2::new(-33.0, -32.0)));
    assert!(
        canvas
            .replica_mut()
            .set_vertex_position(0, Vec2::new(-40.0, -45.0))
    );
    assert_eq!(
        canvas.mesh().selected_vertex(),
        Some((0, Vec2::new(-40.0, -45.0)))
    );
    assert!(
        !canvas
            .replica_mut()
            .set_vertex_position(0, Vec2::new(31.0, -32.0)),
        "onto vertex 1"
    );
    assert_eq!(
        canvas.mesh().error(),
        Some("a vertex cannot land on another vertex")
    );
    assert!(canvas.mesh().selection().len() == 1);

    // Delete keeps at least three vertices.
    assert!(canvas.mesh().can_delete());
    assert!(canvas.key(Key::Delete, Modifiers::NONE));
    assert_eq!(canvas.mesh().vertex_count(), 3);
    assert!(canvas.mesh().selection().is_empty());
    assert!(
        !canvas.key(Key::Backspace, Modifiers::NONE),
        "nothing selected"
    );
    canvas.click(Vec2::new(432.0 - 1.0, 332.0));
    assert_eq!(canvas.mesh().selection().len(), 1);
    assert!(!canvas.mesh().can_delete());
    assert!(canvas.key(Key::Backspace, Modifiers::NONE));
    assert_eq!(canvas.mesh().vertex_count(), 3, "refused");
    assert_eq!(
        canvas.mesh().selection().len(),
        1,
        "as the disabled button leaves it"
    );
    assert_eq!(canvas.history(), before);
}

#[test]
fn a_cancelled_drag_restores_the_draft() {
    let mut canvas = Canvas::new();
    let square = canvas.square.clone();
    canvas.enter(&square);
    let start = canvas.positions();
    let session = canvas.session;
    let cancels: [&dyn Fn(&mut Canvas); 4] = [
        &|c| assert!(c.key(Key::Escape, Modifiers::NONE)),
        &|c| assert!(c.key(Key::Char('z'), Modifiers::COMMAND)),
        &|c| {
            let session = c.session;
            c.wb().viewport_cancel(session).unwrap();
        },
        &|c| {
            c.replica_mut().set_mesh_tool(MeshTool::Add);
        },
    ];
    for cancel in cancels {
        canvas.replica_mut().set_mesh_tool(MeshTool::Move);
        canvas.press(PointerEvent::primary(V2));
        canvas.drag(V2 + Vec2::new(20.0, 0.0));
        assert_ne!(canvas.positions(), start);
        cancel(&mut canvas);
        assert_eq!(canvas.replica().gesture(), GestureKind::Idle);
        assert_eq!(canvas.positions(), start);
        assert!(!canvas.mesh().dirty() && !canvas.mesh().can_undo());
        assert_eq!(
            canvas.replica().mode(),
            Mode::Mesh,
            "Escape only ended the drag"
        );
    }
    // A mode change cancels too.
    canvas.press(PointerEvent::primary(V2));
    canvas.drag(V2 + Vec2::new(20.0, 0.0));
    canvas.wb().set_mode(session, Mode::Arrange).unwrap();
    assert_eq!(
        canvas.replica().mode(),
        Mode::Arrange,
        "a clean draft closes at once"
    );
    assert!(canvas.bench.workbench.prompts().next().is_none());
}

#[test]
fn applying_is_one_session_step_and_cancelling_changes_nothing() {
    let mut canvas = Canvas::new();
    let square = canvas.square.clone();
    let session = canvas.session;
    let original = canvas.model_verts(&square);

    canvas.enter(&square);
    canvas.press(PointerEvent::primary(V2));
    canvas.drag(V2 + Vec2::new(8.0, 0.0));
    canvas.up(V2 + Vec2::new(8.0, 0.0));
    let before = canvas.history();
    canvas.wb().cancel_mesh(session).unwrap();
    assert_eq!(canvas.replica().mode(), Mode::Arrange);
    assert_eq!(canvas.history(), before);
    assert_eq!(canvas.model_verts(&square), original);

    canvas.enter(&square);
    canvas.press(PointerEvent::primary(V2));
    canvas.drag(V2 + Vec2::new(8.0, 0.0));
    canvas.up(V2 + Vec2::new(8.0, 0.0));
    canvas.replica_mut().set_mesh_tool(MeshTool::Add);
    canvas.click(Vec2::new(390.0, 300.0));
    let drafted = canvas.positions();
    canvas.wb().apply_mesh(session).unwrap();
    let (rev, undo, _) = canvas.history();
    assert_eq!(
        (rev, undo),
        (before.0 + 1, before.1 + 1),
        "one edit, one step"
    );
    assert_eq!(canvas.replica().mode(), Mode::Arrange);
    assert_eq!(
        canvas.last_notice(),
        "Mesh applied. Existing shape keys were refitted."
    );
    let applied: Vec<Vec2> = canvas
        .model_verts(&square)
        .chunks(2)
        .map(|p| Vec2::new(p[0], p[1]))
        .collect();
    assert_eq!(applied, drafted);
    let mesh = canvas
        .replica()
        .model()
        .node(&square)
        .unwrap()
        .mesh()
        .unwrap()
        .clone();
    let triangles = match mesh.indices {
        ClmIndices::U16(i) => i.len(),
        ClmIndices::U32(i) => i.len(),
    } / 3;
    assert!(triangles >= 3);
    assert!(canvas.replica().emptied_slots().is_empty());

    canvas.wb().undo(session).unwrap();
    assert_eq!(
        canvas.model_verts(&square),
        original,
        "the session undoes it as one"
    );

    // A draft with no changes just closes.
    canvas.enter(&square);
    let before = canvas.history();
    canvas.wb().apply_mesh(session).unwrap();
    assert_eq!(canvas.replica().mode(), Mode::Arrange);
    assert_eq!(canvas.history(), before);
}

#[test]
fn a_mesh_over_no_artwork_is_not_applied() {
    let mut canvas = Canvas::new();
    let square = canvas.square.clone();
    let session = canvas.session;
    canvas.enter(&square);
    // Drag the whole square off the art.
    assert!(canvas.key(Key::Char('a'), Modifiers::COMMAND));
    for _ in 0..12 {
        canvas.key(Key::Right, Modifiers::SHIFT);
    }
    let refused = canvas.wb().apply_mesh(session).unwrap_err();
    assert_eq!(
        refused.message,
        "The mesh does not cover any artwork. Add vertices over the image before applying."
    );
    assert_eq!(canvas.mesh().error(), Some(refused.message.as_str()));
    assert_eq!(canvas.replica().mode(), Mode::Mesh);
}

#[test]
fn an_edit_elsewhere_makes_the_draft_stale_until_it_is_reloaded() {
    let mut canvas = Canvas::new();
    let square = canvas.square.clone();
    let session = canvas.session;
    canvas.enter(&square);
    canvas.press(PointerEvent::primary(V2));
    canvas.drag(V2 + Vec2::new(8.0, 0.0));
    canvas.up(V2 + Vec2::new(8.0, 0.0));
    let drafted = canvas.positions();

    canvas.agent_edit();
    assert!(canvas.mesh().stale());
    assert!(canvas.mesh().dirty(), "the draft is kept");
    let before = canvas.history();
    let refused = canvas.wb().apply_mesh(session).unwrap_err();
    assert_eq!(refused.code, ErrorCode::RevisionConflict);
    assert_eq!(canvas.history(), before);

    // Nothing changes a stale draft: not the tools, keys or its history.
    canvas.press(PointerEvent::primary(V1));
    canvas.drag(V1 + Vec2::new(8.0, 0.0));
    canvas.up(V1 + Vec2::new(8.0, 0.0));
    assert!(canvas.key(Key::Char('a'), Modifiers::COMMAND));
    assert!(canvas.key(Key::Right, Modifiers::NONE));
    assert!(canvas.key(Key::Char('z'), Modifiers::COMMAND));
    assert!(!canvas.replica().can_undo());
    assert_eq!(canvas.positions(), drafted);
    assert_eq!(canvas.history(), before, "nor the session's");
    assert!(
        canvas
            .wb()
            .generate_mesh(session, Generate::default())
            .is_err()
    );

    canvas.wb().reload_mesh(session).unwrap();
    let mesh = canvas.mesh();
    assert!(!mesh.stale() && !mesh.dirty());
    assert_eq!(mesh.rev(), canvas.replica().rev());
    assert_eq!(canvas.positions()[2], Vec2::new(32.0, 32.0));
    assert_eq!(canvas.replica().camera().height, 600.0, "the camera stays");
}

/// Enters mesh mode on Square with one change in the draft.
fn dirty(canvas: &mut Canvas) {
    let square = canvas.square.clone();
    canvas.enter(&square);
    canvas.press(PointerEvent::primary(V2));
    canvas.drag(V2 + Vec2::new(4.0, 0.0));
    canvas.up(V2 + Vec2::new(4.0, 0.0));
}

#[test]
fn the_guard_asks_before_leaving_unapplied_changes() {
    let mut canvas = Canvas::new();
    let session = canvas.session;
    let square = canvas.square.clone();

    // Keep editing: nothing happens.
    dirty(&mut canvas);
    assert!(canvas.key(Key::Escape, Modifiers::NONE));
    let (id, kind) = canvas.the_prompt();
    assert_eq!(
        kind,
        PromptKind::MeshDraft {
            session,
            title: canvas.replica().title().to_owned(),
            action: Guarded::Mode {
                session,
                mode: Mode::Arrange
            },
        }
    );
    assert_eq!(
        canvas.wb().answer(id, Answer::Save),
        Err(AnswerError::NotAnAnswer)
    );
    canvas.wb().answer(id, Answer::KeepEditing).unwrap();
    assert_eq!(canvas.replica().mode(), Mode::Mesh);
    assert!(canvas.mesh().dirty());

    // Discard: the draft goes and the mode changes.
    assert!(canvas.key(Key::Char('m'), Modifiers::NONE));
    let (id, _) = canvas.the_prompt();
    let before = canvas.history();
    canvas.wb().answer(id, Answer::Discard).unwrap();
    assert_eq!(canvas.replica().mode(), Mode::Arrange);
    assert_eq!(canvas.history(), before);

    // Apply and continue: one edit, then the mode changes.
    dirty(&mut canvas);
    canvas.wb().set_mode(session, Mode::Record).unwrap();
    let (id, _) = canvas.the_prompt();
    canvas.wb().answer(id, Answer::Apply).unwrap();
    assert_eq!(canvas.replica().mode(), Mode::Record);
    assert_eq!(canvas.history().0, before.0 + 1);
    assert_eq!(canvas.model_verts(&square)[4], 36.0);
    canvas.wb().set_mode(session, Mode::Arrange).unwrap();

    // A stale draft cannot be applied from the prompt.
    dirty(&mut canvas);
    canvas.agent_edit();
    assert!(
        !canvas
            .wb()
            .guard(Guarded::Mode {
                session,
                mode: Mode::Arrange
            })
            .unwrap()
    );
    let (id, _) = canvas.the_prompt();
    assert_eq!(
        canvas.wb().answer(id, Answer::Apply),
        Err(AnswerError::NotAnAnswer)
    );
    assert_eq!(canvas.the_prompt().0, id, "still asked");
    canvas.wb().answer(id, Answer::Discard).unwrap();
    assert_eq!(canvas.replica().mode(), Mode::Arrange);

    // A clean draft closes without asking.
    canvas.enter(&square);
    let tabs = canvas.bench.workbench.tabs().len();
    canvas.wb().new_tab().unwrap();
    assert_eq!(canvas.replica().mode(), Mode::Arrange);
    assert!(canvas.bench.workbench.prompts().next().is_none());
    assert_eq!(canvas.bench.workbench.tabs().len(), tabs + 1);
}

#[test]
fn a_quit_asks_about_the_draft_before_the_unsaved_changes() {
    let mut canvas = Canvas::new();
    let session = canvas.session;
    let title = canvas.replica().title().to_owned();
    dirty(&mut canvas);

    canvas.wb().quit();
    let (id, kind) = canvas.the_prompt();
    assert_eq!(
        kind,
        PromptKind::MeshDraft {
            session,
            title: title.clone(),
            action: Guarded::Quit(session),
        }
    );
    assert!(!canvas.wb().may_quit());
    canvas.wb().answer(id, Answer::Discard).unwrap();
    assert!(canvas.mesh().dirty(), "the draft stays until the quit goes");
    let (id, kind) = canvas.the_prompt();
    assert_eq!(kind, PromptKind::UnsavedChanges { session, title });
    canvas.wb().answer(id, Answer::Discard).unwrap();
    assert!(canvas.wb().may_quit());

    // Applying, then keeping editing, calls the quit off.
    let mut canvas = Canvas::new();
    dirty(&mut canvas);
    canvas.wb().quit();
    let (id, _) = canvas.the_prompt();
    canvas.wb().answer(id, Answer::Apply).unwrap();
    assert!(canvas.replica().mesh().is_none(), "applied");
    let (id, kind) = canvas.the_prompt();
    assert!(
        matches!(kind, PromptKind::UnsavedChanges { .. }),
        "{kind:?}"
    );
    canvas.wb().answer(id, Answer::KeepEditing).unwrap();
    assert!(!canvas.wb().may_quit());
    assert!(canvas.bench.workbench.prompts().next().is_none());

    // Keeping the draft calls the quit off.
    dirty(&mut canvas);
    canvas.wb().quit();
    let (id, _) = canvas.the_prompt();
    canvas.wb().answer(id, Answer::KeepEditing).unwrap();
    assert!(!canvas.wb().may_quit());
    assert!(canvas.mesh().dirty());
}

/// What a guarded action could change, which asking leaves alone.
fn unasked(canvas: &Canvas) -> (Option<SessionId>, usize, usize, bool) {
    let wb = &canvas.bench.workbench;
    (
        wb.active(),
        wb.tabs().len(),
        wb.jobs().len(),
        wb.replica(canvas.session).is_some(),
    )
}

type Action<'a> = dyn Fn(&mut Workbench) + 'a;

#[test]
fn no_entry_point_drops_a_draft_with_unapplied_changes() {
    let mut canvas = Canvas::new();
    let first = canvas.session;
    let second = canvas.wb().new_session().unwrap();
    canvas.wb().switch_to(first).unwrap();
    let actions: [(&str, &Action<'_>); 8] = [
        ("switch", &|wb| wb.switch_to(second).unwrap()),
        ("close", &|wb| wb.close(first).unwrap()),
        ("new", &|wb| wb.new_tab().unwrap()),
        ("open", &|wb| {
            assert_eq!(
                wb.open_file(Path::new("/models/elsewhere.clm")).unwrap(),
                None
            );
        }),
        ("open recent", &|wb| {
            assert_eq!(
                wb.open_recent_project(Path::new("/models/recent.clp"))
                    .unwrap(),
                None
            );
        }),
        ("save", &|wb| assert_eq!(wb.save(first).unwrap(), None)),
        ("save as", &|wb| {
            assert_eq!(
                wb.save_as(first, Path::new("/models/copy.clp")).unwrap(),
                None
            );
        }),
        ("export model", &|wb| {
            assert_eq!(
                wb.export_clm(first, Path::new("/models/copy.clm")).unwrap(),
                None
            );
        }),
    ];
    for (name, action) in actions {
        dirty(&mut canvas);
        let before = unasked(&canvas);
        action(canvas.wb());
        assert_eq!(unasked(&canvas), before, "{name} waited");
        let (id, kind) = canvas.the_prompt();
        assert!(matches!(kind, PromptKind::MeshDraft { .. }), "{name} asked");
        canvas.wb().answer(id, Answer::KeepEditing).unwrap();
        assert_eq!(canvas.replica().mode(), Mode::Mesh, "{name}");
        assert!(canvas.mesh().dirty(), "{name} kept the draft");
        canvas.wb().cancel_mesh(first).unwrap();
    }
}

#[test]
fn the_guard_runs_each_action_once_it_is_let_through() {
    let mut canvas = Canvas::new();
    let first = canvas.session;

    // Switching tabs.
    let second = canvas.wb().new_session().unwrap();
    canvas.wb().switch_to(first).unwrap();
    dirty(&mut canvas);
    canvas.wb().switch_to(second).unwrap();
    let (id, kind) = canvas.the_prompt();
    assert!(
        matches!(kind, PromptKind::MeshDraft { action: Guarded::SwitchTab(to), .. } if to == second)
    );
    canvas.wb().answer(id, Answer::Discard).unwrap();
    assert_eq!(canvas.bench.workbench.active(), Some(second));
    assert_eq!(canvas.replica().mode(), Mode::Arrange);
    canvas.wb().switch_to(first).unwrap();

    // A new tab.
    dirty(&mut canvas);
    let tabs = canvas.bench.workbench.tabs().len();
    canvas.wb().new_tab().unwrap();
    let (id, _) = canvas.the_prompt();
    canvas.wb().answer(id, Answer::Discard).unwrap();
    assert_eq!(canvas.bench.workbench.tabs().len(), tabs + 1);
    canvas.wb().switch_to(first).unwrap();

    // Opening a file starts its job.
    dirty(&mut canvas);
    canvas
        .wb()
        .open_file(Path::new("/models/elsewhere.clm"))
        .unwrap();
    let (id, _) = canvas.the_prompt();
    canvas.wb().answer(id, Answer::Discard).unwrap();
    assert_eq!(canvas.bench.workbench.jobs().len(), 1);
    assert!(
        canvas.bench.workbench.jobs()[0]
            .label
            .starts_with("Opening")
    );
    canvas.bench.settle();

    // Saving: this session has no file, so it asks where.
    dirty(&mut canvas);
    canvas.wb().save(first).unwrap();
    let (id, _) = canvas.the_prompt();
    canvas.wb().answer(id, Answer::Apply).unwrap();
    let (id, kind) = canvas.the_prompt();
    assert!(matches!(kind, PromptKind::SaveLocation { .. }));
    canvas.wb().answer(id, Answer::Cancel).unwrap();

    // Saving as starts its job.
    dirty(&mut canvas);
    canvas
        .wb()
        .save_as(first, Path::new("/models/copy.clp"))
        .unwrap();
    let (id, _) = canvas.the_prompt();
    canvas.wb().answer(id, Answer::Discard).unwrap();
    assert!(canvas.bench.workbench.jobs()[0].label.starts_with("Saving"));
    canvas.bench.settle();

    // Exporting the model starts its job.
    dirty(&mut canvas);
    canvas
        .wb()
        .export_clm(first, Path::new("/models/copy.clm"))
        .unwrap();
    let (id, _) = canvas.the_prompt();
    canvas.wb().answer(id, Answer::Discard).unwrap();
    assert!(
        canvas.bench.workbench.jobs()[0]
            .label
            .starts_with("Exporting")
    );
    canvas.bench.settle();

    // Export comes back to the UI.
    dirty(&mut canvas);
    assert!(!canvas.wb().guard(Guarded::Export).unwrap());
    assert_eq!(canvas.wb().take_resumed(), None);
    let (id, _) = canvas.the_prompt();
    canvas.wb().answer(id, Answer::Discard).unwrap();
    assert_eq!(canvas.wb().take_resumed(), Some(Guarded::Export));

    // Closing, after applying, asks about the unsaved model in turn.
    dirty(&mut canvas);
    canvas.wb().close(first).unwrap();
    let (id, _) = canvas.the_prompt();
    canvas.wb().answer(id, Answer::Apply).unwrap();
    let (id, kind) = canvas.the_prompt();
    assert!(matches!(kind, PromptKind::UnsavedChanges { session, .. } if session == first));
    canvas.wb().answer(id, Answer::Discard).unwrap();
    assert!(canvas.bench.workbench.replica(first).is_none(), "closed");
}

/// Every circle the overlay draws, as (centre, radius).
fn dots(frame: &[Primitive]) -> Vec<(Vec2, f32)> {
    frame
        .iter()
        .filter_map(|p| match p {
            Primitive::Circle { center, radius, .. } => Some((*center, *radius)),
            _ => None,
        })
        .collect()
}

#[test]
fn hit_testing_and_the_overlay_place_vertices_alike_at_any_zoom() {
    let mut canvas = Canvas::new();
    let session = canvas.session;
    for node in [canvas.square.clone(), canvas.flipped.clone()] {
        canvas.enter(&node);
        canvas.replica_mut().set_mesh_tool(MeshTool::Add);
        canvas.click(Vec2::new(405.0, 300.0));
        canvas.replica_mut().set_mesh_tool(MeshTool::Move);
        for height in [150.0, 600.0, 2400.0] {
            canvas.pin(height);
            canvas.wb().pointer_leave(session).unwrap();
            let frame = canvas.frame();
            let dots = dots(&frame);
            assert_eq!(dots.len(), 5);
            for (i, &(center, radius)) in dots.iter().enumerate() {
                let selected = i == 4;
                let expected = if selected {
                    SELECTED_RADIUS
                } else {
                    VERTEX_RADIUS
                };
                assert_eq!(radius, expected, "the same size at any zoom");
                {
                    let scene = canvas.replica().scene().lock();
                    let layout = MeshLayout::of(&scene).unwrap();
                    let local = scene.mesh().unwrap().vertices[i];
                    assert_eq!(layout.place(local), center);
                }
                canvas
                    .wb()
                    .pointer_move(session, PointerEvent::primary(center))
                    .unwrap();
                let hovered = canvas.mesh().hovered().unwrap() as usize;
                // The highest index whose circle holds the point wins.
                assert!(hovered >= i, "{hovered} under {i}");
                assert!((dots[hovered].0 - center).length() <= HIT_RADIUS);
                if height < 2400.0 {
                    assert_eq!(hovered, i);
                }
            }
            // Just inside and just outside the hit circle of a corner.
            let corner = dots[0].0;
            canvas
                .wb()
                .pointer_move(
                    session,
                    PointerEvent::primary(corner - Vec2::new(HIT_RADIUS - 0.25, 0.0)),
                )
                .unwrap();
            assert_eq!(canvas.mesh().hovered(), Some(0));
            canvas
                .wb()
                .pointer_move(
                    session,
                    PointerEvent::primary(corner - Vec2::new(HIT_RADIUS + 0.25, 0.0)),
                )
                .unwrap();
            assert_eq!(canvas.mesh().hovered(), None);
            assert!(
                frame.iter().any(
                    |p| matches!(p, Primitive::Line { width, .. } if *width == TRIANGLE_STROKE)
                )
            );
            // A hovered dot grows to the selected size.
            canvas
                .wb()
                .pointer_move(session, PointerEvent::primary(corner))
                .unwrap();
            assert_eq!(dots_of(&canvas)[0].1, SELECTED_RADIUS);
        }
        // The artwork's corners come from the signed texture rectangle.
        canvas.pin(600.0);
        let Primitive::Image { corners, .. } = &canvas.frame()[0] else {
            panic!("the artwork first");
        };
        let (left, right) = (Vec2::new(368.0, 268.0), Vec2::new(432.0, 268.0));
        if node == canvas.flipped {
            assert_eq!(corners[0], right, "the texture's top-left is drawn right");
            assert_eq!(corners[1], left);
        } else {
            assert_eq!(corners[0], left);
            assert_eq!(corners[1], right);
        }
        assert_eq!(corners[2].y, 332.0);
        canvas.wb().cancel_mesh(session).unwrap();
    }

    // The artwork's opacity is the canvas's own, clamped to the slider.
    let square = canvas.square.clone();
    canvas.enter(&square);
    canvas.replica_mut().set_artwork_opacity(0.0);
    assert_eq!(canvas.mesh().opacity(), OPACITY_MIN);
    assert!(
        matches!(canvas.frame()[0], Primitive::Image { opacity, .. } if opacity == OPACITY_MIN)
    );
}

fn dots_of(canvas: &Canvas) -> Vec<(Vec2, f32)> {
    dots(&canvas.frame())
}

#[test]
fn generation_runs_as_a_job_and_is_dropped_if_the_draft_moved_on() {
    let mut canvas = Canvas::new();
    let session = canvas.session;
    let square = canvas.square.clone();
    canvas.enter(&square);
    let before = canvas.history();

    assert_eq!(
        Generate::Grid { cols: 1, rows: 500 }.clamped(),
        Generate::Grid {
            cols: GRID_MIN,
            rows: GRID_MAX
        }
    );
    assert_eq!(
        Generate::Contour {
            spacing: 0,
            margin: 999
        }
        .clamped(),
        Generate::Contour {
            spacing: CONTOUR_SPACING_MIN,
            margin: CONTOUR_MARGIN_MAX
        }
    );

    canvas
        .wb()
        .generate_mesh(session, Generate::Grid { cols: 4, rows: 3 })
        .unwrap();
    assert!(canvas.mesh().generating());
    assert_eq!(canvas.bench.workbench.jobs().len(), 1);
    canvas.bench.settle();
    let mesh = canvas.mesh();
    assert!(!mesh.generating());
    assert_eq!(mesh.vertex_count(), 5 * 4);
    assert!(mesh.dirty());
    assert_eq!(mesh.error(), None);
    assert!(mesh.selection().is_empty());
    let overlay_vertices = canvas
        .replica()
        .scene()
        .lock()
        .mesh()
        .unwrap()
        .vertices
        .len();
    assert_eq!(overlay_vertices, 20);
    // One step of the draft's history.
    assert!(canvas.key(Key::Char('z'), Modifiers::COMMAND));
    assert_eq!(canvas.mesh().vertex_count(), 4);

    canvas
        .wb()
        .generate_mesh(
            session,
            Generate::Contour {
                spacing: 8,
                margin: 4,
            },
        )
        .unwrap();
    canvas.bench.settle();
    let traced = canvas.mesh().vertex_count();
    assert!(traced > 4, "{traced}");
    assert!(canvas.mesh().triangle_count() > 0);

    // A change while the job runs drops its result.
    canvas
        .wb()
        .generate_mesh(session, Generate::Grid { cols: 6, rows: 6 })
        .unwrap();
    assert!(canvas.key(Key::Char('a'), Modifiers::COMMAND));
    assert!(canvas.key(Key::Right, Modifiers::NONE));
    canvas.bench.settle();
    assert_eq!(canvas.mesh().vertex_count(), traced);
    assert_eq!(
        canvas.last_notice(),
        "The generated mesh was dropped because the draft changed while it was made."
    );
    // One runs at a time.
    canvas
        .wb()
        .generate_mesh(session, Generate::Grid { cols: 2, rows: 2 })
        .unwrap();
    assert!(
        canvas
            .wb()
            .generate_mesh(session, Generate::Grid { cols: 6, rows: 6 })
            .is_err()
    );
    canvas.bench.settle();
    assert_eq!(canvas.mesh().vertex_count(), 9);
    assert_eq!(canvas.history(), before);

    // A grid over artwork with nothing opaque says so.
    canvas.wb().cancel_mesh(session).unwrap();
    let blank = canvas.blank.clone();
    canvas.enter(&blank);
    canvas
        .wb()
        .generate_mesh(session, Generate::Grid { cols: 4, rows: 4 })
        .unwrap();
    canvas.bench.settle();
    assert_eq!(
        canvas.mesh().error(),
        Some("the texture is empty above the alpha threshold")
    );
    assert_eq!(canvas.mesh().vertex_count(), 4);
    assert!(
        canvas
            .bench
            .workbench
            .notices()
            .iter()
            .all(|n| n.level != NoticeLevel::Error)
    );
}

fn characters() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/characters"
    ))
}

#[test]
fn lans_largest_part_is_traced_and_applied_as_one_edit() {
    let (host, storage) = granted(characters());
    let mut bench = Bench::over(host, storage);
    // Lan needs its Git LFS object.
    let session = common::open_copy(&mut bench, &characters().join("lan.clm"));
    let replica = bench.workbench.replica_mut(session).unwrap();
    replica.set_viewport(SIZE);
    let model = replica.model();
    let largest = model
        .node_ids()
        .filter_map(|id| {
            let texture = match &model.node(id)?.kind {
                catchlight_core::ModelNodeKind::Part(part) => part.albedo()?,
                _ => return None,
            };
            Some((model.texture(texture)?.data.len(), id.clone()))
        })
        .max()
        .unwrap()
        .1;
    bench
        .workbench
        .select(session, Some(largest.clone()))
        .unwrap();
    bench.workbench.set_mode(session, Mode::Mesh).unwrap();
    let replica = bench.workbench.replica(session).unwrap();
    let before = (replica.rev(), replica.undo_steps());
    let mesh = replica.mesh().unwrap();
    assert_eq!(mesh.node(), &largest);
    assert!(mesh.vertex_count() > 0);
    assert_eq!(replica.scene().lock().content(), Content::Nothing);

    bench
        .workbench
        .generate_mesh(session, Generate::default())
        .unwrap();
    bench.settle();
    let replica = bench.workbench.replica(session).unwrap();
    let mesh = replica.mesh().unwrap();
    assert_eq!(mesh.error(), None);
    assert!(mesh.dirty());

    bench.workbench.apply_mesh(session).unwrap();
    let replica = bench.workbench.replica(session).unwrap();
    assert_eq!(replica.mode(), Mode::Arrange);
    assert_eq!(
        (replica.rev(), replica.undo_steps()),
        (before.0 + 1, before.1 + 1)
    );
    assert!(
        bench
            .workbench
            .notices()
            .last()
            .unwrap()
            .text
            .starts_with("Mesh applied.")
    );
}

/// The mean of `runs` calls, in microseconds.
fn time(runs: u32, mut call: impl FnMut(u32)) -> f64 {
    let started = std::time::Instant::now();
    for run in 0..runs {
        call(run);
    }
    started.elapsed().as_secs_f64() * 1e6 / f64::from(runs)
}

#[test]
#[ignore = "timing measurement; run in release with --nocapture"]
fn a_five_thousand_vertex_mesh_stays_cheap_per_event_and_per_frame() {
    let mut canvas = Canvas::new();
    let session = canvas.session;
    let art = tga(512, 512, |_, _| true);
    let big = part(
        &mut canvas.bench,
        session,
        "Big",
        256.0,
        [0.0, 0.0],
        false,
        Some(art),
    );
    canvas.enter(&big);
    canvas
        .wb()
        .generate_mesh(session, Generate::Grid { cols: 70, rows: 70 })
        .unwrap();
    canvas.bench.settle();
    let vertices = canvas.mesh().vertex_count();
    assert!(vertices >= 5000, "{vertices}");
    canvas.pin(600.0);

    let hover = time(1000, |run| {
        let at = Vec2::new(150.0 + (run % 500) as f32, 50.0 + (run % 400) as f32);
        canvas
            .wb()
            .pointer_move(session, PointerEvent::primary(at))
            .unwrap();
    });
    let mut out = Vec::new();
    let frame = time(200, |_| {
        out.clear();
        canvas.replica().scene().lock().overlay(&mut out);
    });
    let primitives = out.len();
    assert!(canvas.key(Key::Char('a'), Modifiers::COMMAND));
    let select = time(100, |_| {
        canvas.replica_mut().select_all_vertices();
    });
    let corner = {
        let scene = canvas.replica().scene().lock();
        MeshLayout::of(&scene)
            .unwrap()
            .place(scene.mesh().unwrap().vertices[0])
    };
    canvas.press(PointerEvent::primary(corner));
    let drag = time(200, |run| {
        let offset = if run % 2 == 0 { 1.0 } else { 2.0 };
        canvas.drag(corner + Vec2::new(offset, 0.0));
    });
    let release = time(1, |_| canvas.up(corner + Vec2::new(2.0, 0.0)));
    let nudge = time(20, |_| {
        canvas.key(Key::Right, Modifiers::NONE);
    });
    canvas.click(EMPTY);
    let corner = {
        let scene = canvas.replica().scene().lock();
        MeshLayout::of(&scene)
            .unwrap()
            .place(scene.mesh().unwrap().vertices[0])
    };
    canvas.press(PointerEvent::primary(corner));
    let drag_one = time(200, |run| {
        let offset = if run % 2 == 0 { 1.0 } else { 2.0 };
        canvas.drag(corner + Vec2::new(offset, 0.0));
    });
    canvas.up(corner + Vec2::new(2.0, 0.0));
    let undo = time(10, |_| {
        canvas.key(Key::Char('z'), Modifiers::COMMAND);
    });
    eprintln!(
        "{vertices} vertices: hover {hover:.1} us/event, overlay {frame:.1} us/frame \
         ({primitives} primitives), select all {select:.1} us, drag all {drag:.1} us/move, \
         drag one {drag_one:.1} us/move, release {release:.1} us, nudge all {nudge:.1} us, \
         undo {undo:.1} us"
    );
}

#[test]
#[ignore = "timing measurement; run in release with the Lan LFS fixture and --nocapture"]
fn generation_on_lans_largest_part_is_slow_enough_for_a_job() {
    let bytes = std::fs::read(characters().join("lan.clm")).unwrap();
    let model = catchlight_core::Model::from_clm_bytes(&bytes).unwrap();
    let mut parts: Vec<(usize, NodeId)> = model
        .node_ids()
        .filter_map(|id| {
            let texture = match &model.node(id)?.kind {
                catchlight_core::ModelNodeKind::Part(part) => part.albedo()?,
                _ => return None,
            };
            Some((model.texture(texture)?.data.len(), id.clone()))
        })
        .collect();
    parts.sort();
    let (bytes, id) = parts.pop().unwrap();
    let mut draft = None;
    let open = time(5, |_| {
        draft = Some(catchlight_editor_view::PartMeshDraft::new(&model, &id).unwrap());
    });
    let draft = draft.unwrap();
    let generator = draft.draft.generator();
    let contour = time(5, |_| {
        let mesh = generator
            .contour(
                catchlight_editor_workbench::mesh::CONTOUR_SPACING_DEFAULT,
                catchlight_editor_workbench::mesh::CONTOUR_MARGIN_DEFAULT,
            )
            .unwrap();
        mesh.triangulate().unwrap();
    });
    let grid = time(5, |_| {
        let mesh = generator.grid(8, 8).unwrap();
        mesh.triangulate().unwrap();
    });
    let densest = time(2, |_| {
        let mesh = generator.grid(GRID_MAX, GRID_MAX).unwrap();
        mesh.triangulate().unwrap();
    });
    let finish = time(5, |_| {
        draft.draft.finish().unwrap();
    });
    eprintln!(
        "{id} ({bytes} texture bytes, {} vertices): draft {open:.0} us, contour {contour:.0} us, \
         8x8 grid {grid:.0} us, 128x128 grid {densest:.0} us, finish {finish:.0} us",
        draft.draft.working().vertex_count()
    );
}

#[test]
fn the_mesh_view_shows_only_in_mesh_mode_as_the_workspace_says() {
    let mut canvas = Canvas::new();
    let square = canvas.square.clone();
    canvas.select(&square);
    assert!(canvas.replica().mesh_view().is_none());
    assert!(!canvas.workspace().mesh_tools);
    canvas.enter(&square);
    let workspace = canvas.workspace();
    assert!(workspace.mesh_tools && workspace.editing_bar);
    assert_eq!(workspace.side, SidePanel::MeshInspector);
    assert!(!workspace.canvas_chrome);
    let chrome = canvas.bench.workbench.canvas_chrome();
    assert!(chrome.tools.is_none() && chrome.scene_label.is_none());
    assert!(canvas.replica().record_dock().is_none());

    // Mesh mode's own key is in the shortcuts.
    canvas
        .wb()
        .window_action(WindowAction::ShowShortcuts)
        .unwrap();
    let prompt = canvas.bench.workbench.prompts().next().unwrap().clone();
    let help = canvas.bench.workbench.prompt_wording(&prompt).help;
    let all = help
        .iter()
        .find(|row| row.label == "Select every mesh vertex")
        .unwrap();
    assert_eq!(all.keys[0].text(true), "⌘ A");
    assert!(help.iter().any(|row| row.label == "Edit mesh on artwork"));
}

#[test]
fn a_clean_draft_shows_done_and_how_to_select() {
    let mut canvas = Canvas::new();
    let square = canvas.square.clone();
    canvas.enter(&square);
    let view = canvas.view();

    let bar = &view.bar;
    assert_eq!((bar.title, bar.node.as_str()), ("Edit mesh", "Square"));
    assert_eq!(bar.detail, "Original artwork · texture stays fixed");
    assert_eq!(bar.state, "Mesh draft");
    assert!(bar.cancel.enabled);
    assert_eq!((bar.apply.label, bar.apply.enabled), ("Done", true));

    let labels: Vec<_> = view
        .tools
        .tools
        .iter()
        .map(|t| (t.label, t.icon, t.pressed, t.enabled))
        .collect();
    assert_eq!(
        labels,
        [
            ("Move vertices", "select", true, true),
            ("Add vertex", "plus", false, true),
            ("Connect vertices", "link", false, true),
        ]
    );
    assert!(!view.tools.delete.enabled, "nothing selected");
    assert_eq!(view.tools.delete.shortcut.unwrap().text(true), "⌫");

    assert_eq!(view.canvas.subcaption, "Texture space · image stays fixed");
    let opacity = &view.canvas.opacity;
    assert_eq!(
        (opacity.value, opacity.min, opacity.max, opacity.step),
        (1.0, 0.1, 1.0, 0.05)
    );

    let inspector = &view.inspector;
    assert_eq!(
        (inspector.heading.as_str(), inspector.subtitle),
        ("Square", "Editing base mesh")
    );
    assert_eq!(
        (inspector.vertices.value, inspector.triangles.value),
        (4, 2)
    );
    assert_eq!(
        (inspector.vertices.label, inspector.triangles.label),
        ("vertices", "triangles")
    );
    assert!(inspector.stale.is_none() && inspector.error.is_none());
    assert_eq!(
        inspector.selection,
        SelectionView::Hint("Click a vertex to select it. Shift-click to select several.".into())
    );
    assert_eq!(inspector.draft_state, "No mesh changes");
    let generate = &inspector.generate;
    assert!(generate.enabled && generate.button.enabled);
    assert_eq!(generate.button.label, "Generate draft");
    assert_eq!(generate.method, GenerateMethod::Contour);
    assert_eq!(generate.methods[1].1, "Regular grid");
    let fields: Vec<_> = generate
        .fields
        .iter()
        .map(|(label, field, number)| (*label, *field, number.value, number.unit))
        .collect();
    assert_eq!(
        fields,
        [
            ("Spacing", GenerateField::Spacing, 32.0, Some("px")),
            ("Margin", GenerateField::Margin, 4.0, Some("px")),
        ]
    );
}

#[test]
fn a_dirty_draft_shows_apply_the_selection_and_the_connect_tool() {
    let mut canvas = Canvas::new();
    dirty(&mut canvas);
    let view = canvas.view();
    assert_eq!(view.bar.state, "Draft modified");
    assert_eq!(
        (view.bar.apply.label, view.bar.apply.enabled),
        ("Apply mesh", true)
    );
    assert_eq!(view.inspector.draft_state, "Unsaved mesh changes");
    assert!(view.tools.delete.enabled);
    let SelectionView::One {
        title,
        index,
        position,
        ..
    } = &view.inspector.selection
    else {
        panic!("one vertex");
    };
    assert_eq!((title.as_str(), *index), ("Vertex 3", 2));
    assert_eq!(
        (position[0].shown.as_str(), position[1].value),
        ("36", 32.0)
    );
    assert!(position[0].enabled);

    // A field commits one axis; a number already shown commits nothing.
    assert!(canvas.replica_mut().commit_vertex_position(1, "40"));
    assert_eq!(canvas.position(2), Vec2::new(36.0, 40.0));
    assert!(!canvas.replica_mut().commit_vertex_position(1, "40"));
    assert!(!canvas.replica_mut().commit_vertex_position(0, "east"));

    canvas.shift_click(V1);
    assert_eq!(
        canvas.view().inspector.selection,
        SelectionView::Hint("2 vertices selected".into())
    );
    assert!(
        !canvas.view().tools.delete.enabled,
        "two of four would leave fewer than three"
    );

    assert!(canvas.replica_mut().set_mesh_tool(MeshTool::Connect));
    let view = canvas.view();
    assert!(view.tools.tools[2].pressed && !view.tools.tools[0].pressed);
    assert_eq!(
        view.canvas.subcaption,
        "Solid edges are pinned · select two vertices to toggle"
    );

    // An error shows until a change succeeds.
    canvas.click(V1);
    assert!(
        !canvas
            .replica_mut()
            .set_vertex_position(1, Vec2::new(-32.0, -32.0))
    );
    assert_eq!(
        canvas.view().inspector.error.as_deref(),
        Some("a vertex cannot land on another vertex")
    );
}

#[test]
fn a_stale_draft_disables_everything_but_cancel_and_reload() {
    let mut canvas = Canvas::new();
    let session = canvas.session;
    dirty(&mut canvas);
    let session_rev = canvas.replica().rev();
    assert!(canvas.wb().reload_mesh(session).is_err(), "not stale");
    canvas.agent_edit();
    let view = canvas.view();
    let card = view.inspector.stale.as_ref().unwrap();
    assert_eq!(
        (card.title, card.reload),
        ("The model changed", "Reload mesh")
    );
    assert!(view.bar.cancel.enabled);
    assert!(!view.bar.apply.enabled, "a stale draft with changes");
    assert!(view.tools.tools.iter().all(|t| !t.enabled));
    assert!(!view.tools.delete.enabled);
    assert!(!view.inspector.generate.enabled && !view.inspector.generate.button.enabled);
    let SelectionView::One { position, .. } = &view.inspector.selection else {
        panic!("one vertex");
    };
    assert!(!position[0].enabled);

    // The actions refuse what the view disables.
    assert!(!canvas.replica_mut().set_mesh_tool(MeshTool::Add));
    assert_eq!(canvas.mesh().tool(), MeshTool::Move);
    assert!(
        !canvas
            .replica_mut()
            .set_generate_method(GenerateMethod::Grid)
    );
    assert!(
        !canvas
            .replica_mut()
            .commit_generate_field(GenerateField::Spacing, "8")
    );
    assert!(canvas.wb().generate_draft(session).is_err());
    assert!(!canvas.replica_mut().delete_selected_vertices());
    assert!(canvas.wb().apply_mesh(session).is_err());

    canvas.wb().reload_mesh(session).unwrap();
    let view = canvas.view();
    assert!(view.inspector.stale.is_none());
    assert_eq!(
        (view.bar.apply.label, view.bar.apply.enabled),
        ("Done", true)
    );
    assert!(canvas.replica().rev() > session_rev);
}

#[test]
fn the_generate_form_holds_its_fields_and_the_job_disables_it() {
    let mut canvas = Canvas::new();
    let session = canvas.session;
    let square = canvas.square.clone();
    canvas.enter(&square);

    // Whole numbers within the web's limits.
    let replica = canvas.replica_mut();
    assert!(replica.commit_generate_field(GenerateField::Spacing, "8"));
    assert!(!replica.commit_generate_field(GenerateField::Spacing, "0"));
    assert!(!replica.commit_generate_field(GenerateField::Margin, "129"));
    assert!(replica.commit_generate_field(GenerateField::Margin, "0"));
    assert!(replica.set_generate_method(GenerateMethod::Grid));
    assert!(!replica.commit_generate_field(GenerateField::Columns, "1"));
    assert!(!replica.commit_generate_field(GenerateField::Columns, "2.5"));
    assert!(replica.commit_generate_field(GenerateField::Columns, "4"));
    assert!(replica.commit_generate_field(GenerateField::Rows, "3"));
    let generate = canvas.view().inspector.generate;
    let fields: Vec<_> = generate
        .fields
        .iter()
        .map(|(label, field, number)| (*label, *field, number.prefix, number.value))
        .collect();
    assert_eq!(
        fields,
        [
            ("Grid", GenerateField::Columns, Some("C"), 4.0),
            ("Grid", GenerateField::Rows, Some("R"), 3.0),
        ]
    );

    canvas.wb().generate_draft(session).unwrap();
    let generate = canvas.view().inspector.generate;
    assert_eq!(generate.button.label, "Generating…");
    assert!(!generate.enabled && !generate.button.enabled);
    assert!(generate.fields.iter().all(|(_, _, number)| !number.enabled));
    assert!(
        !canvas
            .replica_mut()
            .commit_generate_field(GenerateField::Rows, "5")
    );
    assert!(canvas.wb().generate_draft(session).is_err());
    canvas.bench.settle();
    let view = canvas.view();
    assert_eq!(view.inspector.generate.button.label, "Generate draft");
    assert!(view.inspector.generate.enabled);
    assert_eq!(view.inspector.vertices.value, 5 * 4);

    // The contour fields were kept while the grid was shown.
    assert!(
        canvas
            .replica_mut()
            .set_generate_method(GenerateMethod::Contour)
    );
    let values: Vec<_> = canvas
        .view()
        .inspector
        .generate
        .fields
        .iter()
        .map(|(_, _, number)| number.value)
        .collect();
    assert_eq!(values, [8.0, 0.0]);
    canvas.wb().generate_draft(session).unwrap();
    canvas.bench.settle();
    assert!(canvas.view().inspector.vertices.value > 4);
}
