#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! The params panel: its groups, posing, new params, settings and the
//! sweep.

mod common;

use std::time::Duration;

use catchlight_core::MotionResponse;
use catchlight_editor_protocol::{
    Command, ErrorCode, NodeId, NodeKindArg, ParamId, ResponseBody, SessionId,
};
use catchlight_editor_workbench::panels::params::{
    self, NewParamField, ParamBound, ParamsView, SWEEP_RADIAN,
};
use catchlight_editor_workbench::workspace::Workspace;
use catchlight_editor_workbench::{Mode, POSE_INTERVAL, Workbench};

use common::{Bench, gated, root};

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

/// A motion response named `name` whose output is `output`.
fn driver(wb: &mut Workbench, session: SessionId, name: &str, output: &ParamId) -> NodeId {
    let parent = root(wb, session);
    let node = match wb
        .send(Command::NodeAdd {
            session,
            parent,
            kind: NodeKindArg::MotionResponse,
            name: Some(name.into()),
            node: None,
        })
        .unwrap()
        .body
    {
        ResponseBody::Node { node, .. } => node,
        other => panic!("{other:?}"),
    };
    wb.send(Command::MotionResponseSet {
        session,
        node: node.clone(),
        response: MotionResponse {
            output_param: Some(output.clone()),
            ..MotionResponse::default()
        },
    })
    .unwrap();
    node
}

fn view(wb: &Workbench, session: SessionId) -> ParamsView {
    wb.replica(session).unwrap().params_panel()
}

fn dock(wb: &Workbench, session: SessionId) -> Workspace {
    wb.workspace(session).unwrap()
}

fn names(cards: &[params::ParamCard]) -> Vec<&str> {
    cards.iter().map(|card| card.name.as_str()).collect()
}

#[test]
fn params_fall_in_two_groups_and_a_search_filters_both() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    assert_eq!(view(wb, session).empty, Some(params::NO_PARAMS));
    assert!(dock(wb, session).motion.is_none());

    let head = param(wb, session, "Head turn", -1.0, 1.0);
    param(wb, session, "Blink", 0.0, 1.0);
    let sway = param(wb, session, "Hair sway", -1.0, 1.0);
    let spring = driver(wb, session, "Hair spring", &sway);

    let shown = view(wb, session);
    assert_eq!(names(&shown.posed), ["Head turn", "Blink"]);
    assert_eq!(names(&shown.driven), ["Hair sway"]);
    assert_eq!(
        shown.driven[0].driver,
        Some(params::Driver {
            node: spring.clone(),
            name: "Hair spring".to_owned(),
            title: "Select the motion response “Hair spring”".to_owned(),
        })
    );
    assert_eq!(shown.posed[0].settings_label, "Edit Head turn");
    assert_eq!(shown.posed[0].value_label, "Head turn value");
    assert!(shown.driven[0].held, "motion runs, so it holds the param");
    assert_eq!(
        shown.driven_hint,
        Some("Motion responses move these. Pause motion to pose them by hand.")
    );
    let motion = dock(wb, session).motion.unwrap();
    assert_eq!(
        (motion.label, motion.icon, motion.enabled, motion.active),
        ("Pause motion", "response", true, false)
    );

    let replica = wb.replica_mut(session).unwrap();
    assert!(
        !replica.slide_param(&sway, 0.5),
        "a held param does not pose"
    );
    replica.pause_motion(true);
    let shown = view(wb, session);
    assert!(!shown.driven[0].held);
    assert_eq!(
        shown.driven_hint,
        Some("Motion is paused, so these pose like any param.")
    );
    assert_eq!(dock(wb, session).motion.unwrap().label, "Resume motion");
    assert!(wb.replica_mut(session).unwrap().slide_param(&sway, 0.5));

    // An editing mode holds motion without the person pausing it.
    wb.replica_mut(session).unwrap().pause_motion(false);
    wb.set_mode(session, Mode::Record).unwrap();
    let motion = dock(wb, session).motion.unwrap();
    assert_eq!((motion.label, motion.enabled), ("Motion paused", false));
    assert!(
        !wb.replica(session)
            .unwrap()
            .scene()
            .lock()
            .view()
            .motion_running(),
        "the scene holds them too"
    );
    wb.set_mode(session, Mode::Arrange).unwrap();

    wb.replica_mut(session).unwrap().set_param_search(" HAIR ");
    let shown = view(wb, session);
    assert!(shown.posed.is_empty());
    assert_eq!(names(&shown.driven), ["Hair sway"]);
    wb.replica_mut(session).unwrap().set_param_search("turn");
    let shown = view(wb, session);
    assert_eq!(names(&shown.posed), ["Head turn"]);
    assert!(shown.driven.is_empty() && shown.driven_hint.is_none());
    wb.replica_mut(session).unwrap().set_param_search("zzz");
    assert_eq!(view(wb, session).empty, Some(params::NO_MATCHING_PARAMS));

    wb.select_param_driver(session, &sway).unwrap();
    assert_eq!(wb.replica(session).unwrap().selection(), Some(&spring));
    wb.select_param_driver(session, &head).unwrap();
    assert_eq!(
        wb.replica(session).unwrap().selection(),
        Some(&spring),
        "undriven: nothing"
    );
}

