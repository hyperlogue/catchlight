use catchlight_core::ParamId;
use catchlight_extension_humanoid::authoring::ControlNames;
use catchlight_extension_humanoid::{ARKIT_BLEND_SHAPES, control};
use catchlight_tracking::{FULL_BODY_MOVE, FULL_HEAD_TURN, HeadTurn};
use glam::Vec3;

use super::*;
use crate::clip_library::tests::{MAPPED, figure, vowels};

/// Frames a second the recordings below were tracked at.
const TRACKED: f32 = 30.0;

fn face(shapes: &[(&str, f32)], yaw: f32, x: f32) -> TrackedFace {
    let mut blend_shapes = [0.0; ARKIT_BLEND_SHAPES.len()];
    for &(name, value) in shapes {
        let i = ARKIT_BLEND_SHAPES.iter().position(|&s| s == name).unwrap();
        blend_shapes[i] = value;
    }
    TrackedFace {
        blend_shapes,
        head: Some(HeadTurn {
            yaw: yaw * FULL_HEAD_TURN,
            pitch: 0.0,
            roll: 0.0,
        }),
        position: Some(Vec3::new(x, 0.0, -50.0)),
    }
}

/// `count` frames tracked from the clip's start, each what `at` gives its
/// time in seconds.
fn recorded(count: usize, at: impl Fn(f32) -> Option<TrackedFace>) -> Vec<Seen> {
    (0..count)
        .map(|i| {
            let seconds = i as f32 / TRACKED;
            Seen {
                seconds,
                face: at(seconds),
            }
        })
        .collect()
}

const BOTH: Parts = Parts {
    face: true,
    body: true,
};
const SPAN: Span = Span { from: 0.0, to: 3.0 };

fn follow(cast: &Cast, seen: &[Seen], parts: Parts) -> Result<(Made, f32), EditorError> {
    let seconds = seen.len() as f32 / TRACKED;
    video(cast, seen, seconds, parts, None, None, SPAN)
}

/// The lane on `control`, read at every frame of the clip.
fn played(made: &Made, control: &str) -> Vec<f32> {
    let lane = made
        .lanes
        .iter()
        .find(|l| l.control.as_deref() == Some(control))
        .unwrap_or_else(|| panic!("no lane on {control}"));
    (0..made.length)
        .map(|frame| {
            let keys = &lane.keyframes;
            let after = keys.iter().position(|k| k.frame >= frame);
            match after {
                Some(0) => keys[0].value,
                Some(i) => {
                    let (a, b) = (&keys[i - 1], &keys[i]);
                    let t = (frame - a.frame) as f32 / (b.frame - a.frame) as f32;
                    a.value + (b.value - a.value) * t
                }
                None => keys.last().unwrap().value,
            }
        })
        .collect()
}

#[test]
fn a_face_writes_only_the_controls_the_model_maps() {
    let cast = Cast::of(&figure(true));
    // Facing a little to the left of the camera, then turning further left
    // from 1.6 s to 2.6 s, smiling, mouth open, with a blink at 2.5 s.
    let seen = recorded(90, |t| {
        let blink = if (2.5..2.6).contains(&t) { 1.0 } else { 0.0 };
        Some(face(
            &[
                ("mouthSmileLeft", 0.6),
                ("mouthSmileRight", 0.6),
                ("jawOpen", 0.7),
                ("eyeBlinkLeft", blink),
                ("eyeBlinkRight", blink),
            ],
            0.3 + ((t - 1.6) / 1.0).clamp(0.0, 1.0) * 0.6,
            0.0,
        ))
    });
    let (made, tracked) = follow(&cast, &seen, BOTH).unwrap();
    assert_eq!(tracked, 1.0);
    assert_eq!(made.name, "video");
    assert_eq!(made.timestep, 1.0 / RATE);
    assert_eq!(made.length, 181, "three seconds on the 60 Hz clock");
    let mut controls: Vec<&str> = made
        .lanes
        .iter()
        .map(|l| l.control.as_deref().unwrap())
        .collect();
    controls.sort_unstable();
    assert_eq!(
        controls,
        ["eye_left_open", "eye_right_open", "head_yaw", "mouth_smile"]
    );
    assert!(controls.iter().all(|c| MAPPED.contains(c)));

    let yaw = played(&made, "head_yaw");
    assert!(yaw[90].abs() < 0.01, "where the face is held most is ahead");
    assert!(
        (yaw[180] - 0.6).abs() < 0.03,
        "the turn ends at {}",
        yaw[180]
    );
    assert!(
        yaw.windows(2).all(|w| w[1] >= w[0] - 1e-4),
        "a turn one way"
    );
    let open = played(&made, "eye_left_open");
    let shut = open.iter().copied().fold(f32::MAX, f32::min);
    assert!(shut < -0.9, "the blink closes the eye to {shut}");
    assert!(
        made.marks.iter().any(|m| m.label.starts_with("head_yaw")),
        "{:?}",
        made.marks
    );
    let note = made.note.unwrap();
    assert!(note.contains("a face in 90 of 90 frames (100%)"), "{note}");
}

