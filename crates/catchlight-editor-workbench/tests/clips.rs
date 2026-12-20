//! The clip timeline: the clip list, the transport and exact seeking, spans,
//! the markers comments leave, spots, the frames Send attaches, Show on an
//! agent's comment with Compare, and the round card's verdicts, options and
//! picks.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

mod common;

use std::path::Path;
use std::time::Duration;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{
    Camera, ClipKeyframe, ClipLane, ClipMoment, Command, LaneInterpolation, NodeId, ResponseBody,
    ReviewAuthor, ReviewPlace, ReviewTarget, SessionId, ThreadId, ThreadStatus,
};
use catchlight_editor_server::Attachments;
use catchlight_editor_workbench::panels::review::Reviewer;
use catchlight_editor_workbench::room::clips::{ClipCamera, ClipRef, Looping, MarkerState, Speed};
use catchlight_editor_workbench::room::round::{Verdict, VerdictFrom};
use catchlight_editor_workbench::room::view::{Side, ViewMode, Which};
use catchlight_editor_workbench::room::{Instrument, LookTool};
use catchlight_editor_workbench::workspace::DockPanel;
use catchlight_editor_workbench::{PointerEvent, Workbench, camera};
use catchlight_extension_humanoid::names::{in_sentence, part_label};

use common::{Bench, body, granted};

const CLAUDE: &str = "claude:s1";

/// Some Vulkan drivers crash when one thread makes or drops a device while
/// another uses one; a test whose Send draws frames holds this.
static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    GPU.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn claude() -> ReviewAuthor {
    ReviewAuthor::Agent {
        id: CLAUDE.into(),
        name: "Claude".into(),
    }
}

/// Lan, copied to edit, with the review room around her.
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
    (bench, session, dir)
}

/// The head turns right, left and back over three seconds at 60 Hz.
fn head_turn() -> Vec<ClipLane> {
    vec![ClipLane {
        param: None,
        control: Some("head_yaw".into()),
        expression: None,
        viseme: None,
        interpolation: LaneInterpolation::Linear,
        keyframes: [(0, 0.0), (45, 1.0), (135, -1.0), (180, 0.0)]
            .into_iter()
            .map(|(frame, value)| ClipKeyframe { frame, value })
            .collect(),
    }]
}

/// A one-second tone.
fn tone() -> Vec<u8> {
    let rate = 16_000;
    let samples: Vec<f32> = (0..rate).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
    catchlight_player::write_wav(&samples, rate, 1)
}

/// An agent writes a three-second clip for `version`.
fn put(
    bench: &Bench,
    session: SessionId,
    title: &str,
    version: Option<u64>,
    sound: Option<Vec<u8>>,
    camera: Vec<catchlight_editor_protocol::CameraKey>,
) -> u64 {
    let mut attachments = Attachments::none();
    if let Some(sound) = sound {
        attachments.insert("sound", sound);
    }
    let (reply, _) = bench.host.handle_with(
        catchlight_editor_protocol::Request::new(
            9001,
            Command::ReviewClipPut {
                session,
                clip: None,
                title: title.into(),
                timestep: 1.0 / 60.0,
                length: 181,
                lanes: head_turn(),
                camera,
                author: claude(),
                version,
                note: Some("Watch the fringe".into()),
                key: None,
                no_sound: false,
            },
        ),
        attachments,
    );
    match body(reply) {
        ResponseBody::ReviewClipPut { clip, .. } => clip,
        other => panic!("{other:?}"),
    }
}

fn save_version(bench: &mut Bench, session: SessionId, summary: &str) -> u64 {
    let saved = body(bench.agent(Command::VersionSave {
        session,
        label: None,
        summary: Some(summary.into()),
        author: claude(),
        key: None,
    }));
    bench.workbench.pump();
    match saved {
        ResponseBody::Version { version } => version.version,
        other => panic!("{other:?}"),
    }
}

/// As the render thread does: advances the shown scene to `ms` on its own
/// clock and hands the frame's results over.
fn frame(bench: &mut Bench, session: SessionId, ms: u64) {
    let scene = bench.workbench.shown(session).unwrap().scene().clone();
    let mut held = scene.lock();
    held.advance(Duration::from_millis(ms));
    let results = held.frame_results();
    drop(held);
    scene.publish(results);
    bench.workbench.pump();
}

fn at(wb: &Workbench, session: SessionId) -> catchlight_editor_workbench::ClipAt {
    wb.shown(session).unwrap().clip_at().unwrap()
}

/// Everything the frame draws, as edges in world units.
fn drawn(wb: &Workbench, session: SessionId) -> Vec<f32> {
    let scene = wb.shown(session).unwrap().scene().clone();
    let mut held = scene.lock();
    held.view_mut().mesh_edges()
}

#[test]
fn clips_are_listed_by_round_newest_first_then_the_models_animations() {
    let (mut bench, session, _dir) = lan();
    let v1 = save_version(&mut bench, session, "first pass");
    let early = put(&bench, session, "Rest hold", Some(v1), None, Vec::new());
    let v2 = save_version(&mut bench, session, "calmer fringe");
    let sweep = put(&bench, session, "Head sweep", Some(v2), None, Vec::new());
    let hair = put(
        &bench,
        session,
        "Hair in motion",
        Some(v2),
        Some(tone()),
        Vec::new(),
    );
    let loose = put(&bench, session, "Scratch", None, None, Vec::new());
    bench.workbench.pump();

    let wb = &mut bench.workbench;
    assert_eq!(wb.workspace(session).unwrap().dock, DockPanel::Timeline);
    let list = wb.clip_list(session).unwrap();
    let groups: Vec<(Option<u64>, Vec<ClipRef>)> = list
        .groups
        .iter()
        .map(|g| (g.version, g.clips.iter().map(|c| c.clip.clone()).collect()))
        .collect();
    assert_eq!(
        groups,
        [
            (
                Some(v2),
                vec![ClipRef::Review(sweep), ClipRef::Review(hair)]
            ),
            (Some(v1), vec![ClipRef::Review(early)]),
            (None, vec![ClipRef::Review(loose)]),
        ]
    );
    assert_eq!(list.groups[0].heading, format!("v{v2}"));
    assert_eq!(list.groups[2].heading, "No version");
    let first = &list.groups[0].clips[1];
    assert_eq!(
        (
            first.title.as_str(),
            first.length_text.as_str(),
            first.sound
        ),
        ("Hair in motion", "3.00 s", true)
    );
    let animations: Vec<String> = wb
        .replica(session)
        .unwrap()
        .model()
        .extension::<catchlight_extension_animations::Animations>()
        .map_or_default(|a| a.clips().filter(|c| c.length > 0).map(|c| c.name).collect());
    assert_eq!(
        list.animations
            .iter()
            .map(|c| c.title.clone())
            .collect::<Vec<_>>(),
        animations
    );
    assert!(list.empty.is_none());
}

#[test]
fn the_transport_plays_slows_steps_and_loops_and_a_moment_is_always_the_same_frame() {
    let (mut bench, session, _dir) = lan();
    let clip = put(
        &bench,
        session,
        "Hair in motion",
        None,
        Some(tone()),
        Vec::new(),
    );
    bench.workbench.pump();
    let rest = drawn(&bench.workbench, session);
    let rev = bench.workbench.replica(session).unwrap().rev();

    bench
        .workbench
        .hold_clip(session, ClipRef::Review(clip))
        .unwrap();
    let wb = &mut bench.workbench;
    let timeline = wb.clip_timeline(session).unwrap();
    let transport = timeline.transport.unwrap();
    assert_eq!(transport.time_text, "0.00 / 3.00 s");
    assert!(!transport.playing && transport.play.label == "Play");
    assert_eq!(transport.title, "Hair in motion");

    // A paused moment, reached straight.
    wb.seek_clip(session, 1.5).unwrap();
    assert_eq!(at(wb, session).frame, 90);
    let straight = drawn(wb, session);
    assert_ne!(straight, rest, "the head is turned");

    // Played past it, then back: the same frame.
    wb.play_clip(session).unwrap();
    assert!(wb.clip_sound(session).is_some(), "heard at 1×");
    frame(&mut bench, session, 1000);
    frame(&mut bench, session, 1400);
    let wb = &mut bench.workbench;
    let now = at(wb, session);
    assert!(now.playing && (now.time - 1.9).abs() < 1e-3, "{now:?}");
    wb.pause_clip(session).unwrap();
    assert_eq!(at(wb, session).frame, 114);
    wb.seek_clip(session, 1.5).unwrap();
    assert_eq!(drawn(wb, session), straight);
    wb.step_clip(session, 1).unwrap();
    assert_eq!(at(wb, session).frame, 91);
    wb.step_clip(session, -2).unwrap();
    assert_eq!(at(wb, session).frame, 89);
    wb.step_clip(session, 1).unwrap();
    assert_eq!(drawn(wb, session), straight, "stepped there too");

    // Slowed, it plays at half the clock's pace and silent.
    wb.set_clip_speed(session, Speed::Half).unwrap();
    wb.play_clip(session).unwrap();
    assert!(wb.clip_sound(session).is_none(), "silent below 1×");
    let transport = wb.clip_timeline(session).unwrap().transport.unwrap();
    assert_eq!(transport.silent, Some("Sound plays at 1× only."));
    frame(&mut bench, session, 2000);
    frame(&mut bench, session, 3000);
    let wb = &mut bench.workbench;
    assert!((at(wb, session).time - 2.0).abs() < 1e-3);

    // Once to the end, then it stops there; played again, from the start.
    wb.set_clip_speed(session, Speed::Full).unwrap();
    frame(&mut bench, session, 4000);
    frame(&mut bench, session, 6000);
    let wb = &mut bench.workbench;
    let end = at(wb, session);
    assert!(!end.playing && end.frame == 180, "{end:?}");
    wb.play_clip(session).unwrap();
    assert_eq!(wb.clip_sound(session).unwrap().from, 0.0);

    // Looping the whole clip wraps.
    wb.set_clip_loop(session, Looping::Whole).unwrap();
    frame(&mut bench, session, 7000);
    frame(&mut bench, session, 10_500);
    let wb = &mut bench.workbench;
    let wrapped = at(wb, session);
    assert!(
        wrapped.playing && (wrapped.time - 0.5).abs() < 1e-3,
        "{wrapped:?}"
    );

    wb.release_clip(session).unwrap();
    assert!(wb.replica(session).unwrap().clip_at().is_none());
    assert_eq!(drawn(wb, session), rest, "the pose comes back");
    assert_eq!(wb.replica(session).unwrap().rev(), rev, "never an edit");
}