#[test]
fn posing_by_slider_and_number_is_never_an_edit() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let head = param(wb, session, "Head", -30.0, 30.0);
    let rev = wb.replica(session).unwrap().rev();
    assert_eq!(view(wb, session).posed[0].reset_label, "Default");

    let replica = wb.replica_mut(session).unwrap();
    assert!(replica.slide_param(&head, 99.0));
    assert_eq!(
        replica.param_value(&head),
        Some(30.0),
        "clamped to the range"
    );
    assert!(
        !replica.commit_param_value(&head, "45"),
        "outside the range"
    );
    assert!(!replica.commit_param_value(&head, "30"), "unchanged");
    assert!(replica.commit_param_value(&head, "-12.5"));
    let card = view(wb, session).posed[0].clone();
    assert_eq!((card.value, card.shown.as_str()), (-12.5, "-12.5"));
    assert_eq!(card.reset_label, "Reset");
    assert_eq!(
        (card.min_shown.as_str(), card.max_shown.as_str()),
        ("-30", "30")
    );

    let replica = wb.replica_mut(session).unwrap();
    assert!(replica.reset_param(&head));
    assert_eq!(replica.param_value(&head), Some(0.0));
    assert_eq!(replica.rev(), rev);
}

#[test]
fn a_new_param_is_validated_created_and_selected() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let replica = wb.replica_mut(session).unwrap();
    replica.open_new_param();
    let form = view(wb, session).new_param.unwrap();
    assert_eq!(
        (form.form.min, form.form.max, form.form.default),
        (-1.0, 1.0, 0.0)
    );
    assert!(!form.can_create, "a name is needed");
    assert_eq!(form.problem, None);
    assert_eq!(
        wb.create_param(session).unwrap_err().code,
        ErrorCode::BadRequest
    );

    let replica = wb.replica_mut(session).unwrap();
    replica.set_new_param_name("  Mouth open ");
    replica.commit_new_param_number(NewParamField::Default, "5");
    assert_eq!(
        view(wb, session).new_param.unwrap().form.default,
        0.0,
        "outside the range"
    );
    let replica = wb.replica_mut(session).unwrap();
    replica.commit_new_param_number(NewParamField::Min, "2");
    let form = view(wb, session).new_param.unwrap();
    assert_eq!(form.problem, Some("Maximum must be greater than minimum."));
    assert!(!form.can_create);
    assert_eq!(
        wb.create_param(session).unwrap_err().message,
        "Maximum must be greater than minimum."
    );
    let replica = wb.replica_mut(session).unwrap();
    replica.commit_new_param_number(NewParamField::Max, "4");
    let form = view(wb, session).new_param.unwrap();
    assert_eq!(
        form.problem,
        Some("Default must be inside the param’s range.")
    );
    let replica = wb.replica_mut(session).unwrap();
    replica.commit_new_param_number(NewParamField::Default, "3");
    assert!(view(wb, session).new_param.unwrap().can_create);

    let made = wb.create_param(session).unwrap();
    let replica = wb.replica(session).unwrap();
    assert_eq!(replica.selected_param(), Some(&made));
    let shown = view(wb, session);
    assert!(shown.new_param.is_none(), "the form closes");
    let card = &shown.posed[0];
    assert_eq!(card.name, "Mouth open");
    assert_eq!((card.min, card.max, card.value), (2.0, 4.0, 3.0));
    assert!(card.selected);
}

