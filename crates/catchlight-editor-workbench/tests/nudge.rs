//! Nudge: the person drags the art into shape on a paused frame or a pose,
//! held as scratch that a comment carries and the model never takes.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

mod common;

use std::path::Path;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{
    CameraKey, ClipKeyframe, ClipLane, Command, LaneInterpolation, NodeId, Request, ResponseBody,
    ReviewAuthor, ReviewNudge, SessionId,
};
use catchlight_editor_server::Attachments;
use catchlight_editor_workbench::panels::review::Reviewer;
use catchlight_editor_workbench::room::clips::{ClipCamera, ClipRef};
use catchlight_editor_workbench::room::nudge::NudgeTool;
use catchlight_editor_workbench::room::{Instrument, LookTool};
use catchlight_editor_workbench::{Key, KeyEvent, PointerEvent, Workbench, camera};

use common::{Bench, body, granted};

/// Lan, copied to edit, with the review room around her and Nudge chosen.
fn lan() -> (Bench, SessionId, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lan.clm");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan.clm"),
        &file,
    )
    .unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.set_manual_mode(false).unwrap();
    let session = common::open_copy(&mut bench, &file);
    bench.workbench.set_reviewer(Some(Reviewer {
        id: "u1".into(),
        name: "Ana".into(),
    }));
    let replica = bench.workbench.replica_mut(session).unwrap();
    replica.set_viewport([800, 600]);
    replica.fit_view();
    bench.workbench.choose_look_tool(LookTool::Nudge);
    (bench, session, dir)
}

/// An agent's three-second head turn, held paused at `at` seconds.
fn paused_at(bench: &mut Bench, session: SessionId, at: f32) -> u64 {
    paused_with(bench, session, at, Vec::new())
}

/// [`paused_at`], the clip looking through `camera`.
fn paused_with(bench: &mut Bench, session: SessionId, at: f32, camera: Vec<CameraKey>) -> u64 {
    let lanes = vec![ClipLane {
        param: None,
        control: Some("head_yaw".into()),
        expression: None,
        viseme: None,
        interpolation: LaneInterpolation::Linear,
        keyframes: [(0, 0.0), (45, 1.0), (135, -1.0), (180, 0.0)]
            .into_iter()
            .map(|(frame, value)| ClipKeyframe { frame, value })
            .collect(),
    }];
    let clip = match body(bench.agent(Command::ReviewClipPut {
        session,
        clip: None,
        title: "Head sweep".into(),
        timestep: 1.0 / 60.0,
        length: 181,
        lanes,
        camera,
        author: ReviewAuthor::Agent {
            id: "claude:s1".into(),
            name: "Claude".into(),
        },
        version: None,
        note: None,
        key: None,
        no_sound: false,
    })) {
        ResponseBody::ReviewClipPut { clip, .. } => clip,
        other => panic!("{other:?}"),
    };
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();
    wb.seek_clip(session, at).unwrap();
    clip
}

/// Where on the viewport the model's middle is drawn, and the part there.
fn middle(wb: &Workbench, session: SessionId) -> (Vec2, NodeId) {
    let scene = wb.shown(session).unwrap().scene().clone();
    let mut held = scene.lock();
    let bounds = held.view().bounds().unwrap();
    let centre = (bounds.min + bounds.max) * 0.5;
    let part = held.view_mut().parts_at(centre).remove(0);
    (
        camera::screen_at(held.camera(), held.logical_size(), centre),
        part,
    )
}

/// `node`'s vertices as the frame draws them, in world units.
fn vertices(wb: &Workbench, session: SessionId, node: &NodeId) -> Vec<Vec2> {
    let scene = wb.shown(session).unwrap().scene().clone();
    let held = scene.lock();
    held.view().node_vertices(node).unwrap()
}

