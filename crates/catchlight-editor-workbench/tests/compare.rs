//! What the viewport shows: Live by default, a version held still, and
//! Compare's two sides with their layouts, links, labels and the top bar's
//! Compare button and menu that start and change one.

#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

mod common;

use std::time::Duration;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{
    ClipData, ClipKeyframe, ClipLane, Command, LaneInterpolation, ParamId, SessionId,
};
use catchlight_editor_workbench::room::pose::PoseInput;
use catchlight_editor_workbench::room::view::{
    CompareLayout, Link, NOT_FLIPPING, SAME_SIDES, STOP_COMPARING, Side, ViewMode, Which,
};
use catchlight_editor_workbench::{
    Button, JobKind, Key, KeyEvent, Modifiers, PixelRect, PointerEvent, Replica, WheelEvent,
    WheelUnit, Workbench,
};

use common::{Bench, add_group, add_param, gated, root};

const V1: Side = Side::Version(1);
const V2: Side = Side::Version(2);

/// The review room on a model with v1 (a head), v2 (and a hat), and one
/// live edit since (a scarf). The model has a param, `Angle`, and a clip,
/// `wave`, that sweeps it.
fn rounds() -> (Bench, SessionId, ParamId) {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    bench.workbench.set_manual_mode(false).unwrap();
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let angle = add_param(wb, session);
    wb.send(Command::ClipSet {
        session,
        clip: ClipData {
            name: "wave".into(),
            timestep: 0.1,
            length: 30,
            lead_in: None,
            lead_out: None,
            lanes: vec![ClipLane {
                param: Some(angle.clone()),
                control: None,
                expression: None,
                viseme: None,
                interpolation: LaneInterpolation::Linear,
                keyframes: vec![
                    ClipKeyframe {
                        frame: 0,
                        value: -1.0,
                    },
                    ClipKeyframe {
                        frame: 29,
                        value: 1.0,
                    },
                ],
            }],
        },
    })
    .unwrap();
    let top = root(wb, session);
    wb.send(add_group(session, top.clone(), "Head")).unwrap();
    save(&mut bench, session, "round 1");
    let wb = &mut bench.workbench;
    wb.send(add_group(session, top.clone(), "Hat")).unwrap();
    save(&mut bench, session, "round 2");
    let wb = &mut bench.workbench;
    wb.send(add_group(session, top, "Scarf")).unwrap();
    (bench, session, angle)
}

fn save(bench: &mut Bench, session: SessionId, label: &str) {
    bench.workbench.save_version(session, label).unwrap();
    bench.settle();
}

fn names(wb: &Workbench, session: SessionId, which: Which) -> Vec<String> {
    let model = wb.side_replica(session, which).unwrap().model();
    let mut names: Vec<String> = model
        .node_ids()
        .map(|id| model.node(id).unwrap().properties.name.to_string())
        .filter(|name| name != "Root")
        .collect();
    names.sort();
    names
}

fn compare(bench: &mut Bench, session: SessionId, a: Side, b: Side, layout: CompareLayout) {
    bench.workbench.compare(session, a, b, layout).unwrap();
    bench.settle();
}

fn press(wb: &mut Workbench, session: SessionId, x: f32, y: f32) {
    wb.pointer_down(
        session,
        PointerEvent {
            position: Vec2::new(x, y),
            button: Button::Primary,
            modifiers: Modifiers::default(),
        },
    )
    .unwrap();
}

fn drag_to(wb: &mut Workbench, session: SessionId, x: f32, y: f32) {
    let event = PointerEvent {
        position: Vec2::new(x, y),
        button: Button::Primary,
        modifiers: Modifiers::default(),
    };
    wb.pointer_move(session, event).unwrap();
    wb.pointer_up(session, event).unwrap();
}