#[test]
fn a_drag_on_the_timeline_chooses_a_span_that_loops() {
    let (mut bench, session, _dir) = lan();
    let clip = put(
        &bench,
        session,
        "Hair in motion",
        None,
        Some(tone()),
        Vec::new(),
    );
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();

    wb.timeline_press(session, 1.8).unwrap();
    wb.timeline_drag(session, 1.81).unwrap();
    assert!(
        wb.clip_timeline(session)
            .unwrap()
            .transport
            .unwrap()
            .span
            .is_none(),
        "a nudge is a press"
    );
    wb.timeline_drag(session, 1.2).unwrap();
    wb.timeline_release(session).unwrap();
    let transport = wb.clip_timeline(session).unwrap().transport.unwrap();
    let span = transport.span.unwrap();
    assert_eq!((span.from, span.to), (1.2, 1.8));
    assert_eq!(span.text, "span 1.20–1.80 s");
    assert!(transport.loops[2].active && transport.playing);
    assert_eq!(transport.comment, "Comment on 1.20–1.80 s");
    let cue = wb.clip_sound(session).unwrap();
    assert_eq!((cue.from, cue.looping), (1.2, Some((1.2, 1.8))));

    frame(&mut bench, session, 1000);
    frame(&mut bench, session, 1700);
    let now = at(&bench.workbench, session);
    assert!((now.time - 1.3).abs() < 1e-3, "looped back: {now:?}");

    let wb = &mut bench.workbench;
    wb.clear_span(session).unwrap();
    let transport = wb.clip_timeline(session).unwrap().transport.unwrap();
    assert!(transport.span.is_none() && transport.loops[0].active);
}

#[test]
fn comments_at_moments_and_spans_mark_the_timeline_by_how_far_they_went() {
    let _gpu = gpu();
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Hair in motion", None, None, Vec::new());
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();

    // C at a paused moment.
    wb.seek_clip(session, 1.4).unwrap();
    wb.comment_on_selection(session).unwrap();
    let composer = wb.review_panel(session).unwrap().composer.unwrap();
    assert_eq!(composer.place.unwrap().label, "Hair in motion · 1.40 s");
    let moment = wb
        .submit_comment(session, "The fringe snaps back here.")
        .unwrap();

    // A span loops while the comment is written.
    wb.loop_span(session, 1.2, 1.8).unwrap();
    wb.comment_at_playhead(session).unwrap();
    assert!(at(wb, session).playing);
    let span = wb.submit_comment(session, "Let it settle.").unwrap();

    let thread = wb
        .review_panel(session)
        .unwrap()
        .threads
        .into_iter()
        .find(|t| t.thread == span)
        .unwrap();
    assert_eq!(
        thread.comments[0].place.as_ref().unwrap().label,
        "Hair in motion · 1.20–1.80 s"
    );
    assert!(thread.comments[0].place.as_ref().unwrap().show.is_none());

    let markers = wb
        .clip_timeline(session)
        .unwrap()
        .transport
        .unwrap()
        .markers;
    let marks: Vec<(ThreadId, f32, Option<f32>, MarkerState)> = markers
        .iter()
        .map(|m| (m.thread, m.from, m.to, m.state))
        .collect();
    assert_eq!(
        marks,
        [
            (moment, 1.4, None, MarkerState::Unsent),
            (span, 1.2, Some(1.8), MarkerState::Unsent),
        ]
    );

    // Sent; then the agent answers one.
    wb.send_review(session).unwrap();
    bench.settle();
    body(bench.agent(Command::ReviewCommentAdd {
        session,
        thread: moment,
        author: claude(),
        body: "Damped it.".into(),
        images: Vec::new(),
        key: None,
        version: None,
        place: None,
        options: Vec::new(),
    }));
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    let markers = wb
        .clip_timeline(session)
        .unwrap()
        .transport
        .unwrap()
        .markers;
    assert_eq!(
        markers.iter().map(|m| m.state).collect::<Vec<_>>(),
        [MarkerState::Answered, MarkerState::Sent]
    );

    // A marker seeks to its moment and opens its thread.
    wb.clear_span(session).unwrap();
    wb.open_marker(session, moment, markers[0].comment).unwrap();
    assert_eq!(at(wb, session).frame, 84);
    assert!(
        wb.review_panel(session)
            .unwrap()
            .threads
            .iter()
            .any(|t| t.thread == moment && t.focused)
    );
}

/// Where on the viewport the model's middle is drawn.
fn middle(wb: &Workbench, session: SessionId) -> Vec2 {
    let scene = wb.shown(session).unwrap().scene().clone();
    let held = scene.lock();
    let bounds = held.view().bounds().unwrap();
    let centre = (bounds.min + bounds.max) * 0.5;
    camera::screen_at(held.camera(), held.logical_size(), centre)
}