/// Everything the frame draws, as edges in world units.
fn drawn(wb: &Workbench, session: SessionId) -> Vec<f32> {
    let scene = wb.shown(session).unwrap().scene().clone();
    let mut held = scene.lock();
    held.view_mut().mesh_edges()
}

fn drag(wb: &mut Workbench, session: SessionId, from: Vec2, to: Vec2) {
    wb.pointer_down(session, PointerEvent::primary(from))
        .unwrap();
    wb.pointer_move(session, PointerEvent::primary((from + to) * 0.5))
        .unwrap();
    wb.pointer_move(session, PointerEvent::primary(to)).unwrap();
    wb.pointer_up(session, PointerEvent::primary(to)).unwrap();
}

fn nudge(wb: &Workbench, session: SessionId) -> Option<ReviewNudge> {
    wb.shown(session).unwrap().review_nudge()
}

fn close(a: Vec2, b: Vec2) -> bool {
    (a - b).length() < 1e-3 * (1.0 + a.length().max(b.length()))
}

fn clip_camera(wb: &Workbench, session: SessionId) -> ClipCamera {
    wb.clip_timeline(session)
        .unwrap()
        .transport
        .unwrap()
        .camera
        .unwrap()
        .camera
}

#[test]
fn a_nudge_press_on_nothing_leaves_the_view_as_it_was_and_look_still_pans() {
    let (mut bench, session, _dir) = lan();
    let keys = vec![
        CameraKey {
            frame: 0,
            center: [0.0, 800.0],
            height: 1000.0,
        },
        CameraKey {
            frame: 180,
            center: [0.0, 1200.0],
            height: 400.0,
        },
    ];
    paused_with(&mut bench, session, 0.75, keys);
    let wb = &mut bench.workbench;
    let (_, part) = middle(wb, session);
    wb.select(session, Some(part.clone())).unwrap();
    let camera = wb.shown(session).unwrap().scene().lock().camera();
    assert_eq!(clip_camera(wb, session), ClipCamera::Clip);

    let corner = Vec2::new(4.0, 4.0);
    {
        let shown = wb.shown(session).unwrap();
        let world = shown.world_at(corner);
        let drawn = shown.scene().lock().view_mut().parts_at(world);
        assert!(drawn.is_empty(), "{drawn:?}");
    }
    drag(wb, session, corner, corner + Vec2::new(80.0, 60.0));
    assert_eq!(wb.shown(session).unwrap().scene().lock().camera(), camera);
    assert_eq!(clip_camera(wb, session), ClipCamera::Clip);
    assert_eq!(wb.shown(session).unwrap().selection(), Some(&part));
    assert!(nudge(wb, session).is_none());

    // On a paused clip Look's press leaves a spot; on the pose it pans.
    wb.choose_look_tool(LookTool::Look);
    wb.choose_instrument(Instrument::Pose);
    let camera = wb.shown(session).unwrap().scene().lock().camera();
    drag(wb, session, corner, corner + Vec2::new(80.0, 60.0));
    assert_ne!(wb.shown(session).unwrap().scene().lock().camera(), camera);
}