fn wheel(wb: &mut Workbench, session: SessionId, x: f32, y: f32) {
    wb.wheel(
        session,
        WheelEvent {
            position: Vec2::new(x, y),
            delta_y: -100.0,
            unit: WheelUnit::Pixels,
        },
    )
    .unwrap();
}

fn camera(wb: &Workbench, session: SessionId, which: Which) -> [f32; 3] {
    let camera = wb.side_replica(session, which).unwrap().camera();
    [camera.center[0], camera.center[1], camera.height]
}

fn posed(wb: &Workbench, session: SessionId, which: Which, param: &ParamId) -> Option<f32> {
    let replica = wb.side_replica(session, which).unwrap();
    replica.scene().lock().view().param_value(param)
}

#[test]
fn the_view_starts_live_and_holds_or_compares_on_request() {
    let (mut bench, session, _) = rounds();
    let wb = &mut bench.workbench;
    assert_eq!(wb.view_mode(session), Some(ViewMode::Live));
    let button = wb.toolbar().compare.unwrap();
    assert_eq!(button.label, "Compare");
    assert!(button.enabled && !button.active);

    wb.set_view_mode(session, ViewMode::Version).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    assert_eq!(wb.view_mode(session), Some(ViewMode::Version));
    assert_eq!(
        wb.viewing(session).unwrap().version.version,
        2,
        "the newest version is held"
    );
    let held = wb.viewing(session).unwrap().session;

    // Compare from a held version sets it against Live, keeping its session.
    wb.set_view_mode(session, ViewMode::Compare).unwrap();
    assert_eq!(wb.view_mode(session), Some(ViewMode::Compare));
    assert_eq!(wb.comparing(session), Some((V2, Side::Live)));
    assert_eq!(
        wb.side_replica(session, Which::A).unwrap().session(),
        held,
        "no second open"
    );
    let button = wb.toolbar().compare.unwrap();
    assert!(button.active);
    assert_eq!(button.label, "Compare · v2 | Live");

    // Version from a compare holds its version.
    wb.set_view_mode(session, ViewMode::Version).unwrap();
    assert_eq!(wb.viewing(session).unwrap().session, held);
    assert!(wb.comparing(session).is_none());

    wb.set_view_mode(session, ViewMode::Live).unwrap();
    assert_eq!(wb.view_mode(session), Some(ViewMode::Live));
    assert!(wb.viewing(session).is_none());

    wb.set_manual_mode(true).unwrap();
    assert!(
        wb.compare_button(session).is_none(),
        "manual mode edits Live"
    );
    wb.set_manual_mode(false).unwrap();

    let empty = wb.new_session().unwrap();
    let button = wb.compare_button(empty).unwrap();
    assert!(!button.enabled && wb.compare_menu(empty).is_none());
    assert!(wb.set_view_mode(empty, ViewMode::Compare).is_err());
}