#[test]
fn a_click_on_a_paused_frame_leaves_a_spot_with_the_parts_under_it() {
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Head sweep", None, None, Vec::new());
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();
    wb.seek_clip(session, 0.75).unwrap();
    assert_eq!(wb.look_tool(), LookTool::Look);
    let before = wb.replica(session).unwrap().rev();

    let at = middle(wb, session);
    wb.pointer_down(session, PointerEvent::primary(at)).unwrap();
    wb.pointer_up(session, PointerEvent::primary(at)).unwrap();
    let composer = wb.review_panel(session).unwrap().composer.unwrap();
    let place = composer.place.unwrap();
    assert!(
        place.label.starts_with("Head sweep · 0.75 s · spot on "),
        "{}",
        place.label
    );
    let ReviewTarget::Node { node } = composer.target else {
        panic!("aimed at the part under the spot")
    };
    assert_eq!(wb.shown(session).unwrap().selection(), Some(&node));
    let spots = wb.shown(session).unwrap().scene().lock().spots().to_vec();
    assert_eq!(spots.len(), 1, "drawn over the frame");

    let thread = wb.submit_comment(session, "This ear").unwrap();
    let review = bench.host.handle(catchlight_editor_protocol::Request::new(
        9100,
        Command::ReviewGet { session },
    ));
    let ResponseBody::Review { review } = body(review) else {
        panic!()
    };
    let opened = review.threads.iter().find(|t| t.thread == thread).unwrap();
    let place = opened.comments[0].place.clone().unwrap();
    let spot = place.spot.unwrap();
    assert_eq!(spot.min, spot.max, "a point");
    assert_eq!(spot.parts.first(), Some(&node));
    assert_eq!(place.moment.unwrap().from, 0.75);
    assert!(place.camera.is_some());
    assert_eq!(bench.workbench.replica(session).unwrap().rev(), before);

    // The chip names the parts by the labels a person reads, a part's
    // copies once, two at most; the place keeps their ids.
    let model = bench.workbench.replica(session).unwrap().model();
    let mut labels: Vec<String> = Vec::new();
    for part in &spot.parts {
        let label = in_sentence(&part_label(
            model.node(part).unwrap().properties.name.as_ref(),
        ));
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    labels.truncate(2);
    let card = bench.workbench.review_panel(session).unwrap().threads[0].clone();
    let chip = card.comments[0].place.clone().unwrap();
    assert_eq!(
        chip.label,
        format!("Head sweep · 0.75 s · spot on {}", labels.join(", "))
    );

    // Playing, a click is no spot.
    let wb = &mut bench.workbench;
    wb.compose(session, None).unwrap();
    wb.play_clip(session).unwrap();
    wb.pointer_down(session, PointerEvent::primary(at)).unwrap();
    wb.pointer_up(session, PointerEvent::primary(at)).unwrap();
    assert!(wb.review_panel(session).unwrap().composer.is_none());
}

/// Whether `node` only shades what is under it.
fn shades(wb: &Workbench, session: SessionId, node: &NodeId) -> bool {
    matches!(
        wb.shown(session).unwrap().model().node(node).map(|n| &n.kind),
        Some(catchlight_core::ModelNodeKind::Part(part))
            if part.blend_mode != catchlight_core::BlendMode::Normal
    )
}

#[test]
fn a_spot_on_paint_under_a_shadow_names_the_paint_and_lists_the_shadow_after_it() {
    let _gpu = gpu();
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Head sweep", None, None, Vec::new());
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();
    wb.seek_clip(session, 0.0).unwrap();

    let (at, drawn) = {
        let scene = wb.shown(session).unwrap().scene().clone();
        let mut held = scene.lock();
        let (camera, size) = (held.camera(), held.logical_size());
        (0..60)
            .flat_map(|y| (0..80).map(move |x| Vec2::new(x as f32 * 10.0, y as f32 * 10.0)))
            .find_map(|at| {
                let world = camera::world_at(camera, size, at);
                let drawn = held.view_mut().parts_at(world);
                (drawn.len() > 1
                    && !shades(wb, session, &drawn[0])
                    && drawn.iter().skip(1).any(|p| shades(wb, session, p)))
                .then_some((at, drawn))
            })
            .expect("a rig shadow lies over paint somewhere")
    };
    wb.pointer_down(session, PointerEvent::primary(at)).unwrap();
    wb.pointer_up(session, PointerEvent::primary(at)).unwrap();
    let composer = wb.review_panel(session).unwrap().composer.unwrap();
    assert_eq!(
        composer.target,
        ReviewTarget::Node {
            node: drawn[0].clone()
        }
    );

    let thread = wb.submit_comment(session, "This cheek").unwrap();
    let review = bench.host.handle(catchlight_editor_protocol::Request::new(
        9100,
        Command::ReviewGet { session },
    ));
    let ResponseBody::Review { review } = body(review) else {
        panic!()
    };
    let opened = review.threads.iter().find(|t| t.thread == thread).unwrap();
    let parts = opened.comments[0]
        .place
        .clone()
        .unwrap()
        .spot
        .unwrap()
        .parts;
    assert_eq!(parts, drawn);
    let first_shadow = parts
        .iter()
        .position(|p| shades(&bench.workbench, session, p))
        .unwrap();
    assert!(
        parts[first_shadow..]
            .iter()
            .all(|p| shades(&bench.workbench, session, p)),
        "{parts:?}"
    );
}

fn png_size(bytes: &[u8]) -> [u32; 2] {
    let image = image::load_from_memory(bytes).unwrap();
    [image.width(), image.height()]
}

fn image_bytes(bench: &Bench, session: SessionId, image: u64) -> Vec<u8> {
    let (reply, payload) = bench.host.handle_with(
        catchlight_editor_protocol::Request::new(9200, Command::ReviewImageGet { session, image }),
        Attachments::none(),
    );
    body(reply);
    payload.unwrap().bytes
}

#[test]
fn send_attaches_the_frame_of_a_moment_and_a_sheet_of_a_span() {
    let _gpu = gpu();
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Hair in motion", None, None, Vec::new());
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();
    wb.seek_clip(session, 1.4).unwrap();
    wb.comment_at_playhead(session).unwrap();
    let moment = wb.submit_comment(session, "Here.").unwrap();
    wb.loop_span(session, 1.2, 1.8).unwrap();
    wb.comment_at_playhead(session).unwrap();
    let span = wb.submit_comment(session, "And over this.").unwrap();
    wb.compose(session, Some(ReviewTarget::Model)).unwrap();
    let plain = wb.submit_comment(session, "Overall, nice.").unwrap();

    wb.send_review(session).unwrap();
    bench.settle();
    let review = match body(bench.host.handle(catchlight_editor_protocol::Request::new(
        9101,
        Command::ReviewGet { session },
    ))) {
        ResponseBody::Review { review } => review,
        other => panic!("{other:?}"),
    };
    let comment = |thread: ThreadId| {
        review
            .threads
            .iter()
            .find(|t| t.thread == thread)
            .unwrap()
            .comments[0]
            .clone()
    };
    let at_moment = comment(moment);
    assert_eq!(at_moment.images.len(), 1, "its frame");
    assert_eq!(
        at_moment.delivery,
        catchlight_editor_protocol::ReviewDelivery::Sent
    );
    assert_eq!(
        png_size(&image_bytes(&bench, session, at_moment.images[0].image)),
        [768, 576],
        "shaped as the viewport"
    );
    let at_span = comment(span);
    assert_eq!(at_span.images.len(), 1, "its sheet");
    let [width, height] = png_size(&image_bytes(&bench, session, at_span.images[0].image));
    assert_eq!(
        (width, height),
        (4 * 384 + 3 * 4, 2 * 288 + 4),
        "eight frames, four across"
    );
    assert!(comment(plain).images.is_empty(), "no place, no frame");
    assert!(
        bench.workbench.notices().is_empty(),
        "{:?}",
        bench.workbench.notices()
    );
}

#[test]
fn show_on_an_agents_comment_plays_its_span_through_its_camera() {
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Hair in motion", None, None, Vec::new());
    let look = Camera {
        center: [0.0, 900.0],
        height: 600.0,
    };
    let revision = 1;
    let asked = body(bench.agent(Command::ReviewThreadAdd {
        session,
        target: ReviewTarget::Model,
        author: claude(),
        body: "The back hair now lags the head by 80 ms here.".into(),
        pose: Vec::new(),
        images: Vec::new(),
        key: None,
        version: None,
        place: Some(ReviewPlace {
            moment: Some(ClipMoment {
                clip,
                revision,
                from: 1.0,
                to: Some(2.0),
            }),
            camera: Some(look),
            spot: None,
            parts: Vec::new(),
            compare: None,
            nudge: None,
        }),
        options: Vec::new(),
    }));
    let ResponseBody::ReviewThread { thread } = asked else {
        panic!()
    };
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.choose_instrument(Instrument::Pose);
    let card = wb
        .review_panel(session)
        .unwrap()
        .threads
        .into_iter()
        .find(|t| t.thread == thread.thread)
        .unwrap();
    let chip = card.comments[0].place.clone().unwrap();
    assert_eq!(chip.show, Some("Show"));
    assert_eq!(chip.label, "Hair in motion · 1.00–2.00 s");

    let comment = card.comments[0].comment;
    wb.show_place(session, thread.thread, comment).unwrap();
    assert_eq!(wb.workspace(session).unwrap().dock, DockPanel::Timeline);
    let transport = wb.clip_timeline(session).unwrap().transport.unwrap();
    assert_eq!(transport.clip, ClipRef::Review(clip));
    let span = transport.span.unwrap();
    assert_eq!((span.from, span.to), (1.0, 2.0));
    assert!(transport.playing && transport.loops[2].active);
    assert_eq!(
        transport.time_text, "1.00 / 3.00 s",
        "from the span's start at once"
    );
    assert_eq!(wb.shown(session).unwrap().camera(), look);
    assert!(
        wb.review_panel(session)
            .unwrap()
            .threads
            .iter()
            .any(|t| t.thread == thread.thread && t.focused)
    );
}

#[test]
fn a_clip_camera_drives_the_view_until_the_person_takes_it() {
    let (mut bench, session, _dir) = lan();
    let keys = vec![
        catchlight_editor_protocol::CameraKey {
            frame: 0,
            center: [0.0, 800.0],
            height: 1000.0,
        },
        catchlight_editor_protocol::CameraKey {
            frame: 180,
            center: [0.0, 1200.0],
            height: 400.0,
        },
    ];
    let clip = put(&bench, session, "Close on the face", None, None, keys);
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();
    wb.seek_clip(session, 1.5).unwrap();
    assert_eq!(
        wb.shown(session).unwrap().scene().lock().camera(),
        Camera {
            center: [0.0, 1000.0],
            height: 700.0
        }
    );
    let toggle = wb
        .clip_timeline(session)
        .unwrap()
        .transport
        .unwrap()
        .camera
        .unwrap();
    assert_eq!(toggle.camera, ClipCamera::Clip);

    wb.replica_mut(session).unwrap().zoom_in();
    let toggle = wb
        .clip_timeline(session)
        .unwrap()
        .transport
        .unwrap()
        .camera
        .unwrap();
    assert_eq!(
        toggle.camera,
        ClipCamera::Mine,
        "a move of the person's own"
    );
    let mine = wb.shown(session).unwrap().scene().lock().camera();
    wb.seek_clip(session, 2.5).unwrap();
    assert_eq!(wb.shown(session).unwrap().scene().lock().camera(), mine);

    wb.set_clip_camera(session, ClipCamera::Clip).unwrap();
    assert_eq!(
        wb.shown(session).unwrap().scene().lock().camera().height,
        500.0
    );
}

#[test]
fn the_round_card_says_which_version_was_accepted_as_the_host_does() {
    let (mut bench, session, _dir) = lan();
    let v1 = save_version(&mut bench, session, "first pass");
    put(&bench, session, "Rest hold", Some(v1), None, Vec::new());
    let v2 = save_version(&mut bench, session, "Brighter eyes");
    let wb = &mut bench.workbench;
    let card = wb.round_card(session).unwrap();
    assert_eq!((card.version, card.accepted), (v1, None));

    wb.accept_version(session, Some(v2)).unwrap();
    let card = wb.round_card(session).unwrap();
    assert_eq!(card.version, v1, "the card stays on the round with clips");
    assert_eq!(
        card.accepted.as_deref(),
        Some(format!("Accepted v{v2}").as_str()),
        "a version saved without a label"
    );

    // An agent accepting, as `version accept` does, shows without a reload.
    body(bench.agent(Command::VersionAccept {
        session,
        version: Some(v1),
    }));
    bench.workbench.pump();
    let card = bench.workbench.round_card(session).unwrap();
    assert_eq!(card.accepted.as_deref(), Some("Accepted"));
}

#[test]
fn the_round_card_lists_the_rounds_clips_with_verdicts_and_its_questions() {
    let (mut bench, session, _dir) = lan();
    let v1 = save_version(&mut bench, session, "first pass");
    put(&bench, session, "Rest hold", Some(v1), None, Vec::new());
    let v2 = save_version(&mut bench, session, "Calmer fringe");
    let sweep = put(&bench, session, "Head sweep", Some(v2), None, Vec::new());
    let hair = put(
        &bench,
        session,
        "Hair in motion",
        Some(v2),
        None,
        Vec::new(),
    );
    let asked = body(bench.agent(Command::ReviewThreadAdd {
        session,
        target: ReviewTarget::Model,
        author: claude(),
        body: "How calm should the fringe be?".into(),
        pose: Vec::new(),
        images: Vec::new(),
        key: None,
        version: None,
        place: None,
        options: vec![v1, v2],
    }));
    let ResponseBody::ReviewThread { thread: question } = asked else {
        panic!()
    };
    bench.workbench.pump();

    let wb = &mut bench.workbench;
    let card = wb.review_panel(session).unwrap().round.unwrap();
    assert_eq!(card.version, v2);
    assert_eq!(card.heading, format!("Round · v{v2} · 2 clips"));
    assert_eq!(card.by, "Saved by Claude");
    assert_eq!(card.summary.as_deref(), Some("Calmer fringe"));
    assert_eq!(
        card.clips
            .iter()
            .map(|c| (c.number, c.clip, c.title.as_str()))
            .collect::<Vec<_>>(),
        [(1, sweep, "Head sweep"), (2, hair, "Hair in motion")]
    );
    assert!(card.clips.iter().all(|c| c.verdict.is_none()));

    // A verdict opens the clip's own thread over the whole clip, once.
    let opened = wb.set_verdict(session, sweep, Verdict::Right).unwrap();
    let card = wb.round_card(session).unwrap();
    assert_eq!(card.clips[0].verdict, Some(Verdict::Right));
    assert!(card.clips[0].buttons[0].active && !card.clips[0].buttons[1].active);
    let again = wb.set_verdict(session, sweep, Verdict::NeedsWork).unwrap();
    assert_eq!(again, opened, "the clip's one thread");
    assert_eq!(
        wb.round_card(session).unwrap().clips[0].verdict,
        Some(Verdict::NeedsWork)
    );
    let panel = wb.review_panel(session).unwrap();
    let verdicts = panel.threads.iter().find(|t| t.thread == opened).unwrap();
    assert_eq!(
        verdicts
            .comments
            .iter()
            .map(|c| c.body.clone().unwrap())
            .collect::<Vec<_>>(),
        ["Right", "Needs work"]
    );
    assert_eq!(
        verdicts.comments[0].place.as_ref().unwrap().label,
        "Head sweep · 0.00–3.00 s"
    );
    assert_eq!(verdicts.comments[0].delivery, Some("Not sent"));

    // A question offers its versions; a pick is a reply pointing at one.
    let card = wb.round_card(session).unwrap();
    let asked = &card.questions[0];
    assert_eq!(asked.thread, question.thread);
    assert_eq!(asked.body, "How calm should the fringe be?");
    assert_eq!(
        asked
            .options
            .iter()
            .map(|o| o.label.clone())
            .collect::<Vec<_>>(),
        [format!("A · v{v1}"), format!("B · v{v2}")]
    );
    assert!(asked.picked.is_none());
    wb.pick_option(session, question.thread, v1).unwrap();
    let card = wb.round_card(session).unwrap();
    assert_eq!(card.questions[0].picked, Some(v1));
    assert!(card.questions[0].options[0].picked);
    let reply = wb
        .review_panel(session)
        .unwrap()
        .threads
        .into_iter()
        .find(|t| t.thread == question.thread)
        .unwrap()
        .comments
        .pop()
        .unwrap();
    assert_eq!(reply.version.unwrap().version, v1);
    assert!(wb.pick_option(session, question.thread, 99).is_err());

    // Its clip's own button plays it; a verdict is no marker on it.
    wb.set_verdict(session, hair, Verdict::Right).unwrap();
    wb.play_round_clip(session, hair).unwrap();
    assert!(wb.round_card(session).unwrap().clips[1].playing);
    assert!(at(wb, session).playing);
    let transport = wb.clip_timeline(session).unwrap().transport.unwrap();
    assert!(transport.markers.is_empty(), "{:?}", transport.markers);
}

#[test]
fn a_comment_made_while_playing_is_at_the_frame_it_pauses_on() {
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Hair in motion", None, None, Vec::new());
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();
    wb.play_clip(session).unwrap();
    frame(&mut bench, session, 1000);
    frame(&mut bench, session, 2930);
    let wb = &mut bench.workbench;
    assert!((at(wb, session).time - 1.93).abs() < 1e-3);

    wb.comment_at_playhead(session).unwrap();
    let paused = at(wb, session);
    assert!(!paused.playing && paused.frame == 115, "{paused:?}");
    let composer = wb.review_panel(session).unwrap().composer.unwrap();
    assert_eq!(composer.place.unwrap().label, "Hair in motion · 1.92 s");
    let thread = wb.submit_comment(session, "Here.").unwrap();
    let markers = wb
        .clip_timeline(session)
        .unwrap()
        .transport
        .unwrap()
        .markers;
    let marker = markers.iter().find(|m| m.thread == thread).unwrap();
    assert!((marker.from - 115.0 / 60.0).abs() < 1e-4, "{marker:?}");
}

#[test]
fn a_comment_aims_at_what_the_held_version_shows_and_inspect_reveals_a_pick() {
    let (mut bench, session, _dir) = lan();
    let v1 = save_version(&mut bench, session, "first pass");
    let wb = &mut bench.workbench;
    let rows = wb.inspect_view(session).unwrap().rows;
    let (live, held): (NodeId, NodeId) = (rows[1].node.clone(), rows[rows.len() - 1].node.clone());
    wb.select(session, Some(live)).unwrap();
    wb.open_version(session, v1).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    wb.inspect_select(session, &held).unwrap();
    let new = wb.review_panel(session).unwrap().new_comment.unwrap();
    assert_eq!(new.target, ReviewTarget::Node { node: held.clone() });
    wb.comment_on_selection(session).unwrap();
    assert_eq!(
        wb.review_panel(session).unwrap().composer.unwrap().target,
        ReviewTarget::Node { node: held.clone() }
    );
    wb.compose(session, None).unwrap();
    wb.back_to_current(session).unwrap();

    // A part picked in the view is the row Inspect scrolls to.
    wb.select(session, Some(held.clone())).unwrap();
    let view = wb.inspect_view(session).unwrap();
    let reveal = view.reveal.unwrap();
    assert_eq!(view.rows[reveal].node, held);
    assert_eq!(reveal, view.rows.len() - 1);
}

/// As the render thread does each frame: every pane advanced to `ms` on
/// its own clock under the compare's link, its results handed over.
fn advance_panes(bench: &mut Bench, ms: u64) {
    let panes = bench.workbench.viewport_panes();
    {
        let _step = panes.link.as_ref().map(|link| link.hold());
        for pane in &panes.panes {
            let mut scene = pane.scene.lock();
            scene.advance(Duration::from_millis(ms));
            let results = scene.frame_results();
            drop(scene);
            pane.scene.publish(results);
        }
    }
    bench.workbench.pump();
}

fn side_at(wb: &Workbench, session: SessionId, which: Which) -> Option<(f32, bool)> {
    let at = wb.side_replica(session, which)?.clip_at()?;
    Some((at.time, at.playing))
}

/// An agent's comment on `clip`'s span from 1 s to 2 s, pointing at
/// `version` and naming `compare` to show beside it.
fn shown_beside(
    bench: &mut Bench,
    session: SessionId,
    clip: u64,
    version: Option<u64>,
    compare: u64,
) -> (ThreadId, u64) {
    let asked = body(bench.agent(Command::ReviewThreadAdd {
        session,
        target: ReviewTarget::Model,
        author: claude(),
        body: "It settles in two swings now.".into(),
        pose: Vec::new(),
        images: Vec::new(),
        key: None,
        version,
        place: Some(ReviewPlace {
            moment: Some(ClipMoment {
                clip,
                revision: 1,
                from: 1.0,
                to: Some(2.0),
            }),
            camera: None,
            spot: None,
            parts: Vec::new(),
            compare: Some(compare),
            nudge: None,
        }),
        options: Vec::new(),
    }));
    let ResponseBody::ReviewThread { thread } = asked else {
        panic!()
    };
    bench.workbench.pump();
    (thread.thread, thread.comments[0].comment)
}

#[test]
fn show_with_a_version_to_compare_plays_the_span_on_both_in_step() {
    let (mut bench, session, _dir) = lan();
    bench.workbench.place_viewport([800, 600], 1.0);
    let v1 = save_version(&mut bench, session, "before");
    let v2 = save_version(&mut bench, session, "after");
    let clip = put(
        &bench,
        session,
        "Hair in motion",
        Some(v2),
        None,
        Vec::new(),
    );
    let (thread, comment) = shown_beside(&mut bench, session, clip, Some(v2), v1);

    let wb = &mut bench.workbench;
    let chip = wb
        .review_panel(session)
        .unwrap()
        .threads
        .into_iter()
        .find(|t| t.thread == thread)
        .unwrap()
        .comments[0]
        .place
        .clone()
        .unwrap();
    assert_eq!(
        chip.label,
        format!("Beside v{v1} · Hair in motion · 1.00–2.00 s")
    );
    assert_eq!(chip.show, Some("Show"));
    wb.show_place(session, thread, comment).unwrap();
    assert_eq!(wb.view_mode(session), Some(ViewMode::Compare));
    assert_eq!(
        wb.comparing(session),
        Some((Side::Version(v1), Side::Version(v2))),
        "the version named to compare as A, the comment's own as B"
    );
    bench.settle();
    let wb = &bench.workbench;
    let (a, b) = (
        side_at(wb, session, Which::A).unwrap(),
        side_at(wb, session, Which::B).unwrap(),
    );
    assert!(a.1 && b.1, "playing on both once both opened");
    assert_eq!(a.0, b.0);
    let transport = wb.clip_timeline(session).unwrap().transport.unwrap();
    let span = transport.span.unwrap();
    assert_eq!((span.from, span.to), (1.0, 2.0));
    assert!(transport.loops[2].active, "looping the span");

    for frame in 0..=40 {
        advance_panes(&mut bench, frame * 16);
    }
    let wb = &bench.workbench;
    let (a, b) = (
        side_at(wb, session, Which::A).unwrap(),
        side_at(wb, session, Which::B).unwrap(),
    );
    assert!(a.0 > 1.3 && a.0 <= 2.0, "on through the span: {a:?}");
    assert_eq!(a, b, "one moment on both versions");

    // A comment pointing at no version compares against Live.
    let (thread, comment) = shown_beside(&mut bench, session, clip, None, v1);
    bench
        .workbench
        .show_place(session, thread, comment)
        .unwrap();
    assert_eq!(
        bench.workbench.comparing(session),
        Some((Side::Version(v1), Side::Live))
    );
    bench.settle();
    let wb = &bench.workbench;
    assert_eq!(
        side_at(wb, session, Which::A).map(|(t, _)| t),
        side_at(wb, session, Which::B).map(|(t, _)| t)
    );
    assert!(side_at(wb, session, Which::B).unwrap().1);
}

#[test]
fn takes_saved_to_offer_as_options_leave_the_card_on_the_round() {
    let (mut bench, session, _dir) = lan();
    let round = save_version(&mut bench, session, "first pass");
    let a = save_version(&mut bench, session, "take A");
    assert_eq!(
        bench.workbench.round_card(session).unwrap().version,
        a,
        "with no clips anywhere, the newest saved is the round"
    );
    put(
        &bench,
        session,
        "Hair in motion",
        Some(round),
        None,
        Vec::new(),
    );
    let b = save_version(&mut bench, session, "take B");
    body(bench.agent(Command::ReviewThreadAdd {
        session,
        target: ReviewTarget::Model,
        author: claude(),
        body: "Which swing?".into(),
        pose: Vec::new(),
        images: Vec::new(),
        key: None,
        version: None,
        place: None,
        options: vec![a, b],
    }));
    bench.workbench.pump();
    let card = bench.workbench.round_card(session).unwrap();
    assert_eq!(card.version, round);
    assert_eq!(card.questions.len(), 1);

    let next = save_version(&mut bench, session, "round 2");
    assert_eq!(bench.workbench.round_card(session).unwrap().version, round);
    put(
        &bench,
        session,
        "Hair in motion",
        Some(next),
        None,
        Vec::new(),
    );
    bench.workbench.pump();
    assert_eq!(bench.workbench.round_card(session).unwrap().version, next);
}

#[test]
fn choosing_an_option_shows_it_against_the_other_before_a_pick() {
    let (mut bench, session, _dir) = lan();
    bench.workbench.place_viewport([800, 600], 1.0);
    let v1 = save_version(&mut bench, session, "less bounce");
    let v2 = save_version(&mut bench, session, "slower");
    let clip = put(
        &bench,
        session,
        "Hair in motion",
        Some(v2),
        None,
        Vec::new(),
    );
    let asked = body(bench.agent(Command::ReviewThreadAdd {
        session,
        target: ReviewTarget::Model,
        author: claude(),
        body: "How calm should the fringe be?".into(),
        pose: Vec::new(),
        images: Vec::new(),
        key: None,
        version: None,
        place: Some(ReviewPlace {
            moment: Some(ClipMoment {
                clip,
                revision: 1,
                from: 1.0,
                to: Some(2.0),
            }),
            camera: None,
            spot: None,
            parts: Vec::new(),
            compare: None,
            nudge: None,
        }),
        options: vec![v1, v2],
    }));
    let ResponseBody::ReviewThread { thread: question } = asked else {
        panic!()
    };
    let comment = question.comments[0].comment;
    bench.workbench.pump();

    let wb = &mut bench.workbench;
    let asked = &wb.round_card(session).unwrap().questions[0];
    assert_eq!(
        asked.plays.as_deref(),
        Some("Each option plays “Hair in motion” 1.00–2.00 s")
    );
    assert_eq!(
        (asked.pick.label.as_str(), asked.pick.version),
        ("Pick", None)
    );
    assert!(
        asked
            .options
            .iter()
            .all(|o| !o.looking && !o.picked && !o.ticked)
    );

    wb.look_at_option(session, comment, v2).unwrap();
    assert_eq!(
        wb.comparing(session),
        Some((Side::Version(v1), Side::Version(v2))),
        "in the options' order"
    );
    let asked = &wb.round_card(session).unwrap().questions[0];
    assert!(asked.options[1].looking && !asked.options[0].looking);
    assert!(
        asked.options[1].ticked && !asked.options[0].ticked,
        "ticked as it is chosen, before Pick"
    );
    assert_eq!(asked.pick.version, Some(v2));
    assert_eq!(asked.pick.label, format!("Pick B · v{v2}"));
    assert!(asked.picked.is_none(), "choosing shows; it picks nothing");
    let thread = wb
        .review_panel(session)
        .unwrap()
        .threads
        .into_iter()
        .find(|t| t.thread == question.thread)
        .unwrap();
    assert_eq!(thread.comments.len(), 1);

    bench.settle();
    let wb = &bench.workbench;
    let (a, b) = (
        side_at(wb, session, Which::A).unwrap(),
        side_at(wb, session, Which::B).unwrap(),
    );
    assert!(
        a.1 && b.1 && a.0 == b.0,
        "the question's clip on both: {a:?} {b:?}"
    );
    let transport = wb.clip_timeline(session).unwrap().transport.unwrap();
    assert_eq!(transport.span.map(|s| (s.from, s.to)), Some((1.0, 2.0)));

    let wb = &mut bench.workbench;
    wb.look_at_option(session, comment, v1).unwrap();
    assert_eq!(
        wb.comparing(session),
        Some((Side::Version(v1), Side::Version(v2)))
    );
    let asked = &wb.round_card(session).unwrap().questions[0];
    assert_eq!(asked.pick.label, format!("Pick A · v{v1}"));
    assert!(wb.look_at_option(session, comment, 99).is_err());

    let pick = asked.pick.version.unwrap();
    wb.pick_option(session, question.thread, pick).unwrap();
    let asked = &wb.round_card(session).unwrap().questions[0];
    assert_eq!(asked.picked, Some(v1));
    assert!(asked.options[0].picked && asked.options[0].looking);
    assert_eq!(asked.pick.version, None, "picked once");
    wb.look_at_option(session, comment, v2).unwrap();
    let asked = &wb.round_card(session).unwrap().questions[0];
    assert_eq!(asked.pick.version, Some(v2), "a change of mind");
    assert!(
        asked.options[1].ticked && !asked.options[0].ticked,
        "one tick, on the option chosen"
    );
}

#[test]
fn a_spots_frames_close_in_on_it_beside_one_whole_frame() {
    let _gpu = gpu();
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Hair in motion", None, None, Vec::new());
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();
    wb.seek_clip(session, 1.4).unwrap();
    let at = middle(wb, session);
    wb.pointer_down(session, PointerEvent::primary(at)).unwrap();
    wb.pointer_up(session, PointerEvent::primary(at)).unwrap();
    let moment = wb.submit_comment(session, "This ear").unwrap();
    wb.loop_span(session, 1.2, 1.8).unwrap();
    wb.pause_clip(session).unwrap();
    wb.pointer_down(session, PointerEvent::primary(at)).unwrap();
    wb.pointer_up(session, PointerEvent::primary(at)).unwrap();
    let span = wb.submit_comment(session, "Over this span").unwrap();

    wb.send_review(session).unwrap();
    bench.settle();
    let review = match body(bench.host.handle(catchlight_editor_protocol::Request::new(
        9102,
        Command::ReviewGet { session },
    ))) {
        ResponseBody::Review { review } => review,
        other => panic!("{other:?}"),
    };
    let comment = |thread: ThreadId| {
        review
            .threads
            .iter()
            .find(|t| t.thread == thread)
            .unwrap()
            .comments[0]
            .clone()
    };
    let at_moment = comment(moment);
    assert!(at_moment.place.as_ref().unwrap().spot.is_some());
    assert_eq!(at_moment.images.len(), 2, "close in, then the whole frame");
    let close = image_bytes(&bench, session, at_moment.images[0].image);
    let whole = image_bytes(&bench, session, at_moment.images[1].image);
    assert_eq!(png_size(&close), [768, 576]);
    assert_eq!(png_size(&whole), [768, 576]);
    assert_ne!(close, whole, "a closer view");

    let at_span = comment(span);
    assert_eq!(
        at_span.place.as_ref().unwrap().moment.unwrap().to,
        Some(1.8)
    );
    assert_eq!(
        at_span.images.len(),
        2,
        "a close sheet, then the whole frame"
    );
    assert_eq!(
        png_size(&image_bytes(&bench, session, at_span.images[0].image)),
        [4 * 384 + 3 * 4, 2 * 288 + 4]
    );
    assert_eq!(
        png_size(&image_bytes(&bench, session, at_span.images[1].image)),
        [768, 576]
    );
    assert!(
        bench.workbench.notices().is_empty(),
        "{:?}",
        bench.workbench.notices()
    );
}

#[test]
fn clips_a_comment_names_are_links_that_play_them() {
    let (mut bench, session, _dir) = lan();
    let hair = put(&bench, session, "Hair in motion", None, None, Vec::new());
    let blink = put(&bench, session, "Blink", None, None, Vec::new());
    let asked = body(bench.agent(Command::ReviewThreadAdd {
        session,
        target: ReviewTarget::Model,
        author: claude(),
        body: format!("Compare clip {blink} with hair in motion; blinking is fine."),
        pose: Vec::new(),
        images: Vec::new(),
        key: None,
        version: None,
        place: None,
        options: Vec::new(),
    }));
    let ResponseBody::ReviewThread { thread } = asked else {
        panic!()
    };
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.choose_instrument(Instrument::Pose);
    let card = wb
        .review_panel(session)
        .unwrap()
        .threads
        .into_iter()
        .find(|t| t.thread == thread.thread)
        .unwrap();
    let links: Vec<(u64, &str)> = card.comments[0]
        .clips
        .iter()
        .map(|l| (l.clip, l.label.as_str()))
        .collect();
    assert_eq!(
        links,
        [(blink, "Blink"), (hair, "Hair in motion")],
        "in the order named; \"blinking\" is not \"Blink\""
    );

    wb.play_review_clip(session, hair).unwrap();
    let transport = wb.clip_timeline(session).unwrap().transport.unwrap();
    assert_eq!(transport.clip, ClipRef::Review(hair));
    assert!(transport.playing);
    assert!(wb.play_review_clip(session, 999).is_err());
}

/// The person's own comment on `clip`, at one moment of it.
fn comment_on(bench: &Bench, session: SessionId, clip: u64, text: &str) -> ThreadId {
    let added = body(bench.host.handle(catchlight_editor_protocol::Request::new(
        9100,
        Command::ReviewThreadAdd {
            session,
            target: ReviewTarget::Model,
            author: ReviewAuthor::Human {
                id: Some("u1".into()),
                name: Some("Ana".into()),
            },
            body: text.into(),
            pose: Vec::new(),
            images: Vec::new(),
            key: None,
            version: None,
            place: Some(ReviewPlace {
                moment: Some(ClipMoment {
                    clip,
                    revision: 1,
                    from: 1.0,
                    to: None,
                }),
                camera: None,
                spot: None,
                parts: Vec::new(),
                compare: None,
                nudge: None,
            }),
            options: Vec::new(),
        },
    )));
    match added {
        ResponseBody::ReviewThread { thread } => thread.thread,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_clip_verdict_follows_the_persons_threads_unless_set_by_hand() {
    let (mut bench, session, _dir) = lan();
    let v1 = save_version(&mut bench, session, "Calmer fringe");
    let sweep = put(&bench, session, "Head sweep", Some(v1), None, Vec::new());
    let hair = put(
        &bench,
        session,
        "Hair in motion",
        Some(v1),
        None,
        Vec::new(),
    );
    bench.workbench.pump();
    let verdicts = |wb: &Workbench| {
        wb.round_card(session)
            .unwrap()
            .clips
            .iter()
            .map(|c| (c.verdict, c.from, c.why))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        verdicts(&bench.workbench),
        [(None, None, None), (None, None, None)]
    );

    let thread = comment_on(&bench, session, hair, "The fringe snaps back here.");
    bench.workbench.pump();
    assert_eq!(
        verdicts(&bench.workbench)[1],
        (
            Some(Verdict::NeedsWork),
            Some(VerdictFrom::Threads),
            Some("Your comment on it is open")
        ),
        "an open comment of the person's says Needs work on its own"
    );
    let card = bench.workbench.round_card(session).unwrap();
    assert!(card.clips[1].buttons[1].active && !card.clips[1].buttons[0].active);
    assert_eq!(card.clips[0].verdict, None, "the other clip has no thread");

    body(bench.agent(Command::ReviewThreadSet {
        session,
        thread,
        status: ThreadStatus::Resolved,
    }));
    bench.workbench.pump();
    assert_eq!(
        verdicts(&bench.workbench)[1],
        (
            Some(Verdict::Right),
            Some(VerdictFrom::Threads),
            Some("Your comments on it are resolved")
        )
    );

    // By hand, the person's word stands, and says so.
    bench
        .workbench
        .set_verdict(session, hair, Verdict::NeedsWork)
        .unwrap();
    assert_eq!(
        verdicts(&bench.workbench)[1],
        (
            Some(Verdict::NeedsWork),
            Some(VerdictFrom::Hand),
            Some("Set by hand")
        )
    );

    // Accepting the round says Right of a clip no thread is about.
    bench.workbench.accept_version(session, Some(v1)).unwrap();
    bench.workbench.pump();
    assert_eq!(
        verdicts(&bench.workbench)[0],
        (
            Some(Verdict::Right),
            Some(VerdictFrom::Accepted),
            Some("You accepted this round")
        )
    );
    let _ = sweep;
}

#[test]
fn the_round_card_folds_its_detail_once_the_person_has_opened_the_round() {
    let (mut bench, session, _dir) = lan();
    let v1 = save_version(&mut bench, session, "Calmer fringe");
    let hair = put(
        &bench,
        session,
        "Hair in motion",
        Some(v1),
        None,
        Vec::new(),
    );
    bench.workbench.pump();
    let card = bench.workbench.round_card(session).unwrap();
    assert!(
        card.detail,
        "a round the person has not opened shows its detail"
    );
    assert_eq!(card.detail_toggle, "Hide details");

    comment_on(&bench, session, hair, "The fringe snaps back here.");
    bench.workbench.pump();
    let card = bench.workbench.round_card(session).unwrap();
    assert!(!card.detail, "folded, so the threads stay in view");
    assert_eq!(card.detail_toggle, "Show details");

    bench.workbench.show_round_detail(session, true);
    assert!(bench.workbench.round_card(session).unwrap().detail);
    bench.workbench.show_round_detail(session, false);
    assert!(!bench.workbench.round_card(session).unwrap().detail);
}

#[test]
fn the_clip_list_folds_by_version_and_searches_clip_names() {
    use catchlight_editor_workbench::room::shelf::ShelfKey;

    let (mut bench, session, _dir) = lan();
    let v1 = save_version(&mut bench, session, "first pass");
    put(&bench, session, "Rest hold", Some(v1), None, Vec::new());
    put(&bench, session, "Head sweep", Some(v1), None, Vec::new());
    let v2 = save_version(&mut bench, session, "calmer fringe");
    put(&bench, session, "Head sweep", Some(v2), None, Vec::new());
    put(
        &bench,
        session,
        "Hair in motion",
        Some(v2),
        None,
        Vec::new(),
    );
    bench.workbench.pump();
    let wb = &mut bench.workbench;

    let shelf = wb.clip_shelf(session).unwrap();
    let sections: Vec<(ShelfKey, bool, usize, usize)> = shelf
        .sections
        .iter()
        .map(|s| (s.key, s.open, s.count, s.clips.len()))
        .collect();
    assert_eq!(
        sections[..2],
        [
            (ShelfKey::Version(Some(v2)), true, 2, 2),
            (ShelfKey::Version(Some(v1)), false, 2, 0),
        ],
        "the newest open, the others folded with their counts"
    );
    assert!(shelf.sections.iter().all(|s| s.folds));

    wb.fold_clip_section(session, ShelfKey::Version(Some(v1)), true);
    wb.fold_clip_section(session, ShelfKey::Version(Some(v2)), false);
    let shelf = wb.clip_shelf(session).unwrap();
    assert!(!shelf.sections[0].open && shelf.sections[0].clips.is_empty());
    assert!(shelf.sections[1].open && shelf.sections[1].clips.len() == 2);

    // A search opens every section with a match and shows only those.
    wb.set_clip_search(session, "sweep");
    let shelf = wb.clip_shelf(session).unwrap();
    let found: Vec<(ShelfKey, Vec<&str>)> = shelf
        .sections
        .iter()
        .map(|s| (s.key, s.clips.iter().map(|c| c.title.as_str()).collect()))
        .collect();
    assert_eq!(
        found,
        [
            (ShelfKey::Version(Some(v2)), vec!["Head sweep"]),
            (ShelfKey::Version(Some(v1)), vec!["Head sweep"]),
        ]
    );
    assert!(shelf.sections.iter().all(|s| s.open && !s.folds));
    wb.set_clip_search(session, "nothing like it");
    let shelf = wb.clip_shelf(session).unwrap();
    assert!(shelf.sections.is_empty() && shelf.no_match.is_some());

    // The folds come back once the search is cleared.
    wb.set_clip_search(session, "");
    let shelf = wb.clip_shelf(session).unwrap();
    assert!(!shelf.sections[0].open && shelf.sections[1].open);
}

#[test]
fn picking_a_clip_brings_up_the_rail_and_closing_it_takes_it_away() {
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Head sweep", None, None, Vec::new());
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    assert!(!wb.room_layout().unwrap().clip_rail, "no clip, no rail");

    wb.pick_clip(session, ClipRef::Review(clip)).unwrap();
    assert!(wb.room_layout().unwrap().clip_rail);
    assert!(at(wb, session).playing, "a pick plays");
    wb.pick_clip(session, ClipRef::Review(clip)).unwrap();
    assert!(!at(wb, session).playing, "picked again, it pauses");

    // Posing by hand lets the clip go.
    wb.choose_instrument(Instrument::Pose);
    assert!(!wb.room_layout().unwrap().clip_rail);
    wb.pick_clip(session, ClipRef::Review(clip)).unwrap();
    assert!(wb.room_layout().unwrap().clip_rail);
    assert_eq!(wb.room_layout().unwrap().instrument, Instrument::Clip);
    // The rail's ×.
    wb.release_clip(session).unwrap();
    assert!(!wb.room_layout().unwrap().clip_rail);
}

/// A drag with Look from `from` to `to` over the viewport.
fn drag(wb: &mut Workbench, session: SessionId, from: Vec2, to: Vec2) {
    wb.pointer_down(session, PointerEvent::primary(from))
        .unwrap();
    wb.pointer_move(session, PointerEvent::primary((from + to) * 0.5))
        .unwrap();
    wb.pointer_move(session, PointerEvent::primary(to)).unwrap();
    wb.pointer_up(session, PointerEvent::primary(to)).unwrap();
}

#[test]
fn a_drag_on_a_paused_frame_leaves_a_box_spot_that_reaches_the_comment() {
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Head sweep", None, None, Vec::new());
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();
    wb.seek_clip(session, 0.75).unwrap();
    let camera_before = wb.shown(session).unwrap().scene().lock().camera();
    let at = middle(wb, session);
    let (from, to) = (at - Vec2::new(40.0, 30.0), at + Vec2::new(40.0, 30.0));

    // Drawn while it is dragged.
    wb.pointer_down(session, PointerEvent::primary(from))
        .unwrap();
    wb.pointer_move(session, PointerEvent::primary(to)).unwrap();
    let drawn = wb.shown(session).unwrap().scene().lock().spots().to_vec();
    assert_eq!(drawn.len(), 1);
    assert_ne!(drawn[0][0], drawn[0][1], "a box, not a point");
    assert!(
        wb.review_panel(session).unwrap().composer.is_none(),
        "nothing opens until it is let go"
    );
    wb.pointer_up(session, PointerEvent::primary(to)).unwrap();
    assert_eq!(
        wb.shown(session).unwrap().scene().lock().camera(),
        camera_before,
        "a drag on a paused frame does not pan"
    );

    let composer = wb.review_panel(session).unwrap().composer.unwrap();
    let place = composer.place.unwrap();
    assert!(place.label.ends_with(" · box"), "{}", place.label);
    assert_eq!(
        composer.target,
        ReviewTarget::Model,
        "a box is about a place, not the part at its middle"
    );
    let shown = wb.shown(session).unwrap().scene().lock().spots().to_vec();
    assert_eq!(shown, drawn, "drawn after the drag as during it");

    let thread = wb.submit_comment(session, "This whole area").unwrap();
    let ResponseBody::Review { review } = body(bench.host.handle(
        catchlight_editor_protocol::Request::new(9101, Command::ReviewGet { session }),
    )) else {
        panic!()
    };
    let opened = review.threads.iter().find(|t| t.thread == thread).unwrap();
    assert_eq!(
        opened.target,
        ReviewTarget::Model,
        "the thread heads Whole model"
    );
    let spot = opened.comments[0].place.clone().unwrap().spot.unwrap();
    let wb = &bench.workbench;
    let scene = wb.shown(session).unwrap().scene().clone();
    let held = scene.lock();
    let (a, b) = (
        camera::world_at(held.camera(), held.logical_size(), from),
        camera::world_at(held.camera(), held.logical_size(), to),
    );
    drop(held);
    let close = |x: f32, y: f32| (x - y).abs() < 1e-3;
    assert!(
        close(spot.min[0], a.x.min(b.x)) && close(spot.max[1], a.y.max(b.y)),
        "in world units, as the agent's own --box: {spot:?}"
    );
    assert!(spot.min[0] < spot.max[0] && spot.min[1] < spot.max[1]);
    assert!(!spot.parts.is_empty(), "with the parts it covers");
}

#[test]
fn a_press_leaves_a_point_a_small_wobble_too_and_esc_drops_a_drag() {
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Head sweep", None, None, Vec::new());
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();
    wb.seek_clip(session, 0.75).unwrap();
    let at = middle(wb, session);

    drag(wb, session, at, at + Vec2::new(3.0, 0.0));
    let place = wb
        .review_panel(session)
        .unwrap()
        .composer
        .unwrap()
        .place
        .unwrap();
    assert!(place.label.contains(" · spot on "), "{}", place.label);
    let spots = wb.shown(session).unwrap().scene().lock().spots().to_vec();
    assert_eq!(spots.len(), 1);
    assert_eq!(spots[0][0], spots[0][1], "within 4 px it is a point");
    wb.compose(session, None).unwrap();

    // Esc drops a box being dragged: nothing opens and only the point left
    // before, still on its frame, is drawn.
    wb.pointer_down(session, PointerEvent::primary(at)).unwrap();
    wb.pointer_move(session, PointerEvent::primary(at + Vec2::new(50.0, 50.0)))
        .unwrap();
    assert!(
        wb.key_down(
            session,
            catchlight_editor_workbench::KeyEvent::plain(catchlight_editor_workbench::Key::Escape),
        )
        .unwrap()
    );
    wb.pointer_up(session, PointerEvent::primary(at + Vec2::new(50.0, 50.0)))
        .unwrap();
    assert!(wb.review_panel(session).unwrap().composer.is_none());
    assert_eq!(wb.shown(session).unwrap().scene().lock().spots(), spots);

    // Space-drag still pans.
    let space =
        catchlight_editor_workbench::KeyEvent::plain(catchlight_editor_workbench::Key::Space);
    wb.key_down(session, space).unwrap();
    let before = wb.shown(session).unwrap().scene().lock().camera();
    drag(wb, session, at, at + Vec2::new(60.0, 0.0));
    wb.key_up(session, space).unwrap();
    assert_ne!(wb.shown(session).unwrap().scene().lock().camera(), before);
    assert!(wb.review_panel(session).unwrap().composer.is_none());
}

#[test]
fn show_draws_a_box_spot_on_both_sides_of_a_compare() {
    let (mut bench, session, _dir) = lan();
    bench.workbench.place_viewport([800, 600], 1.0);
    let v1 = save_version(&mut bench, session, "before");
    let v2 = save_version(&mut bench, session, "after");
    let clip = put(&bench, session, "Hair", Some(v2), None, Vec::new());
    let boxed = catchlight_editor_protocol::ReviewSpot {
        min: [-50.0, 900.0],
        max: [50.0, 1100.0],
        parts: Vec::new(),
    };
    let asked = body(bench.agent(Command::ReviewThreadAdd {
        session,
        target: ReviewTarget::Model,
        author: claude(),
        body: "This box settles sooner now.".into(),
        pose: Vec::new(),
        images: Vec::new(),
        key: None,
        version: Some(v2),
        place: Some(ReviewPlace {
            moment: Some(ClipMoment {
                clip,
                revision: 1,
                from: 1.0,
                to: None,
            }),
            camera: None,
            spot: Some(boxed),
            parts: Vec::new(),
            compare: Some(v1),
            nudge: None,
        }),
        options: Vec::new(),
    }));
    let ResponseBody::ReviewThread { thread } = asked else {
        panic!()
    };
    bench.workbench.pump();
    bench
        .workbench
        .show_place(session, thread.thread, thread.comments[0].comment)
        .unwrap();
    bench.settle();
    let wb = &bench.workbench;
    let want = [Vec2::new(-50.0, 900.0), Vec2::new(50.0, 1100.0)];
    for which in [Which::A, Which::B] {
        let spots = wb
            .side_replica(session, which)
            .unwrap()
            .scene()
            .lock()
            .spots()
            .to_vec();
        assert_eq!(spots, [want], "drawn on {which:?} as a box");
    }
}

#[test]
fn manual_mode_keeps_the_selection_and_the_held_clip_both_ways() {
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Head sweep", None, None, Vec::new());
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();
    wb.seek_clip(session, 0.75).unwrap();
    let node = wb
        .inspect_view(session)
        .unwrap()
        .rows
        .last()
        .unwrap()
        .node
        .clone();
    wb.select(session, Some(node.clone())).unwrap();

    wb.set_manual_mode(true).unwrap();
    assert!(wb.room_layout().is_none(), "the authoring layout");
    assert!(wb.holds_clip(session));
    assert_eq!(wb.shown(session).unwrap().selection(), Some(&node));

    wb.set_manual_mode(false).unwrap();
    assert!(wb.room_layout().unwrap().clip_rail, "the rail comes back");
    assert!(wb.holds_clip(session));
    assert_eq!(wb.shown(session).unwrap().selection(), Some(&node));
}

/// The person's composer's place line.
fn composer_place(wb: &Workbench, session: SessionId) -> Option<String> {
    wb.review_panel(session)?
        .composer?
        .place
        .map(|place| place.label)
}

#[test]
fn comment_at_the_playhead_keeps_the_spot_left_on_that_moment() {
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Head sweep", None, None, Vec::new());
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();
    wb.seek_clip(session, 0.75).unwrap();
    let at = middle(wb, session);

    // The press opens the composer; "Comment at" opens it again, the spot
    // kept.
    wb.pointer_down(session, PointerEvent::primary(at)).unwrap();
    wb.pointer_up(session, PointerEvent::primary(at)).unwrap();
    wb.comment_at_playhead(session).unwrap();
    let label = composer_place(wb, session).unwrap();
    assert!(label.contains(" · spot on "), "{label}");

    // Cancelled, then opened from "Comment at": still the spot's.
    wb.compose(session, None).unwrap();
    wb.pump();
    wb.comment_at_playhead(session).unwrap();
    let label = composer_place(wb, session).unwrap();
    assert!(label.contains(" · spot on "), "{label}");
    let thread = wb.submit_comment(session, "This ear").unwrap();
    let posted = wb
        .review_panel(session)
        .unwrap()
        .threads
        .into_iter()
        .find(|t| t.thread == thread)
        .unwrap();
    assert!(
        posted.comments[0]
            .place
            .as_ref()
            .is_some_and(|place| place.label.contains(" · spot on ")),
        "the posted comment carries it"
    );

    // Spent: the next comment at the same moment has none.
    wb.comment_at_playhead(session).unwrap();
    let label = composer_place(wb, session).unwrap();
    assert!(!label.contains("spot"), "{label}");
    wb.compose(session, None).unwrap();

    // A box, the same way, aimed at the whole model as its press is.
    drag(
        wb,
        session,
        at - Vec2::new(40.0, 30.0),
        at + Vec2::new(40.0, 30.0),
    );
    wb.compose(session, None).unwrap();
    wb.pump();
    wb.comment_at_playhead(session).unwrap();
    let composer = wb.review_panel(session).unwrap().composer.unwrap();
    assert!(
        composer.place.unwrap().label.ends_with(" · box"),
        "the box goes with it"
    );
    assert_eq!(composer.target, ReviewTarget::Model);
}

#[test]
fn a_drafts_spot_is_drawn_only_on_its_own_moment() {
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Head sweep", None, None, Vec::new());
    let other = put(&bench, session, "Nod", None, None, Vec::new());
    bench.workbench.pump();
    let spots = |wb: &Workbench| wb.shown(session).unwrap().scene().lock().spots();
    let wb = &mut bench.workbench;
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();
    wb.seek_clip(session, 0.75).unwrap();
    let at = middle(wb, session);
    wb.pointer_down(session, PointerEvent::primary(at)).unwrap();
    wb.pointer_up(session, PointerEvent::primary(at)).unwrap();
    assert_eq!(spots(wb).len(), 1);

    // The composer keeps it while the playhead is elsewhere; it is drawn
    // on its own frame alone.
    wb.seek_clip(session, 1.5).unwrap();
    wb.pump();
    assert!(spots(wb).is_empty(), "hidden off its moment");
    assert!(composer_place(wb, session).unwrap().contains(" · spot on "));
    wb.seek_clip(session, 0.75).unwrap();
    wb.pump();
    assert_eq!(spots(wb).len(), 1, "drawn again back on it");
    wb.play_clip(session).unwrap();
    frame(&mut bench, session, 0);
    frame(&mut bench, session, 500);
    let wb = &mut bench.workbench;
    assert!(spots(wb).is_empty(), "not over the clip playing");
    wb.pause_clip(session).unwrap();
    wb.seek_clip(session, 0.75).unwrap();
    wb.pump();
    assert_eq!(spots(wb).len(), 1, "still the composer's");

    // With no composer, playing drops it.
    wb.compose(session, None).unwrap();
    wb.pump();
    assert_eq!(spots(wb).len(), 1, "left, waiting for a composer");
    wb.play_clip(session).unwrap();
    wb.pump();
    wb.pause_clip(session).unwrap();
    wb.seek_clip(session, 0.75).unwrap();
    wb.pump();
    assert!(spots(wb).is_empty(), "playing dropped it");
    wb.comment_at_playhead(session).unwrap();
    assert!(!composer_place(wb, session).unwrap().contains("spot"));
    wb.compose(session, None).unwrap();

    // Moving the playhead drops it too, and so does another clip.
    wb.pointer_down(session, PointerEvent::primary(at)).unwrap();
    wb.pointer_up(session, PointerEvent::primary(at)).unwrap();
    wb.compose(session, None).unwrap();
    wb.step_clip(session, 1).unwrap();
    wb.pump();
    wb.step_clip(session, -1).unwrap();
    wb.pump();
    assert!(spots(wb).is_empty(), "a step dropped it");
    wb.pointer_down(session, PointerEvent::primary(at)).unwrap();
    wb.pointer_up(session, PointerEvent::primary(at)).unwrap();
    wb.compose(session, None).unwrap();
    wb.hold_clip(session, ClipRef::Review(other)).unwrap();
    wb.pump();
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();
    wb.seek_clip(session, 0.75).unwrap();
    wb.pump();
    assert!(spots(wb).is_empty(), "another clip dropped it");
}

#[test]
fn a_threads_box_is_drawn_where_show_plays_a_reply_on_a_replay() {
    let (mut bench, session, _dir) = lan();
    bench.workbench.place_viewport([800, 600], 1.0);
    let v1 = save_version(&mut bench, session, "before");
    let clip = put(&bench, session, "Hair", Some(v1), None, Vec::new());
    let boxed = catchlight_editor_protocol::ReviewSpot {
        min: [-50.0, 900.0],
        max: [50.0, 1100.0],
        parts: Vec::new(),
    };
    let moment = |clip| ClipMoment {
        clip,
        revision: 1,
        from: 1.0,
        to: None,
    };
    let ResponseBody::ReviewThread { thread } = body(bench.agent(Command::ReviewThreadAdd {
        session,
        target: ReviewTarget::Model,
        author: ReviewAuthor::Human {
            id: Some("u1".into()),
            name: Some("Ana".into()),
        },
        body: "A pale line here".into(),
        pose: Vec::new(),
        images: Vec::new(),
        key: None,
        version: Some(v1),
        place: Some(ReviewPlace {
            moment: Some(moment(clip)),
            camera: None,
            spot: Some(boxed),
            parts: Vec::new(),
            compare: None,
            nudge: None,
        }),
        options: Vec::new(),
    })) else {
        panic!()
    };
    let v2 = save_version(&mut bench, session, "after");
    let ResponseBody::ReviewClipsMade { clips, .. } = body(bench.agent(Command::ReviewClipMake {
        session,
        recipe: catchlight_editor_protocol::ClipRecipe::Replay {
            clips: vec![clip],
            commented: false,
            all: false,
        },
        author: claude(),
        version: Some(v2),
        dry_run: false,
    })) else {
        panic!()
    };
    let replay = clips[0].clip.unwrap();
    assert_ne!(replay, clip);
    let reply = |compare| {
        body(bench.agent(Command::ReviewCommentAdd {
            session,
            thread: thread.thread,
            author: claude(),
            body: "Closed.".into(),
            images: Vec::new(),
            key: None,
            version: Some(v2),
            place: Some(ReviewPlace {
                moment: Some(moment(replay)),
                camera: None,
                spot: None,
                parts: Vec::new(),
                compare,
                nudge: None,
            }),
            options: Vec::new(),
        }))
    };
    let comment = |done| match done {
        ResponseBody::ReviewThread { thread } => thread.comments.last().unwrap().comment,
        other => panic!("{other:?}"),
    };
    let plain = comment(reply(None));
    let beside = comment(reply(Some(v1)));
    bench.workbench.pump();
    let want = [Vec2::new(-50.0, 900.0), Vec2::new(50.0, 1100.0)];

    bench
        .workbench
        .show_place(session, thread.thread, plain)
        .unwrap();
    bench.settle();
    let wb = &bench.workbench;
    assert_eq!(
        wb.shown(session).unwrap().scene().lock().spots(),
        [want],
        "drawn on the replay the reply plays"
    );

    bench
        .workbench
        .show_place(session, thread.thread, beside)
        .unwrap();
    bench.settle();
    let wb = &bench.workbench;
    for which in [Which::A, Which::B] {
        let spots = wb
            .side_replica(session, which)
            .unwrap()
            .scene()
            .lock()
            .spots();
        assert_eq!(spots, [want], "drawn on {which:?} of the compare");
    }
}

#[test]
fn a_selected_threads_spot_is_drawn_at_its_moment_or_inside_its_span() {
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Head sweep", None, None, Vec::new());
    let boxed = catchlight_editor_protocol::ReviewSpot {
        min: [-50.0, 900.0],
        max: [50.0, 1100.0],
        parts: Vec::new(),
    };
    let add = |from, to| {
        let ResponseBody::ReviewThread { thread } = body(bench.agent(Command::ReviewThreadAdd {
            session,
            target: ReviewTarget::Model,
            author: ReviewAuthor::Human {
                id: Some("u1".into()),
                name: Some("Ana".into()),
            },
            body: "A pale line here".into(),
            pose: Vec::new(),
            images: Vec::new(),
            key: None,
            version: None,
            place: Some(ReviewPlace {
                moment: Some(ClipMoment {
                    clip,
                    revision: 1,
                    from,
                    to,
                }),
                camera: None,
                spot: Some(boxed.clone()),
                parts: Vec::new(),
                compare: None,
                nudge: None,
            }),
            options: Vec::new(),
        })) else {
            panic!()
        };
        thread
    };
    let at_moment = add(0.5, None);
    let over_span = add(0.5, Some(1.0));
    bench.workbench.pump();
    let spots = |wb: &Workbench| wb.shown(session).unwrap().scene().lock().spots();

    let first = at_moment.comments[0].comment;
    bench
        .workbench
        .show_place(session, at_moment.thread, first)
        .unwrap();
    bench.settle();
    assert_eq!(spots(&bench.workbench).len(), 1, "Show draws it");
    bench.workbench.play_clip(session).unwrap();
    frame(&mut bench, session, 0);
    frame(&mut bench, session, 1000);
    let wb = &mut bench.workbench;
    assert!(at(wb, session).playing);
    assert!(spots(wb).is_empty(), "a second on, playing");
    wb.pause_clip(session).unwrap();
    wb.seek_clip(session, 0.5).unwrap();
    wb.pump();
    assert_eq!(spots(wb).len(), 1, "back on its moment");
    wb.seek_clip(session, 0.75).unwrap();
    wb.pump();
    assert!(spots(wb).is_empty(), "past half a frame of it");

    wb.focus_thread(session, Some(over_span.thread)).unwrap();
    wb.pump();
    assert_eq!(spots(wb).len(), 1, "inside the span");
    wb.seek_clip(session, 1.5).unwrap();
    wb.pump();
    assert!(spots(wb).is_empty(), "after the span");
}

#[test]
fn whatever_opens_a_comment_form_asks_the_panel_to_bring_it_into_view() {
    use catchlight_editor_workbench::panels::review::DraftAt;
    let (mut bench, session, _dir) = lan();
    let clip = put(&bench, session, "Head sweep", None, None, Vec::new());
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    let reveal = |wb: &Workbench| wb.review_panel(session).unwrap().reveal;
    assert_eq!(reveal(wb), None);
    wb.hold_clip(session, ClipRef::Review(clip)).unwrap();
    wb.seek_clip(session, 0.75).unwrap();

    // "Comment at", again while it is open, then a press.
    wb.comment_at_playhead(session).unwrap();
    let first = reveal(wb).unwrap();
    assert_eq!(first.at, DraftAt::Composer);
    wb.comment_at_playhead(session).unwrap();
    let again = reveal(wb).unwrap();
    assert!(again.count > first.count, "the same composer again");
    let at = middle(wb, session);
    wb.pointer_down(session, PointerEvent::primary(at)).unwrap();
    wb.pointer_up(session, PointerEvent::primary(at)).unwrap();
    let pressed = reveal(wb).unwrap();
    assert!(pressed.count > again.count, "a press");

    // Choosing another target in the open composer moves nothing.
    wb.compose(session, Some(ReviewTarget::Model)).unwrap();
    assert_eq!(reveal(wb), Some(pressed));

    // "Comment on …", once closed.
    wb.compose(session, None).unwrap();
    wb.comment_on_selection(session).unwrap();
    let commented = reveal(wb).unwrap();
    assert!(commented.count > pressed.count, "Comment on");
    let thread = wb.submit_comment(session, "Here").unwrap();

    wb.open_reply(session, thread).unwrap();
    let reply = reveal(wb).unwrap();
    assert_eq!(reply.at, DraftAt::Reply(thread));
    assert!(reply.count > commented.count);
}