#[test]
fn a_sweep_takes_few_keys_and_jitter_is_steadied() {
    let cast = Cast::of(&figure(true));
    let sweep = recorded(90, |t| Some(face(&[], (t * 2.0).sin() * 0.8, 0.0)));
    let (made, _) = follow(&cast, &sweep, BOTH).unwrap();
    let lane = made
        .lanes
        .iter()
        .find(|l| l.control.as_deref() == Some("head_yaw"))
        .unwrap();
    assert!(
        lane.keyframes.len() <= 24,
        "three seconds of a sweep took {} keys",
        lane.keyframes.len()
    );

    let jitter = recorded(90, |t| {
        let i = (t * TRACKED).round() as i32;
        Some(face(&[], 0.4 + if i % 2 == 0 { 0.1 } else { -0.1 }, 0.0))
    });
    let (made, _) = follow(&cast, &jitter, BOTH).unwrap();
    let settled = &played(&made, "head_yaw")[60..];
    let (low, high) = settled
        .iter()
        .fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    assert!(
        high - low < 0.08,
        "a jitter of 0.2 is left {} wide",
        high - low
    );
}

#[test]
fn a_dropped_frame_is_bridged_and_a_long_loss_eases_to_rest() {
    let cast = Cast::of(&figure(true));
    let smiling = || {
        Some(face(
            &[("mouthSmileLeft", 0.8), ("mouthSmileRight", 0.8)],
            0.0,
            0.0,
        ))
    };
    let seen = recorded(120, |t| {
        let i = (t * TRACKED).round() as usize;
        if i == 30 || (60..90).contains(&i) {
            None
        } else {
            smiling()
        }
    });
    let (made, tracked) = follow(&cast, &seen, BOTH).unwrap();
    assert!((tracked - 89.0 / 120.0).abs() < 1e-6);
    let smile = played(&made, "mouth_smile");
    assert!(smile[60] > 0.75, "a dropped frame reads {}", smile[60]);
    assert!(smile[178] < 0.1, "a second lost reads {}", smile[178]);
    assert!(
        smile[238] > 0.75,
        "the face found again reads {}",
        smile[238]
    );
}

#[test]
fn a_video_mostly_without_a_face_is_refused() {
    let cast = Cast::of(&figure(true));
    let seen = recorded(10, |t| (t < 0.13).then(|| face(&[], 0.2, 0.0)));
    let Err(EditorError::BadRequest(why)) = follow(&cast, &seen, BOTH) else {
        panic!("a video with a face in 4 of 10 frames is followed");
    };
    assert!(why.contains("4 of the video's 10 frames (40%)"), "{why}");
    assert!(follow(&cast, &[], BOTH).is_err());
}

#[test]
fn the_body_moves_with_the_heads_travel_and_only_when_asked() {
    let mut model = figure(true);
    catchlight_extension_humanoid::authoring::map(
        &mut model,
        "body_move_x",
        &ParamId::new("arm").unwrap(),
        Some([-1.0, 0.0, 1.0]),
        ControlNames::StandardOnly,
    )
    .unwrap();
    let cast = Cast::of(&model);
    // Still for two seconds, then a step and a turn to the performer's left.
    let seen = recorded(90, |t| {
        let x = if t < 2.0 { 0.0 } else { FULL_BODY_MOVE / 2.0 };
        Some(face(&[], if t < 2.0 { 0.0 } else { 0.3 }, x))
    });
    let body = Parts {
        face: false,
        body: true,
    };
    let (made, _) = follow(&cast, &seen, body).unwrap();
    let controls: Vec<&str> = made
        .lanes
        .iter()
        .filter_map(|l| l.control.as_deref())
        .collect();
    assert_eq!(controls, ["body_move_x"]);
    let moved = played(&made, "body_move_x");
    assert!(moved[100].abs() < 0.01 && (moved[180] - 0.5).abs() < 0.05);
    assert!(control("body_move_x").is_some());

    let face_only = Parts {
        face: true,
        body: false,
    };
    let (made, _) = follow(&cast, &seen, face_only).unwrap();
    assert!(
        made.lanes
            .iter()
            .all(|l| l.control.as_deref() != Some("body_move_x"))
    );
}

#[test]
fn lip_sync_writes_visemes_over_the_tracked_mouth() {
    let cast = Cast::of(&figure(true));
    let seen = recorded(60, |_| {
        Some(face(
            &[("mouthSmileLeft", 0.3), ("mouthSmileRight", 0.3)],
            0.0,
            0.0,
        ))
    });
    let voice = vowels();
    let span = Span { from: 1.0, to: 3.0 };
    let (made, _) = video(&cast, &seen, 2.0, BOTH, Some(&voice), Some("Hello"), span).unwrap();
    assert_eq!(made.title, "Hello");
    assert!(made.lanes.iter().any(|l| l.viseme.is_some()));
    assert!(
        made.lanes
            .iter()
            .any(|l| l.control.as_deref() == Some("mouth_smile"))
    );
    let note = made.note.unwrap();
    assert!(
        note.starts_with("Follows a reference video from 1.0 to 3.0 s"),
        "{note}"
    );
    assert!(note.contains("Lip sync plays"), "{note}");
}