#[test]
fn compare_s_menu_offers_the_default_sides_and_starts_from_any_choice() {
    let (mut bench, session, _) = rounds();
    let wb = &mut bench.workbench;
    let menu = wb.compare_menu(session).unwrap();
    assert!(!menu.on && menu.stop.is_none());
    assert_eq!(
        menu.sides.each_ref().map(|s| s.label.as_str()),
        ["v2", "Live · v2 + 1 edit"],
        "the sides a compare would start with"
    );
    assert_eq!(
        menu.sides[0]
            .choices
            .iter()
            .map(|c| c.side)
            .collect::<Vec<_>>(),
        [Side::Live, V2, V1]
    );
    assert!(menu.layouts[0].active && menu.can_swap);
    assert!(
        wb.comparing(session).is_none(),
        "opening the menu starts none"
    );

    // Choosing a side while off starts the compare with it.
    wb.choose_compare_side(session, Which::A, V1).unwrap();
    assert_eq!(wb.comparing(session), Some((V1, Side::Live)));
    let menu = wb.compare_menu(session).unwrap();
    assert!(menu.on);
    assert_eq!(menu.stop, Some(STOP_COMPARING));
    assert!(
        menu.sides[0]
            .choices
            .iter()
            .any(|c| c.side == V1 && c.selected)
    );

    wb.choose_compare_layout(session, CompareLayout::Wipe)
        .unwrap();
    assert!(wb.compare_menu(session).unwrap().layouts[1].active);
    wb.swap_compare_sides(session).unwrap();
    assert_eq!(wb.comparing(session), Some((Side::Live, V1)));
    wb.set_link(session, Link::Pose, false).unwrap();
    assert!(!wb.compare_menu(session).unwrap().links[1].on);

    wb.back_to_current(session).unwrap();
    assert!(wb.comparing(session).is_none());
    // A layout or a swap chosen while off starts the compare too.
    wb.choose_compare_layout(session, CompareLayout::Flip)
        .unwrap();
    assert_eq!(wb.comparing(session), Some((V2, Side::Live)));
    assert_eq!(
        wb.compare_view(session).unwrap().layout,
        CompareLayout::Flip
    );
    wb.back_to_current(session).unwrap();
    wb.swap_compare_sides(session).unwrap();
    assert_eq!(wb.comparing(session), Some((Side::Live, V2)));
}

#[test]
fn compare_defaults_to_the_last_round_against_live_or_the_two_newest() {
    let (mut bench, session, _) = rounds();
    let wb = &mut bench.workbench;
    assert_eq!(wb.compare_default(session), Some((V2, Side::Live)));
    assert_eq!(wb.side_label(session, Side::Live), "Live · v2 + 1 edit");

    save(&mut bench, session, "round 3");
    let wb = &mut bench.workbench;
    assert_eq!(wb.side_label(session, Side::Live), "Live · v3");
    assert_eq!(
        wb.compare_default(session),
        Some((V2, Side::Version(3))),
        "Live is v3, so v2 against v3"
    );

    let top = root(wb, session);
    wb.send(add_group(session, top.clone(), "Gloves")).unwrap();
    wb.send(add_group(session, top, "Boots")).unwrap();
    assert_eq!(wb.side_label(session, Side::Live), "Live · v3 + 2 edits");
    wb.undo(session).unwrap();
    assert_eq!(wb.side_label(session, Side::Live), "Live · v3 + 1 edit");

    wb.set_view_mode(session, ViewMode::Compare).unwrap();
    assert_eq!(wb.comparing(session), Some((Side::Version(3), Side::Live)));
}

#[test]
fn live_can_be_either_side_but_not_both() {
    let (mut bench, session, _) = rounds();
    compare(
        &mut bench,
        session,
        Side::Live,
        V1,
        CompareLayout::SideBySide,
    );
    let wb = &mut bench.workbench;
    assert_eq!(
        wb.side_replica(session, Which::A).unwrap().session(),
        session
    );
    assert_eq!(names(wb, session, Which::B), ["Head"]);
    assert!(wb.side_replica(session, Which::B).unwrap().read_only());
    let view = wb.compare_view(session).unwrap();
    assert_eq!(
        view.labels
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>(),
        ["A · Live · v2 + 1 edit", "B · v1"]
    );

    compare(
        &mut bench,
        session,
        V1,
        Side::Live,
        CompareLayout::SideBySide,
    );
    let wb = &mut bench.workbench;
    assert_eq!(names(wb, session, Which::A), ["Head"]);
    assert_eq!(
        wb.side_replica(session, Which::B).unwrap().session(),
        session
    );

    let refused = wb.compare(session, Side::Live, Side::Live, CompareLayout::Wipe);
    assert_eq!(refused.unwrap_err().message, SAME_SIDES);
    assert!(
        wb.compare(session, Side::Version(9), Side::Live, CompareLayout::Wipe)
            .is_err()
    );
}