#[test]
fn a_params_settings_rename_range_default_and_delete() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let head = param(wb, session, "Head", -1.0, 1.0);
    wb.replica_mut(session).unwrap().open_param_settings(&head);
    let settings = view(wb, session).settings.unwrap();
    assert_eq!(settings.delete_title, "Delete Head and its 0 binding(s)");
    assert_eq!(
        settings.keys.iter().map(|k| k.position).collect::<Vec<_>>(),
        [0.0, 0.5, 1.0],
        "the ends and the default"
    );
    assert!(settings.keys[1].current);

    let rev = wb.replica(session).unwrap().rev();
    wb.rename_param(session, head.clone(), " Head ").unwrap();
    wb.rename_param(session, head.clone(), "").unwrap();
    wb.commit_param_bound(session, head.clone(), ParamBound::Max, "1")
        .unwrap();
    wb.commit_param_bound(session, head.clone(), ParamBound::Max, "")
        .unwrap();
    assert_eq!(wb.replica(session).unwrap().rev(), rev);

    wb.rename_param(session, head.clone(), " Head turn ")
        .unwrap();
    wb.commit_param_bound(session, head.clone(), ParamBound::Max, "2")
        .unwrap();
    wb.commit_param_bound(session, head.clone(), ParamBound::Default, "1")
        .unwrap();
    wb.commit_param_bound(session, head.clone(), ParamBound::Min, "-2")
        .unwrap();
    assert_eq!(wb.replica(session).unwrap().rev(), rev + 4);
    let settings = view(wb, session).settings.unwrap();
    assert_eq!(settings.card.name, "Head turn");
    assert_eq!(
        (settings.card.min, settings.card.max, settings.default),
        (-2.0, 2.0, 1.0)
    );
    assert_eq!(
        settings.keys.iter().map(|k| k.position).collect::<Vec<_>>(),
        [0.0, 0.75, 1.0]
    );

    wb.delete_param(session, head).unwrap();
    let shown = view(wb, session);
    assert!(shown.settings.is_none());
    assert!(shown.posed.is_empty());
}

fn value(wb: &Workbench, session: SessionId, param: &ParamId) -> f32 {
    wb.replica(session).unwrap().param_value(param).unwrap()
}

/// As the render thread draws a frame: advances the scene to `at` on its
/// own clock and publishes the frame's results. The UI hears them at its
/// next pump.
fn render(wb: &Workbench, session: SessionId, at: Duration) {
    let scene = wb.replica(session).unwrap().scene().clone();
    let mut held = scene.lock();
    let moving = held.advance(at);
    held.set_moving(moving);
    let results = held.frame_results();
    drop(held);
    scene.publish(results);
}

#[test]
fn the_sweep_moves_with_the_render_threads_frames_and_puts_the_param_back() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let head = param(wb, session, "Head", -1.0, 1.0);
    let blink = param(wb, session, "Blink", 0.0, 1.0);
    assert!(!dock(wb, session).sweep.enabled, "no param selected");
    let replica = wb.replica_mut(session).unwrap();
    replica.select_param(Some(head.clone()));
    replica.slide_param(&head, 0.25);
    let rev = replica.rev();
    let sweep = dock(wb, session).sweep;
    assert_eq!((sweep.enabled, sweep.label), (true, "Play sweep"));
    bench.clock.advance(POSE_INTERVAL);
    bench.workbench.pump();

    let wb = &mut bench.workbench;
    wb.replica_mut(session).unwrap().toggle_sweep();
    assert_eq!(dock(wb, session).sweep.label, "Stop sweep");
    assert!(
        value(wb, session, &head).abs() < 1e-6,
        "it starts mid-range"
    );
    bench.clock.advance(POSE_INTERVAL);
    bench.workbench.pump();
    assert_eq!(
        bench.workbench.next_wake(),
        None,
        "the UI thread wakes for no step"
    );

    // The render thread's clock starts anywhere; the sweep starts at its
    // first frame.
    let first = Duration::from_secs(40);
    render(&bench.workbench, session, first);
    let scene = bench.workbench.replica(session).unwrap().scene().clone();
    assert!(scene.lock().moving(), "a sweep keeps frames coming");
    let quarter = first + SWEEP_RADIAN.mul_f64(std::f64::consts::FRAC_PI_2);
    render(&bench.workbench, session, quarter);
    assert!(
        value(&bench.workbench, session, &head).abs() < 1e-6,
        "heard at the next pump"
    );
    let before = bench.workbench.changes();
    bench.workbench.pump();
    assert!(bench.workbench.changes() != before, "the slider moves");
    assert!(
        (value(&bench.workbench, session, &head) - 1.0).abs() < 1e-4,
        "a quarter sweep up"
    );
    let card = view(&bench.workbench, session).posed[0].clone();
    assert!((card.value - 1.0).abs() < 1e-4, "{card:?}");
    render(
        &bench.workbench,
        session,
        quarter + SWEEP_RADIAN.mul_f64(std::f64::consts::PI),
    );
    bench.workbench.pump();
    assert!(
        (value(&bench.workbench, session, &head) + 1.0).abs() < 1e-3,
        "and down"
    );
    let before = bench.workbench.changes();
    render(
        &bench.workbench,
        session,
        quarter + SWEEP_RADIAN.mul_f64(std::f64::consts::PI),
    );
    bench.workbench.pump();
    assert_eq!(
        bench.workbench.changes(),
        before,
        "a frame that moves nothing shown is no notice"
    );

    let wb = &mut bench.workbench;
    wb.replica_mut(session).unwrap().toggle_sweep();
    assert_eq!(value(wb, session, &head), 0.25, "put back");
    assert!(!dock(wb, session).sweep.playing);
    assert_eq!(wb.replica(session).unwrap().rev(), rev, "never an edit");
    render(wb, session, Duration::from_secs(60));
    bench.workbench.pump();
    assert_eq!(value(&bench.workbench, session, &head), 0.25, "and stays");
    assert!(!scene.lock().moving());

    // Selecting another param stops it too.
    let wb = &mut bench.workbench;
    wb.replica_mut(session).unwrap().toggle_sweep();
    wb.replica_mut(session).unwrap().select_param(Some(blink));
    bench.workbench.pump();
    render(&bench.workbench, session, Duration::from_secs(61));
    bench.workbench.pump();
    let wb = &bench.workbench;
    assert_eq!(value(wb, session, &head), 0.25);
    assert!(!dock(wb, session).sweep.playing);
}

