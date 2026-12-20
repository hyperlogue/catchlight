#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

//! A review clip held on a replica's puppet, seeked on the fixed clock as
//! the native Editor plays it.

use std::sync::Arc;

use catchlight_core::{Model, ModelParam, Name, ParamId};
use catchlight_editor_protocol::{
    CameraKey, ClipKeyframe, ClipLane, LaneInterpolation, ReviewAuthor, ReviewClip,
};
use catchlight_editor_view::room::clip_play::Played;
use catchlight_editor_wasm::ReplicaState;
use catchlight_editor_wasm::clip::review_played;
use catchlight_extension_animations::{Animations, Clip, Keyframe, Lane, LaneTarget};

fn pid(s: &str) -> ParamId {
    ParamId::new(s).unwrap()
}

/// `wave` (0..1, resting at 0) and an animation `ramp` taking it from 0 to
/// 1 over ten frames of 0.1 s.
fn rig() -> Model {
    let mut model = Model::new();
    model
        .add_param_with_id(
            pid("wave"),
            ModelParam::new(Name::truncated("wave"), 0.0, 1.0, 0.0),
        )
        .unwrap();
    let ramp = Clip {
        timestep: 0.1,
        length: 11,
        lanes: vec![Lane::new(
            LaneTarget::Param(pid("wave")),
            catchlight_core::InterpolateMode::Linear,
            vec![
                Keyframe {
                    frame: 0,
                    value: 0.0,
                },
                Keyframe {
                    frame: 10,
                    value: 1.0,
                },
            ],
        )],
        ..Clip::new("ramp")
    };
    *model.extension_or_default::<Animations>().unwrap() = Animations::from_clips([ramp]);
    model
}

/// The same ramp as a review clip, with a camera rising over it.
fn review(lanes: Vec<ClipLane>) -> String {
    serde_json::to_string(&ReviewClip {
        clip: 1,
        title: "Wave".into(),
        revision: 1,
        timestep: 0.1,
        length: 11,
        lanes,
        camera: vec![
            CameraKey {
                frame: 0,
                center: [0.0, 0.0],
                height: 2.0,
            },
            CameraKey {
                frame: 10,
                center: [0.0, 1.0],
                height: 2.0,
            },
        ],
        sound: None,
        author: ReviewAuthor::Human {
            id: None,
            name: None,
        },
        version: None,
        note: None,
        replays: None,
        name: None,
    })
    .unwrap()
}

fn ramp_lane() -> ClipLane {
    ClipLane {
        param: Some(pid("wave")),
        control: None,
        expression: None,
        viseme: None,
        interpolation: LaneInterpolation::Linear,
        keyframes: vec![
            ClipKeyframe {
                frame: 0,
                value: 0.0,
            },
            ClipKeyframe {
                frame: 10,
                value: 1.0,
            },
        ],
    }
}

fn feed(replica: &mut ReplicaState, model: &Model) {
    let file = model.to_clm_file().unwrap();
    for blob in file.extensions {
        replica.put_extension(blob.key.as_str(), blob.data);
    }
    let rev = replica.rev() + 1;
    assert!(
        replica
            .apply_structure(&model.to_structure_bytes().unwrap(), rev)
            .unwrap()
    );
}

fn holding_review() -> ReplicaState {
    let mut replica = ReplicaState::new();
    feed(&mut replica, &rig());
    replica
        .hold_review_clip(&review(vec![ramp_lane()]), None, 1, 0.0)
        .unwrap();
    replica
}