#[test]
fn each_layout_places_the_sides_in_the_viewport() {
    let (mut bench, session, _) = rounds();
    bench.workbench.place_viewport([1000, 600], 1.0);
    compare(&mut bench, session, V1, V2, CompareLayout::SideBySide);
    let wb = &mut bench.workbench;
    assert_eq!(names(wb, session, Which::A), ["Head"]);
    assert_eq!(names(wb, session, Which::B), ["Hat", "Head"]);

    let panes = wb.viewport_panes();
    assert_eq!(panes.panes.len(), 2);
    assert_eq!(panes.panes[0].frame, PixelRect::new(0, 0, 499, 600));
    assert_eq!(panes.panes[1].frame, PixelRect::new(501, 0, 499, 600));
    assert!(panes.panes.iter().all(|p| p.shows == p.frame));
    assert!(panes.link.is_some());
    for which in [Which::A, Which::B] {
        let scene = wb
            .side_replica(session, which)
            .unwrap()
            .scene()
            .lock()
            .viewport();
        assert_eq!(scene, [499, 600], "each side is told its pane");
    }

    wb.set_compare_layout(session, CompareLayout::Wipe).unwrap();
    wb.set_wipe(session, 0.25).unwrap();
    let panes = wb.viewport_panes();
    assert!(
        panes
            .panes
            .iter()
            .all(|p| p.frame == PixelRect::new(0, 0, 1000, 600))
    );
    assert_eq!(panes.panes[0].shows, PixelRect::new(0, 0, 250, 600));
    assert_eq!(panes.panes[1].shows, PixelRect::new(250, 0, 750, 600));
    let view = wb.compare_view(session).unwrap();
    let divider = view.divider.unwrap();
    assert!(divider.draggable && (divider.x - 250.0).abs() < 1e-3);
    assert!(view.labels[1].at_right, "B is labelled at its right edge");

    wb.set_compare_layout(session, CompareLayout::Flip).unwrap();
    let panes = wb.viewport_panes();
    assert_eq!(panes.panes[0].shows, PixelRect::new(0, 0, 1000, 600));
    assert!(panes.panes[1].shows.is_empty(), "B waits, still advancing");
    assert!(wb.compare_view(session).unwrap().divider.is_none());

    wb.set_view_mode(session, ViewMode::Live).unwrap();
    let panes = wb.viewport_panes();
    assert_eq!(panes.panes.len(), 1);
    assert_eq!(
        wb.replica(session).unwrap().scene().lock().viewport(),
        [1000, 600],
        "Live takes the whole viewport back"
    );
}

#[test]
fn a_flip_shows_one_side_and_turns_on_f_or_its_button() {
    let (mut bench, session, _) = rounds();
    bench.workbench.place_viewport([800, 600], 1.0);
    compare(&mut bench, session, V1, V2, CompareLayout::Flip);
    let wb = &mut bench.workbench;
    let view = wb.compare_view(session).unwrap();
    let flip = view.flip.unwrap();
    assert_eq!((flip.shows, flip.label.as_str()), (Which::A, "Show B"));
    assert_eq!(
        view.labels
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>(),
        ["A · v1"]
    );
    assert_eq!(
        view.labels[0].flip.as_deref(),
        Some("Show B (F)"),
        "the label is the viewport's flip button"
    );

    assert!(
        wb.key_down(session, KeyEvent::plain(Key::Char('f')))
            .unwrap()
    );
    let view = wb.compare_view(session).unwrap();
    assert_eq!(view.flip.unwrap().shows, Which::B);
    assert_eq!(view.labels[0].text, "B · v2");
    assert_eq!(view.labels[0].flip.as_deref(), Some("Show A (F)"));
    let panes = wb.viewport_panes();
    assert!(panes.panes[0].shows.is_empty() && !panes.panes[1].shows.is_empty());
    assert_eq!(
        wb.shown(session).unwrap().session(),
        wb.side_replica(session, Which::B).unwrap().session(),
        "the panels follow the side on show"
    );

    assert_eq!(wb.flip(session).unwrap(), Which::A);

    wb.set_compare_layout(session, CompareLayout::SideBySide)
        .unwrap();
    assert_eq!(wb.flip(session).unwrap_err().message, NOT_FLIPPING);
    assert!(
        wb.compare_view(session)
            .unwrap()
            .labels
            .iter()
            .all(|label| label.flip.is_none()),
        "side by side, a label is a label"
    );
    assert!(
        wb.key_down(session, KeyEvent::plain(Key::Char('f')))
            .unwrap(),
        "F fits outside a flip"
    );
    assert_eq!(
        wb.compare_view(session).unwrap().layout,
        CompareLayout::SideBySide
    );
}