#[test]
fn a_param_a_running_response_holds_is_never_swept() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let sway = param(wb, session, "Sway", -1.0, 1.0);
    driver(wb, session, "Spring", &sway);
    let replica = wb.replica_mut(session).unwrap();
    replica.select_param(Some(sway.clone()));
    let sweep = dock(wb, session).sweep;
    assert!(!sweep.enabled);
    assert_eq!(
        sweep.title,
        Some("A motion response moves this param. Pause motion to sweep it.")
    );
    wb.replica_mut(session).unwrap().toggle_sweep();
    assert!(!dock(wb, session).sweep.playing);

    let replica = wb.replica_mut(session).unwrap();
    replica.pause_motion(true);
    replica.toggle_sweep();
    assert!(dock(wb, session).sweep.playing);
    wb.replica_mut(session).unwrap().pause_motion(false);
    bench.workbench.pump();
    assert!(
        !dock(&bench.workbench, session).sweep.playing,
        "motion took it back"
    );
}

#[test]
fn mesh_mode_holds_the_pose_and_only_arrange_sweeps() {
    let (mut bench, session) = bench();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Arm.png");
    std::fs::write(&file, SOLID_PNG).unwrap();
    bench.workbench.import_artwork(session, vec![file]).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let head = param(wb, session, "Head", -1.0, 1.0);
    let replica = wb.replica_mut(session).unwrap();
    replica.select_param(Some(head.clone()));
    replica.toggle_sweep();
    assert!(dock(wb, session).sweep.playing);

    wb.set_mode(session, Mode::Record).unwrap();
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    assert!(!dock(wb, session).sweep.playing, "leaving arrange stops it");
    assert!(!dock(wb, session).sweep.enabled);
    wb.replica_mut(session).unwrap().toggle_sweep();
    assert!(!dock(wb, session).sweep.playing);

    wb.set_mode(session, Mode::Arrange).unwrap();
    wb.set_mode(session, Mode::Mesh).unwrap();
    let shown = view(wb, session);
    assert!(shown.inert);
    assert_eq!(
        shown.held,
        Some("Pose held while editing topology. Apply or cancel your mesh to return.")
    );
    let replica = wb.replica_mut(session).unwrap();
    assert!(!replica.slide_param(&head, 0.5));
    assert!(!replica.commit_param_value(&head, "0.5"));
    wb.replica_mut(session).unwrap().open_new_param();
    wb.replica_mut(session).unwrap().set_new_param_name("Blink");
    assert!(wb.create_param(session).is_err());
}