fn wave(replica: &ReplicaState) -> f32 {
    let (_, puppet) = replica.model_and_puppet();
    puppet.param_value_posed(&pid("wave")).unwrap()
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

#[test]
fn a_held_clip_shows_the_frame_it_is_seeked_to_whatever_frames_pass() {
    let mut replica = holding_review();
    let status = replica.clip_status().unwrap();
    assert_eq!((status.held, status.frame, status.playing), (1, 0, false));
    assert!(close(status.end, 1.0));
    assert!(status.has_camera && !status.has_voice);

    replica.change_clip(|clip| clip.seek_to(0.52)).unwrap();
    assert_eq!(replica.clip_status().unwrap().frame, 5);
    assert!(close(wave(&replica), 0.5));
    for step in 0..10 {
        assert!(!replica.frame(f64::from(step) * 40.0), "paused stays put");
        assert!(close(wave(&replica), 0.5));
    }

    replica.change_clip(|clip| clip.pause_on(7)).unwrap();
    assert!(close(wave(&replica), 0.7));
    assert!(close(replica.clip_status().unwrap().time, 0.7));
    replica.change_clip(|clip| clip.pause_on(99)).unwrap();
    assert_eq!(replica.clip_status().unwrap().frame, 10, "held to the end");
}

#[test]
fn a_playing_clip_steps_on_frame_times_and_stops_at_its_end() {
    let mut replica = holding_review();
    replica
        .change_clip(|clip| clip.play_from(0.0, 1.0))
        .unwrap();
    assert!(replica.frame(1000.0), "starts on the first frame drawn");
    assert_eq!(replica.clip_status().unwrap().frame, 0);
    assert!(replica.frame(1250.0));
    let status = replica.clip_status().unwrap();
    assert_eq!((status.frame, status.playing), (2, true));
    assert!(close(wave(&replica), 0.2));

    assert!(!replica.frame(2500.0), "past its end it stops");
    let status = replica.clip_status().unwrap();
    assert_eq!((status.frame, status.playing), (10, false));
    assert!(close(wave(&replica), 1.0));
}

#[test]
fn a_looping_clip_wraps_back_between_its_bounds() {
    let mut replica = holding_review();
    replica
        .change_clip(|clip| {
            clip.set_looping(Some((0.2, 0.4)));
            clip.play_from(0.2, 1.0);
        })
        .unwrap();
    replica.frame(0.0);
    assert!(replica.frame(300.0), "a loop plays on");
    let status = replica.clip_status().unwrap();
    assert_eq!(status.frame, 3, "0.5 s wraps to 0.3 s");
    assert!(close(status.time, 0.3));
}

#[test]
fn the_clip_camera_drives_only_when_asked() {
    let mut replica = holding_review();
    replica.change_clip(|clip| clip.seek_to(0.5)).unwrap();
    assert_eq!(replica.clip_status().unwrap().camera, None);
    replica.change_clip(|clip| clip.set_camera(true)).unwrap();
    let status = replica.clip_status().unwrap();
    assert!(status.clip_camera);
    assert!(close(status.camera.unwrap().center[1], 0.5));
}

#[test]
fn releasing_gives_back_the_pose_held_before_on_the_model_fed_since() {
    let mut replica = ReplicaState::new();
    feed(&mut replica, &rig());
    replica.set_param(&pid("wave"), 0.3);
    replica.hold_animation("ramp", 1, 0.8).unwrap();
    assert!(close(wave(&replica), 0.8));

    let mut edited = rig();
    edited
        .add_param_with_id(
            pid("extra"),
            ModelParam::new(Name::truncated("extra"), 0.0, 1.0, 0.0),
        )
        .unwrap();
    feed(&mut replica, &edited);
    replica.frame(0.0);
    assert!(close(wave(&replica), 0.8), "the clip holds through a feed");
    replica.change_clip(|clip| clip.seek_to(0.4)).unwrap();
    assert!(close(wave(&replica), 0.4));

    assert!(replica.release_clip());
    assert!(replica.clip_status().is_none());
    assert!(close(wave(&replica), 0.3));
    let (_, puppet) = replica.model_and_puppet();
    assert!(puppet.param_ids().any(|id| *id == pid("extra")));
    assert!(!replica.release_clip(), "nothing left to release");
}

#[test]
fn a_new_hold_replaces_the_last_and_keeps_the_pose_to_give_back() {
    let mut replica = ReplicaState::new();
    feed(&mut replica, &rig());
    replica.set_param(&pid("wave"), 0.3);
    replica.hold_animation("ramp", 1, 0.5).unwrap();
    let played: Played = review_played(&review(vec![ramp_lane()]), None).unwrap();
    replica.hold_clip(2, Arc::new(played), 0.9);
    assert_eq!(replica.clip_status().unwrap().held, 2);
    assert!(close(wave(&replica), 0.9));
    replica.release_clip();
    assert!(close(wave(&replica), 0.3));
}

#[test]
fn an_unplayable_clip_is_refused_with_its_reason() {
    let mut replica = ReplicaState::new();
    feed(&mut replica, &rig());
    let nameless = ClipLane {
        param: None,
        ..ramp_lane()
    };
    let refused = replica
        .hold_review_clip(&review(vec![nameless]), None, 1, 0.0)
        .unwrap_err();
    assert!(
        refused.starts_with("“Wave” cannot be played: "),
        "{refused}"
    );
    assert!(replica.hold_review_clip("{", None, 1, 0.0).is_err());
    assert_eq!(
        replica.hold_animation("nope", 1, 0.0).unwrap_err(),
        "The animation “nope” could not be played."
    );
    assert!(replica.clip_status().is_none());
}
