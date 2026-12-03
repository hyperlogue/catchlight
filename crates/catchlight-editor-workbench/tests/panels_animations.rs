#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! The animations panel: the clip list, and a clip played, advanced through
//! the scene and stopped.

mod common;

use catchlight_core::{InterpolateMode, Model, ModelParam, Name, ParamId};
use catchlight_editor_protocol::{Command, SessionId};
use catchlight_editor_workbench::NoticeLevel;
use catchlight_editor_workbench::panels::animations::{AnimationsPanel, AnimationsView};
use catchlight_extension_animations::{Animations, Clip, Keyframe, Lane, LaneTarget};

use common::{Bench, gated, granted};

fn lane(target: LaneTarget) -> Lane {
    Lane::new(
        target,
        InterpolateMode::Linear,
        vec![
            Keyframe {
                frame: 0,
                value: 0.0,
            },
            Keyframe {
                frame: 11,
                value: 1.0,
            },
        ],
    )
}

/// A model with a `jaw` param and two clips: `talk`, 12 frames of 0.1 s
/// over the jaw, a control and a viseme, and `idle` with no lanes.
fn clips() -> (Bench, SessionId, tempfile::TempDir) {
    let jaw = ParamId::new("jaw").unwrap();
    let mut model = Model::new();
    model
        .add_param_with_id(
            jaw.clone(),
            ModelParam::new(Name::truncated("jaw"), 0.0, 1.0, 0.0),
        )
        .unwrap();
    *model.extension_or_default::<Animations>().unwrap() = Animations::from_clips([
        Clip {
            timestep: 0.1,
            length: 12,
            lanes: vec![
                lane(LaneTarget::Param(jaw)),
                lane(LaneTarget::Control("mouth_open".into())),
                lane(LaneTarget::Viseme("aa".into())),
            ],
            ..Clip::new("talk")
        },
        Clip::new("idle"),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("clips.clm");
    std::fs::write(&file, model.to_clm_bytes().unwrap()).unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.open_file(&file).unwrap();
    bench.settle();
    let session = bench.workbench.active().unwrap();
    (bench, session, dir)
}

/// As the render thread does: ticks the scene by `seconds` under its lock,
/// then publishes the frame's results.
fn render_frame(bench: &Bench, session: SessionId, seconds: f32) -> bool {
    let scene = bench.workbench.replica(session).unwrap().scene().clone();
    let mut held = scene.lock();
    held.view_mut().tick(seconds);
    let results = held.frame_results();
    drop(held);
    scene.publish(results)
}

fn read(bench: &Bench, session: SessionId) -> AnimationsPanel {
    match bench.workbench.replica(session).unwrap().animations() {
        AnimationsView::Read(panel) => panel,
        AnimationsView::Unread(unread) => panic!("unread: {unread:?}"),
    }
}

#[test]
fn a_model_without_clips_says_so() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let session = bench.workbench.new_session().unwrap();
    let panel = read(&bench, session);
    assert!(panel.clips.is_empty());
    assert_eq!(panel.empty.unwrap().title, "No animations");
}

#[test]
fn each_clip_lists_its_length_and_lanes() {
    let (bench, session, _dir) = clips();
    let panel = read(&bench, session);
    assert!(panel.empty.is_none());
    let [talk, idle] = &panel.clips[..] else {
        panic!("two clips");
    };
    assert_eq!(
        (
            talk.name.as_str(),
            talk.lanes.as_str(),
            talk.length_text.as_str()
        ),
        ("talk", "1 param, 1 control, 1 viseme", "1.20 s")
    );
    assert_eq!((talk.action.as_str(), talk.playing), ("Play talk", false));
    assert_eq!(idle.lanes, "No lanes");
    assert!(talk.warnings.is_empty());
}

#[test]
fn a_clip_plays_advances_through_the_scene_and_stops() {
    let (mut bench, session, _dir) = clips();
    let rev = bench.workbench.replica(session).unwrap().rev();
    assert!(
        bench
            .workbench
            .replica(session)
            .unwrap()
            .playhead()
            .is_none()
    );

    assert!(bench.workbench.toggle_clip(session, "talk"));
    let replica = bench.workbench.replica(session).unwrap();
    let at = replica.playhead().unwrap();
    assert_eq!((at.name.as_str(), at.time, at.frame), ("talk", 0.0, 0));
    assert_eq!(at.text, "0.00 s / 1.20 s");
    let talk = &read(&bench, session).clips[0];
    assert_eq!((talk.playing, talk.action.as_str()), (true, "Stop talk"));
    let stop = bench
        .workbench
        .workspace(session)
        .unwrap()
        .clip_stop
        .unwrap();
    assert_eq!(
        (stop.label.as_str(), stop.icon, stop.title.as_str()),
        ("Stop talk", "stop", "Stop the animation “talk”")
    );

    assert!(render_frame(&bench, session, 0.55), "the playhead moved");
    let replica = bench.workbench.replica(session).unwrap();
    assert_eq!(
        replica.playhead().unwrap().time,
        0.0,
        "heard at the next pump"
    );
    bench.workbench.pump();
    let replica = bench.workbench.replica(session).unwrap();
    let at = replica.playhead().unwrap();
    assert!((at.time - 0.55).abs() < 1e-4, "{at:?}");
    assert_eq!((at.frame, at.frame_text.as_str()), (5, "frame 5"));
    assert_eq!(at.text, "0.55 s / 1.20 s");
    assert_eq!(replica.rev(), rev, "playing is no edit");

    assert!(!bench.workbench.toggle_clip(session, "talk"));
    let replica = bench.workbench.replica(session).unwrap();
    assert!(replica.playhead().is_none());
    assert!(!read(&bench, session).clips[0].playing);
    assert!(
        bench
            .workbench
            .workspace(session)
            .unwrap()
            .clip_stop
            .is_none()
    );
}

#[test]
fn a_frame_older_than_a_change_here_is_not_heard() {
    let (mut bench, session, _dir) = clips();
    let scene = bench.workbench.replica(session).unwrap().scene().clone();
    // A frame prepared before the play, published after it.
    let stale = scene.lock().frame_results();
    assert!(bench.workbench.toggle_clip(session, "talk"));
    scene.publish(stale);
    bench.workbench.pump();
    let at = bench.workbench.replica(session).unwrap().playhead();
    assert_eq!(at.map(|at| at.name).as_deref(), Some("talk"));
}

#[test]
fn playing_another_clip_switches_and_a_missing_one_is_a_notice() {
    let (mut bench, session, _dir) = clips();
    assert!(bench.workbench.toggle_clip(session, "talk"));
    assert!(bench.workbench.toggle_clip(session, "idle"));
    let panel = read(&bench, session);
    assert_eq!(
        panel.clips.iter().map(|c| c.playing).collect::<Vec<_>>(),
        [false, true]
    );

    assert!(!bench.workbench.toggle_clip(session, "gone"));
    let notice = bench.workbench.notices().last().unwrap();
    assert_eq!(
        (notice.level, notice.text.as_str()),
        (
            NoticeLevel::Error,
            "The animation “gone” could not be played."
        )
    );
}

#[test]
fn a_lane_over_a_deleted_param_is_warned_about_and_left_out() {
    let (mut bench, session, _dir) = clips();
    bench
        .workbench
        .send(Command::ParamDelete {
            session,
            param: ParamId::new("jaw").unwrap(),
        })
        .unwrap();
    let panel = read(&bench, session);
    // The extension drops the lane over the deleted param, so no warning
    // names that param.
    assert_eq!(
        panel.warnings.messages,
        [
            "Clip \"talk\" has a lane on control \"mouth_open\", which the model maps onto no \
             param, so the lane does nothing",
            "Clip \"talk\" has a lane on viseme \"aa\", which the model lacks, so the lane does \
             nothing",
        ]
    );
    assert_eq!(panel.warnings.summary, "2 warnings");
    assert!(panel.warnings.open, "two or fewer start open");
    assert_eq!(panel.clips[0].lanes, "1 control, 1 viseme");
}