#[test]
fn the_camera_moves_both_sides_while_linked() {
    let (mut bench, session, _) = rounds();
    bench.workbench.place_viewport([1000, 600], 1.0);
    compare(
        &mut bench,
        session,
        V1,
        Side::Live,
        CompareLayout::SideBySide,
    );
    let wb = &mut bench.workbench;
    assert_eq!(camera(wb, session, Which::A), camera(wb, session, Which::B));

    let before = camera(wb, session, Which::A);
    wheel(wb, session, 200.0, 300.0);
    let zoomed = camera(wb, session, Which::A);
    assert_ne!(zoomed, before);
    assert_eq!(camera(wb, session, Which::B), zoomed, "B follows A's zoom");

    // A drag on B's pane pans both.
    press(wb, session, 800.0, 300.0);
    drag_to(wb, session, 760.0, 280.0);
    let panned = camera(wb, session, Which::B);
    assert_ne!(panned, zoomed);
    assert_eq!(camera(wb, session, Which::A), panned, "A follows B's pan");

    wb.set_link(session, Link::Camera, false).unwrap();
    wheel(wb, session, 200.0, 300.0);
    assert_ne!(camera(wb, session, Which::A), panned);
    assert_eq!(camera(wb, session, Which::B), panned, "unlinked, B stays");

    wb.set_link(session, Link::Camera, true).unwrap();
    assert_eq!(
        camera(wb, session, Which::A),
        panned,
        "linking again gives A the camera of B, last pressed"
    );
}

#[test]
fn the_pose_reaches_both_sides_while_linked() {
    let (mut bench, session, angle) = rounds();
    compare(&mut bench, session, V1, Side::Live, CompareLayout::Wipe);
    let wb = &mut bench.workbench;
    let input = PoseInput::Param(angle.clone());
    wb.pose(session, &input, Some(0.5)).unwrap();
    assert_eq!(posed(wb, session, Which::A, &angle), Some(0.5));
    assert_eq!(posed(wb, session, Which::B, &angle), Some(0.5));
    let control = PoseInput::Control("head_yaw".into());
    wb.pose(session, &control, Some(0.3)).unwrap();
    for which in [Which::A, Which::B] {
        let inputs = wb.side_replica(session, which).unwrap().inputs();
        assert_eq!(inputs.controls.get("head_yaw"), Some(&0.3));
    }

    // Live was on show, so Live, B here, has the panels.
    wb.set_link(session, Link::Pose, false).unwrap();
    wb.pose(session, &input, Some(-0.5)).unwrap();
    assert_eq!(posed(wb, session, Which::B, &angle), Some(-0.5));
    assert_eq!(
        posed(wb, session, Which::A, &angle),
        Some(0.5),
        "unlinked, only the side in focus"
    );

    wb.set_link(session, Link::Pose, true).unwrap();
    assert_eq!(
        posed(wb, session, Which::A, &angle),
        Some(-0.5),
        "linking again gives A the pose in focus"
    );

    wb.reset_shown_pose(session);
    for which in [Which::A, Which::B] {
        assert_eq!(posed(wb, session, which, &angle), Some(0.0));
        let inputs = wb.side_replica(session, which).unwrap().inputs();
        assert!(inputs.controls.is_empty());
    }
}