#[test]
fn a_brush_drag_on_a_paused_frame_moves_vertices_in_the_parts_frame_and_commits_nothing() {
    let (mut bench, session, _dir) = lan();
    paused_at(&mut bench, session, 0.75);
    let wb = &mut bench.workbench;
    let rev = wb.replica(session).unwrap().rev();
    let (at, part) = middle(wb, session);
    let before = vertices(wb, session, &part);

    let to = at + Vec2::new(30.0, -20.0);
    drag(wb, session, at, to);
    let world = {
        let shown = wb.shown(session).unwrap();
        shown.world_at(to) - shown.world_at(at)
    };

    let nudge = nudge(wb, session).unwrap();
    assert_eq!(nudge.nodes.len(), 1);
    let nudged = &nudge.nodes[0];
    assert_eq!(nudged.node, part);
    assert_eq!(nudged.offsets.len(), before.len(), "one per vertex");
    assert!(nudged.translate.is_none() && nudged.rotate.is_none() && nudged.scale.is_none());

    // The offsets are in the part's own frame: its world transform carries
    // each to how far the frame now draws that vertex from where it was.
    let after = vertices(wb, session, &part);
    let matrix = {
        let scene = wb.shown(session).unwrap().scene().clone();
        let held = scene.lock();
        held.view().node_world_transform(&part).unwrap()
    };
    let mut most = Vec2::ZERO;
    for ((from, to), offset) in before.iter().zip(&after).zip(&nudged.offsets) {
        let moved = matrix
            .transform_vector3(Vec2::from(*offset).extend(0.0))
            .truncate();
        assert!(close(*to - *from, moved), "{:?} vs {moved:?}", *to - *from);
        if moved.length() > most.length() {
            most = moved;
        }
    }
    assert!(
        most.length() > world.length() * 0.5,
        "the brush's centre follows"
    );
    assert!(most.length() <= world.length() * 1.001);
    assert!(
        most.normalize().dot(world.normalize()) > 0.99,
        "{most:?} {world:?}"
    );
    assert!(
        nudged.offsets.iter().any(|[x, y]| *x == 0.0 && *y == 0.0),
        "vertices beyond the brush stay"
    );

    assert_eq!(
        wb.replica(session).unwrap().rev(),
        rev,
        "the model is unchanged"
    );
    bench.workbench.pump();
    let wb = &bench.workbench;
    assert_eq!(wb.replica(session).unwrap().rev(), rev);
    let bar = wb.room_layout().unwrap().nudge.unwrap();
    assert!(bar.nudged, "{}", bar.status);
    assert!(
        bar.status.starts_with("Nudged 1 part at 0.75 s"),
        "{}",
        bar.status
    );
}

#[test]
fn leaving_the_tool_the_frame_or_the_pose_drops_the_scratch() {
    let (mut bench, session, _dir) = lan();
    paused_at(&mut bench, session, 0.75);
    let wb = &mut bench.workbench;
    let (at, part) = middle(wb, session);
    let plain = drawn(wb, session);
    let away = at + Vec2::new(-25.0, 40.0);

    drag(wb, session, at, away);
    assert_ne!(drawn(wb, session), plain);
    wb.choose_look_tool(LookTool::Look);
    assert!(nudge(wb, session).is_none(), "leaving the tool drops it");
    assert_eq!(drawn(wb, session), plain, "and its scratch with it");

    wb.choose_look_tool(LookTool::Nudge);
    drag(wb, session, at, away);
    assert!(nudge(wb, session).is_some());
    wb.step_clip(session, 1).unwrap();
    wb.pump();
    assert!(nudge(wb, session).is_none(), "another frame drops it");
    wb.step_clip(session, -1).unwrap();
    wb.pump();
    assert_eq!(drawn(wb, session), plain);

    // Escape mid-stroke puts the part back.
    wb.pointer_down(session, PointerEvent::primary(at)).unwrap();
    wb.pointer_move(session, PointerEvent::primary(away))
        .unwrap();
    assert_ne!(drawn(wb, session), plain);
    assert!(wb.key_down(session, KeyEvent::plain(Key::Escape)).unwrap());
    wb.pointer_up(session, PointerEvent::primary(away)).unwrap();
    assert!(nudge(wb, session).is_none());
    assert_eq!(drawn(wb, session), plain);

    // On a pose, Move turns the part whole; posing again drops it.
    wb.release_clip(session).unwrap();
    wb.pump();
    wb.choose_nudge_tool(NudgeTool::Move);
    let posed = drawn(wb, session);
    let (at, _) = middle(wb, session);
    drag(wb, session, at, at + Vec2::new(12.0, 0.0));
    let moved = nudge(wb, session).unwrap();
    assert!(moved.nodes[0].offsets.is_empty() && moved.nodes[0].translate.is_some());
    assert!(
        wb.room_layout()
            .unwrap()
            .nudge
            .unwrap()
            .status
            .contains("on this pose")
    );
    wb.shown_mut(session).unwrap().reset_pose();
    assert!(nudge(wb, session).is_none(), "a new pose drops it");
    assert_eq!(drawn(wb, session), posed);
    assert!(
        vertices(wb, session, &part).len() > 2,
        "the part is still drawn"
    );
}