/// What the render thread does each frame: every side advanced to the same
/// time, holding the compare's link.
fn advance(wb: &Workbench, ms: u64) {
    let panes = wb.viewport_panes();
    let _step = panes.link.as_ref().map(|link| link.hold());
    for pane in &panes.panes {
        pane.scene.lock().advance(Duration::from_millis(ms));
    }
}

fn clip_time(wb: &Workbench, session: SessionId, which: Which) -> Option<f32> {
    let replica = wb.side_replica(session, which).unwrap();
    let playing = replica.scene().lock().view().playing()?;
    Some(playing.time)
}

#[test]
fn a_clip_plays_on_both_sides_at_one_time_while_linked() {
    let (mut bench, session, angle) = rounds();
    bench.workbench.place_viewport([800, 600], 1.0);
    compare(&mut bench, session, V1, Side::Live, CompareLayout::Flip);
    let wb = &mut bench.workbench;
    advance(wb, 0);
    assert!(wb.toggle_clip(session, "wave"));
    for frame in 1..=30 {
        advance(wb, frame * 16);
    }
    let a = clip_time(wb, session, Which::A).unwrap();
    assert!(a > 0.4, "the clip moved on: {a}");
    assert_eq!(
        clip_time(wb, session, Which::B),
        Some(a),
        "B, hidden, keeps time"
    );
    assert_eq!(
        posed(wb, session, Which::A, &angle),
        posed(wb, session, Which::B, &angle),
        "the same moment on both versions"
    );

    // The timeline's hook: one step on both sides.
    wb.in_step(session, Replica::stop).unwrap();
    assert!(
        clip_time(wb, session, Which::A).is_none() && clip_time(wb, session, Which::B).is_none()
    );

    wb.set_link(session, Link::Time, false).unwrap();
    assert!(wb.toggle_clip(session, "wave"));
    assert!(clip_time(wb, session, Which::B).is_some());
    assert!(
        clip_time(wb, session, Which::A).is_none(),
        "unlinked, only Live, on show, plays"
    );
}

#[test]
fn a_held_version_compares_from_the_menu_against_live() {
    let (mut bench, session, _) = rounds();
    let wb = &mut bench.workbench;
    wb.compare_from_strip(session, V2, V1).unwrap();
    assert_eq!(wb.comparing(session), Some((V1, V2)), "older first");
    let menu = wb.versions_view(session, 0).unwrap();
    assert!(
        !menu.current.selected && menu.rows.iter().all(|r| !r.selected),
        "nothing alone is on show"
    );

    wb.compare_from_strip(session, Side::Live, V1).unwrap();
    assert_eq!(wb.comparing(session), Some((V1, Side::Live)));

    wb.hold(session, 2).unwrap();
    assert_eq!(
        wb.jobs()
            .iter()
            .filter(|job| job.kind == JobKind::OpenVersion)
            .count(),
        2,
        "one open per version, even as the destination changes"
    );
    bench.settle();
    let wb = &mut bench.workbench;
    let banner = wb.versions_view(session, 0).unwrap().banner.unwrap();
    assert_eq!(banner.back, "Back to Live");
    let menu = wb.compare_menu(session).unwrap();
    assert_eq!(
        menu.sides.each_ref().map(|s| s.label.as_str()),
        ["v2", "Live · v2 + 1 edit"],
        "the held version against Live"
    );
    let held = wb.viewing(session).unwrap().session;
    wb.choose_compare_side(session, Which::B, V1).unwrap();
    assert_eq!(wb.comparing(session), Some((V2, V1)));
    assert_eq!(wb.side_replica(session, Which::A).unwrap().session(), held);
    assert!(wb.viewing(session).is_none());
}

#[test]
fn versions_still_opening_follow_a_swap() {
    let (mut bench, session, _) = rounds();
    let wb = &mut bench.workbench;
    wb.compare(session, V1, V2, CompareLayout::SideBySide)
        .unwrap();
    wb.set_compare_side(session, Which::A, V2).unwrap();
    bench.settle();
    assert_eq!(names(&bench.workbench, session, Which::A), ["Hat", "Head"]);
    assert_eq!(names(&bench.workbench, session, Which::B), ["Head"]);
}

#[test]
fn a_side_takes_another_version_and_the_other_sides_swaps() {
    let (mut bench, session, _) = rounds();
    compare(&mut bench, session, V1, V2, CompareLayout::SideBySide);
    let wb = &mut bench.workbench;
    let view = wb.compare_view(session).unwrap();
    assert_eq!(
        view.sides[0]
            .choices
            .iter()
            .map(|c| (c.side, c.selected))
            .collect::<Vec<_>>(),
        [(Side::Live, false), (V2, false), (V1, true)]
    );
    wb.set_compare_side(session, Which::A, V2).unwrap();
    assert_eq!(wb.comparing(session), Some((V2, V1)), "swapped");
    assert_eq!(names(wb, session, Which::A), ["Hat", "Head"]);

    wb.set_compare_side(session, Which::B, Side::Live).unwrap();
    assert_eq!(wb.comparing(session), Some((V2, Side::Live)));
    assert_eq!(
        wb.side_replica(session, Which::B).unwrap().session(),
        session
    );
}

#[test]
fn a_press_on_a_side_takes_the_part_painted_there() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lan.clm");
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan.clm"),
        &file,
    )
    .unwrap();
    let (host, storage) = common::granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.set_manual_mode(false).unwrap();
    let session = common::open_copy(&mut bench, &file);
    save(&mut bench, session, "round 1");
    save(&mut bench, session, "round 2");
    bench.workbench.place_viewport([1000, 600], 1.0);
    compare(&mut bench, session, V1, V2, CompareLayout::Wipe);
    let wb = &mut bench.workbench;
    let side = wb.side_replica(session, Which::B).unwrap();
    side.scene().lock().view_mut().tick(0.0);
    // The model stands in the middle; the divider halves it.
    let (at, painted) = (0..150)
        .flat_map(|y| (252..300).map(move |x| Vec2::new(x as f32 * 2.0, y as f32 * 4.0)))
        .find_map(|at| {
            let world = side.world_at(at);
            let mut scene = side.scene().lock();
            let painted = scene.view_mut().parts_at(world).into_iter().next()?;
            let meshed = scene.view().pick_node(world)?;
            (painted != meshed).then_some((at, painted))
        })
        .expect("somewhere a mesh reaches past its paint");
    press(wb, session, at.x, at.y);
    drag_to(wb, session, at.x, at.y);
    let b = wb.side_replica(session, Which::B).unwrap().session();
    assert_eq!(wb.shown(session).unwrap().session(), b);
    assert_eq!(wb.shown(session).unwrap().selection(), Some(&painted));
}

#[test]
fn a_press_picks_its_side_and_the_wipe_divider_drags() {
    let (mut bench, session, _) = rounds();
    bench.workbench.place_viewport([1000, 600], 1.0);
    compare(&mut bench, session, V1, V2, CompareLayout::Wipe);
    let wb = &mut bench.workbench;
    press(wb, session, 503.0, 300.0);
    drag_to(wb, session, 700.0, 300.0);
    let view = wb.compare_view(session).unwrap();
    assert!((view.divider.unwrap().x - 700.0).abs() < 1e-3);
    assert_eq!(wb.viewport_panes().panes[0].shows.width, 700);

    let b = wb.side_replica(session, Which::B).unwrap().session();
    press(wb, session, 900.0, 300.0);
    drag_to(wb, session, 900.0, 300.0);
    assert_eq!(wb.shown(session).unwrap().session(), b, "the panels show B");
    let rev = wb.replica(session).unwrap().rev();
    press(wb, session, 100.0, 300.0);
    drag_to(wb, session, 150.0, 300.0);
    assert_eq!(
        wb.replica(session).unwrap().rev(),
        rev,
        "looking never edits"
    );
}