#[test]
fn a_nudge_rides_on_its_comment_and_shows_again_from_it() {
    let (mut bench, session, _dir) = lan();
    let clip = paused_at(&mut bench, session, 1.5);
    let wb = &mut bench.workbench;
    let rev = wb.replica(session).unwrap().rev();
    let (at, part) = middle(wb, session);
    let plain = drawn(wb, session);
    drag(wb, session, at, at + Vec2::new(0.0, -36.0));
    let made = nudge(wb, session).unwrap();
    let nudged = drawn(wb, session);

    wb.comment_with_nudge(session).unwrap();
    let composer = wb.review_panel(session).unwrap().composer.unwrap();
    let chip = composer.place.unwrap();
    assert!(
        chip.label.starts_with("Head sweep · 1.50 s · nudged "),
        "{}",
        chip.label
    );
    // The nudge says it all; no words are needed.
    assert!(composer.attachments.can_submit(""));
    let thread = wb.submit_comment(session, "").unwrap();
    assert!(nudge(wb, session).is_none(), "the thread holds it now");
    assert_eq!(drawn(wb, session), plain);

    let ResponseBody::Review { review } = body(bench.agent(Command::ReviewGet { session })) else {
        panic!("no review");
    };
    let shown = bench.workbench.review_panel(session).unwrap();
    let chip = shown.threads[0].comments[0].place.clone().unwrap();
    assert_eq!(chip.show, Some("Show"), "the person sees their nudge again");
    let comment = &review.threads[0].comments[0];
    assert_eq!(review.threads[0].thread, thread);
    assert_eq!(comment.body, "");
    let place = comment.place.as_ref().unwrap();
    let mut kept = place.nudge.clone().unwrap();
    for node in &mut kept.nodes {
        // The host names the mesh group above each part.
        node.approximate_under = None;
    }
    assert_eq!(kept, made);
    assert_eq!(place.parts, [part]);
    let moment = place.moment.unwrap();
    assert_eq!((moment.clip, moment.from, moment.to), (clip, 1.5, None));
    assert!(place.camera.is_some());
    assert_eq!(comment.rev, rev);

    // "Show" puts it back on its frame, under Nudge.
    let wb = &mut bench.workbench;
    wb.choose_look_tool(LookTool::Look);
    wb.seek_clip(session, 0.2).unwrap();
    wb.show_place(session, thread, comment.comment).unwrap();
    wb.pump();
    assert_eq!(wb.look_tool(), LookTool::Nudge);
    assert_eq!(nudge(wb, session), Some(made));
    assert_eq!(drawn(wb, session), nudged);
    assert_eq!(
        wb.replica(session).unwrap().rev(),
        rev,
        "still nothing committed"
    );

    // Send attaches it beside its frame, in place of the plain frame.
    wb.send_review(session).unwrap();
    bench.settle();
    let ResponseBody::Review { review } = body(bench.agent(Command::ReviewGet { session })) else {
        panic!("no review");
    };
    let images = &review.threads[0].comments[0].images;
    assert_eq!(images.len(), 1);
    let image = images[0].image;
    let (reply, payload) = bench.host.handle_with(
        Request::new(9200, Command::ReviewImageGet { session, image }),
        Attachments::none(),
    );
    body(reply);
    let png = image::load_from_memory(&payload.unwrap().bytes).unwrap();
    assert_eq!(
        (png.width(), png.height()),
        (2 * 768 + 4, 576),
        "the frame, then the nudge beside it"
    );
}