/// A drawing `width` by `height`, grey.
fn drawing(width: u32, height: u32) -> Vec<u8> {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(width, height, image::Rgba([90, 90, 90, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    png.into_inner()
}

#[test]
fn compare_shows_the_brief_s_drawing_beside_the_rest_pose() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = common::granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.set_manual_mode(false).unwrap();
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let top = root(wb, session);
    wb.send(add_group(session, top, "Head")).unwrap();
    wb.save_as(session, &dir.path().join("hero.clp")).unwrap();
    bench.settle();
    bench.workbench.place_viewport([800, 600], 1.0);
    save(&mut bench, session, "round 1");

    let wb = &mut bench.workbench;
    assert_eq!(
        wb.compare_with_drawing(session, None).unwrap_err().message,
        catchlight_editor_workbench::room::drawing::NO_DRAWING
    );
    wb.set_view_mode(session, ViewMode::Compare).unwrap();
    bench.settle();
    let sides = bench.workbench.compare_view(session).unwrap().sides;
    assert!(
        sides[1].choices.iter().all(|c| c.side != Side::Drawing),
        "no drawing, no choice of it"
    );

    let mut attachments = catchlight_editor_server::Attachments::none();
    attachments.insert("drawing", drawing(400, 300));
    let (reply, _) = bench.host.handle_with(
        catchlight_editor_protocol::Request::new(
            9200,
            Command::CharacterJobCreate {
                session,
                file_name: Some("hero.png".into()),
            },
        ),
        attachments,
    );
    common::body(reply);
    bench.settle();

    let wb = &mut bench.workbench;
    wb.compare_with_drawing(session, Some(1)).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    assert_eq!(wb.comparing(session), Some((V1, Side::Drawing)));
    assert_eq!(
        wb.toolbar().compare.unwrap().label,
        "Compare · v1 | Drawing"
    );
    let menu = wb.compare_menu(session).unwrap();
    assert!(
        menu.sides[1]
            .choices
            .iter()
            .any(|c| c.side == Side::Drawing)
    );
    assert!(
        menu.sides[0]
            .choices
            .iter()
            .all(|c| c.side != Side::Drawing),
        "the drawing is only ever B"
    );
    assert!(!menu.can_swap);
    assert!(wb.swap_compare_sides(session).is_err());
    let view = wb.compare_view(session).unwrap();
    assert_eq!(view.layout, CompareLayout::SideBySide);
    assert_eq!(view.sides[1].label, "Drawing");
    assert!(view.sides[1].ready);
    assert!(
        view.sides[0]
            .choices
            .iter()
            .any(|c| c.side == Side::Drawing),
        "the drawing is a side to choose"
    );
    let drawn = wb.side_replica(session, Which::B).unwrap();
    assert_eq!(drawn.model().node_count(), 2, "the root and the drawing");
    let pane = drawn.scene().lock().viewport();
    let [_, _, height] = camera(wb, session, Which::B);
    assert!(
        (height - pane[1] as f32).abs() < 1e-3,
        "one drawing pixel to a pixel: {height} over a pane {pane:?}"
    );
    assert_eq!(
        camera(wb, session, Which::A),
        camera(wb, session, Which::B),
        "the camera is linked"
    );
    assert_ne!(
        wb.shown(session).map(Replica::title),
        Some("Drawing"),
        "the panels show the rest pose, never the drawing"
    );

    // Wipe and flip hold it too.
    wb.set_compare_layout(session, CompareLayout::Flip).unwrap();
    assert_eq!(wb.flip(session).unwrap(), Which::B);
    wb.set_compare_layout(session, CompareLayout::Wipe).unwrap();
    assert_eq!(wb.viewport_panes().panes.len(), 2);
}
