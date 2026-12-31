use std::sync::Arc;

use catchlight_core::formats::clm::{ClmIndices, ClmMesh};
use catchlight_core::{
    BindingKey, BindingTarget, Model, ModelNode, ModelNodeKind, ModelParam, ModelPart, Name,
    NodeId, ParamId, ScalarTarget,
};
use catchlight_editor_protocol::{ExpressionCue, StandardClip};
use catchlight_extension_expressions::{Group, LIP_SYNC_VISEMES, Setting};
use catchlight_extension_humanoid::Zone;
use catchlight_extension_humanoid::authoring::{ControlNames, MarkKeys};
use catchlight_player::Voice;

use super::*;
use crate::EditorError;

fn rect(min: [f32; 2], max: [f32; 2]) -> ClmMesh {
    ClmMesh {
        verts: vec![
            min[0], min[1], max[0], min[1], max[0], max[1], min[0], max[1],
        ],
        uvs: vec![],
        indices: ClmIndices::U16(vec![0, 1, 2, 0, 2, 3]),
        origin: [0.0, 0.0],
    }
}

fn nid(id: &str) -> NodeId {
    NodeId::new(id).unwrap()
}

fn pid(id: &str) -> ParamId {
    ParamId::new(id).unwrap()
}

/// The controls [`figure`] maps.
pub const MAPPED: [&str; 5] = [
    "head_yaw",
    "eye_left_open",
    "eye_right_open",
    "shoulder_left_swing",
    "mouth_smile",
];

/// A body from y 0 to 8 with a left arm beside it, and in a `top` group a
/// head from 8 to 10 under hair to 10.5, which `turn` slides a unit either
/// way. It maps [`MAPPED`], the eyes only to close, and has the expression
/// `happy` and the visemes `aa` and those lip sync plays. With `head`, the
/// `top` group is marked as the head.
pub fn figure(head: bool) -> Model {
    catchlight_core::extension::register_official::<Humanoid>().ok();
    let mut model = Model::new();
    let root = model.root().unwrap().clone();
    for (id, min, max, default) in [
        ("turn", -1.0, 1.0, 0.0),
        ("lid", 0.0, 1.0, 1.0),
        ("arm", -1.0, 1.0, 0.0),
        ("smile", -1.0, 1.0, 0.0),
    ] {
        model
            .add_param_with_id(
                pid(id),
                ModelParam::new(Name::truncated(id), min, max, default),
            )
            .unwrap();
    }
    model
        .add_node_with_id(
            nid("top"),
            &root,
            ModelNode::new("top", ModelNodeKind::Group),
        )
        .unwrap();
    for (name, parent, min, max, slide) in [
        ("body", root.clone(), [-3.0, 0.0], [3.0, 8.0], 0.0),
        ("arm-l", root.clone(), [3.0, 4.0], [4.0, 8.0], 0.0),
        ("head", nid("top"), [-1.0, 8.0], [1.0, 10.0], 1.0),
        ("hair", nid("top"), [-1.2, 9.5], [1.2, 10.5], 1.0),
    ] {
        let id = nid(name);
        model
            .add_node_with_id(
                id.clone(),
                &parent,
                ModelNode::new(name, ModelNodeKind::Part(ModelPart::new(rect(min, max)))),
            )
            .unwrap();
        if slide != 0.0 {
            let key = BindingKey::new(pid("turn"), id, BindingTarget::Scalar(ScalarTarget::Tx));
            model
                .add_binding_with_positions(&key, vec![vec![0.0, 0.5, 1.0]])
                .unwrap();
            for (cell, value) in [(0, -slide), (1, 0.0), (2, slide)] {
                model.set_binding_key(&key, [cell, 0], value).unwrap();
            }
        }
    }
    use catchlight_extension_humanoid::authoring as humanoid;
    for (control, param, stops) in [
        ("head_yaw", "turn", [-1.0, 0.0, 1.0]),
        ("eye_left_open", "lid", [0.0, 1.0, 1.0]),
        ("eye_right_open", "lid", [0.0, 1.0, 1.0]),
        ("shoulder_left_swing", "arm", [-1.0, 0.0, 1.0]),
        ("mouth_smile", "smile", [-1.0, 0.0, 1.0]),
    ] {
        humanoid::map(
            &mut model,
            control,
            &pid(param),
            Some(stops),
            None,
            ControlNames::AllowNonstandard,
        )
        .unwrap();
    }
    if head {
        humanoid::mark_zone(
            &mut model,
            Zone::Head.name(),
            &[nid("top")],
            MarkKeys::StandardOrCustom,
        )
        .unwrap();
    }
    use catchlight_extension_expressions::authoring as expressions;
    let smile = |v: f32| vec![Setting::control("mouth_smile", v)];
    expressions::set(
        &mut model,
        Group::Expression,
        "happy",
        smile(0.8),
        ControlNames::StandardOnly,
    )
    .unwrap();
    for viseme in std::iter::once("aa").chain(LIP_SYNC_VISEMES) {
        expressions::set(
            &mut model,
            Group::Viseme,
            viseme,
            smile(0.2),
            ControlNames::StandardOnly,
        )
        .unwrap();
    }
    model
}

/// Two seconds of a voiced vowel at 16 kHz, rising and falling in
/// syllables: harmonics of 140 Hz shaped by an /a/'s formants.
pub fn vowels() -> Voice {
    let rate = 16_000;
    let samples: Vec<f32> = (0..2 * rate)
        .map(|i| {
            let t = i as f32 / rate as f32;
            let syllable = (std::f32::consts::PI * 4.0 * t).sin().abs();
            let voiced: f32 = (1..40)
                .map(|h| {
                    let f = 140.0 * h as f32;
                    let formant =
                        |centre: f32, width: f32| 1.0 / (1.0 + ((f - centre) / width).powi(2));
                    (formant(800.0, 120.0) + 0.6 * formant(1200.0, 150.0))
                        * (std::f32::consts::TAU * f * t).sin()
                })
                .sum();
            0.2 * syllable * voiced
        })
        .collect();
    Voice {
        sample_rate: rate,
        channels: 1,
        samples: Arc::from(samples),
    }
}

fn controls(made: &Made) -> Vec<&str> {
    made.lanes
        .iter()
        .filter_map(|l| l.control.as_deref())
        .collect()
}

fn lane<'a>(made: &'a Made, control: &str) -> &'a ClipLane {
    made.lanes
        .iter()
        .find(|l| l.control.as_deref() == Some(control))
        .unwrap()
}

/// What `made` gives `control` at `mark`, straight between its keys.
fn at(made: &Made, control: &str, mark: &ClipMark) -> f32 {
    let frame = (mark.time * RATE).round() as u32;
    let keys = &lane(made, control).keyframes;
    let next = keys.iter().position(|k| k.frame >= frame).unwrap();
    let (a, b) = (&keys[next.saturating_sub(1)], &keys[next]);
    let share = (frame - a.frame) as f32 / (b.frame - a.frame).max(1) as f32;
    a.value + (b.value - a.value) * share
}

#[test]
fn each_standard_clip_plays_only_what_the_model_has() {
    let cast = Cast::of(&figure(true));
    for which in StandardClip::ALL {
        let Ok(made) = standard(&cast, which) else {
            continue;
        };
        assert_eq!(made.name, which.name());
        for lane in &made.lanes {
            match (&lane.control, &lane.expression, &lane.viseme) {
                (Some(control), None, None) => {
                    assert!(MAPPED.contains(&control.as_str()), "{which:?}: {control}");
                }
                (None, Some(expression), None) => assert_eq!(expression, "happy"),
                (None, None, Some(viseme)) => {
                    assert!(viseme == "aa" || LIP_SYNC_VISEMES.contains(&viseme.as_str()));
                }
                other => panic!("{which:?}: {other:?}"),
            }
        }
        for eye in ["eye_left_open", "eye_right_open"] {
            if let Some(lane) = made
                .lanes
                .iter()
                .find(|l| l.control.as_deref() == Some(eye))
            {
                assert!(
                    lane.keyframes.iter().all(|k| k.value <= 0.0),
                    "{which:?}: an eye mapped only to close is never opened wide"
                );
            }
        }
    }
    assert_eq!(
        standard(&cast, StandardClip::Motion),
        Err("the model has no motion responses".to_owned())
    );
    assert_eq!(
        controls(&standard(&cast, StandardClip::Head).unwrap()),
        ["head_yaw"]
    );
    assert_eq!(
        standard(&cast, StandardClip::Expressions).unwrap().marks[0].label,
        "happy"
    );
}

#[test]
fn the_body_takes_each_arm_to_both_extremes_and_marks_them() {
    let body = standard(&Cast::of(&figure(true)), StandardClip::Body).unwrap();
    assert_eq!(controls(&body), ["shoulder_left_swing"]);
    let values: Vec<f32> = lane(&body, "shoulder_left_swing")
        .keyframes
        .iter()
        .map(|k| k.value)
        .collect();
    assert!(
        values.contains(&-1.0) && values.contains(&1.0),
        "{values:?}"
    );
    let marked: Vec<&str> = body.marks.iter().map(|m| m.label.as_str()).collect();
    assert!(marked.contains(&"shoulder_left_swing -1"), "{marked:?}");
    assert!(marked.contains(&"shoulder_left_swing +1"), "{marked:?}");
    assert!(
        marked.contains(&"arms raised (shoulder_left_swing -1)"),
        "{marked:?}"
    );
    let end = (body.length - 1) as f32 * body.timestep;
    assert!(body.marks.iter().all(|m| m.time > 0.0 && m.time < end));
}

#[test]
fn a_blink_is_marked_where_the_eyes_are_shut() {
    let eyes = standard(&Cast::of(&figure(true)), StandardClip::Eyes).unwrap();
    let blinks = eyes.marks.iter().filter(|m| m.label == "blink");
    let shut: Vec<f32> = blinks.map(|m| at(&eyes, "eye_left_open", m)).collect();
    assert_eq!(shut, [-1.0, -1.0]);
}

#[test]
fn smiling_and_sad_eyes_are_shown_open_and_then_shut() {
    let mut model = figure(true);
    let marked = |model: &Model| {
        let eyes = standard(&Cast::of(model), StandardClip::Eyes).unwrap();
        let marks = eyes.marks.iter();
        let shown: Vec<(String, [f32; 4])> = marks
            .filter(|m| m.label.starts_with("smiling") || m.label.starts_with("sad"))
            .map(|m| {
                let controls = [
                    "eye_left_smile",
                    "eye_right_smile",
                    "eye_left_open",
                    "eye_right_open",
                ];
                (m.label.clone(), controls.map(|c| at(&eyes, c, m)))
            })
            .collect();
        shown
    };
    assert_eq!(marked(&model), [], "it maps no smile of an eye");

    for eye in ["eye_left_smile", "eye_right_smile"] {
        catchlight_extension_humanoid::authoring::map(
            &mut model,
            eye,
            &pid("smile"),
            None,
            None,
            ControlNames::StandardOnly,
        )
        .unwrap();
    }
    let open = |end: &str| format!("eyes (eye_left_smile {end}, eye_right_smile {end})");
    let shut = "eyes, shut (eye_left_open -1, eye_right_open -1)";
    assert_eq!(
        marked(&model),
        [
            (format!("smiling {}", open("+1")), [1.0, 1.0, 0.0, 0.0]),
            (format!("smiling {shut}"), [1.0, 1.0, -1.0, -1.0]),
            (format!("sad {}", open("-1")), [-1.0, -1.0, 0.0, 0.0]),
            (format!("sad {shut}"), [-1.0, -1.0, -1.0, -1.0]),
        ]
    );
}

#[test]
fn a_glance_goes_as_far_on_a_model_whose_eyes_hold_their_aim() {
    use catchlight_extension_humanoid::{HeadGaze, authoring};
    let mut model = figure(true);
    let aside = "eye_left_gaze_x";
    authoring::map(
        &mut model,
        aside,
        &pid("arm"),
        None,
        None,
        ControlNames::AllowNonstandard,
    )
    .unwrap();
    let ends = |model: &Model| {
        let idle = standard(&Cast::of(model), StandardClip::Idle).unwrap();
        let values = lane(&idle, aside).keyframes.iter().map(|k| k.value);
        [
            values.clone().fold(0.0, f32::min),
            values.fold(0.0, f32::max),
        ]
    };
    let from_the_head = ends(&model);
    model
        .extension_mut::<Humanoid>()
        .unwrap()
        .set_head_gaze(Some(HeadGaze {
            yaw: [-0.5, 0.5],
            pitch: [-0.3, 0.3],
        }));
    for (held, plain) in ends(&model).into_iter().zip(from_the_head) {
        assert!(plain.abs() > 0.3, "{plain}");
        let degrees = held * HeadGaze::FULL;
        assert!((degrees - plain * 30.0).abs() < 1e-3, "{degrees}");
    }
}

#[test]
fn cameras_frame_the_head_for_the_face_and_the_whole_figure_for_the_body() {
    // Marked, or found as what the head turn carries, the head is the top
    // group: x -1.2 to 1.2, y 8 to 10.5.
    for marked in [true, false] {
        let cast = Cast::of(&figure(marked));
        let face = standard(&cast, StandardClip::Eyes).unwrap().camera;
        assert_eq!(face.len(), 1);
        assert!((face[0].center[0]).abs() < 1e-4, "{face:?}");
        assert!((face[0].center[1] - 9.25).abs() < 1e-4, "{face:?}");
        assert!((face[0].height - 2.5 * 1.15).abs() < 1e-3, "{face:?}");
        let body = standard(&cast, StandardClip::Body).unwrap().camera;
        assert!((body[0].center[0] - 0.5).abs() < 1e-4, "{body:?}");
        assert!((body[0].center[1] - 5.25).abs() < 1e-4, "{body:?}");
        assert!(body[0].height >= 10.5, "{body:?}");
    }
    let rest = standard(&Cast::of(&figure(true)), StandardClip::Rest).unwrap();
    assert_eq!(
        rest.camera.len(),
        3,
        "the full body, then a cut to the face"
    );
    assert!(rest.camera[2].height < rest.camera[0].height);
}

#[test]
fn a_marked_face_frames_the_face_clips() {
    use catchlight_extension_humanoid::authoring as humanoid;
    let mut model = figure(true);
    humanoid::mark_zone(
        &mut model,
        Zone::Face.name(),
        &[nid("head")],
        MarkKeys::StandardOrCustom,
    )
    .unwrap();
    // The head part alone, without the hair: x -1 to 1, y 8 to 10.
    let face = standard(&Cast::of(&model), StandardClip::Eyes)
        .unwrap()
        .camera;
    assert!((face[0].center[1] - 9.0).abs() < 1e-4, "{face:?}");
    assert!((face[0].height - 2.0 * 1.15).abs() < 1e-3, "{face:?}");
}

#[test]
fn the_same_model_makes_the_same_clips() {
    let model = figure(false);
    let again = Model::from_clm_bytes(&model.to_clm_bytes().unwrap()).unwrap();
    let (a, b) = (Cast::of(&model), Cast::of(&again));
    for which in StandardClip::ALL {
        assert_eq!(standard(&a, which), standard(&b, which), "{which:?}");
    }
    assert_eq!(
        uses::made(&a, None, None).unwrap(),
        uses::made(&b, None, None).unwrap()
    );
}

#[test]
fn a_talk_clip_writes_the_visemes_lip_sync_hears_and_the_expressions_asked() {
    let cast = Cast::of(&figure(true));
    let voice = vowels();
    let cues = [ExpressionCue {
        name: "happy".into(),
        from: 0.5,
        to: None,
        weight: Some(0.7),
    }];
    let made = talk(&cast, &voice, None, Some("ah ah ah"), &cues).unwrap();
    assert_eq!(made.title, "Talking");
    assert_eq!(made.note.as_deref(), Some("Says: ah ah ah"));
    let seconds = made.length as f32 * made.timestep;
    assert!(
        (seconds - voice.duration() - talk::TAIL).abs() < 0.05,
        "{seconds} s for {} s of sound",
        voice.duration()
    );
    assert!(
        made.marks.iter().any(|m| m.label.starts_with("says ")),
        "{:?}",
        made.marks
    );
    let spoken: Vec<&ClipLane> = made.lanes.iter().filter(|l| l.viseme.is_some()).collect();
    assert!(!spoken.is_empty());
    for lane in &spoken {
        let name = lane.viseme.as_deref().unwrap();
        assert!(LIP_SYNC_VISEMES.contains(&name), "{name}");
    }
    assert!(
        spoken
            .iter()
            .flat_map(|l| &l.keyframes)
            .any(|k| k.value > 0.3),
        "the mouth opens"
    );
    let happy = made
        .lanes
        .iter()
        .find(|l| l.expression.as_deref() == Some("happy"))
        .unwrap();
    assert!(happy.keyframes.iter().any(|k| (k.value - 0.7).abs() < 1e-6));

    let unknown = [ExpressionCue {
        name: "smug".into(),
        ..cues[0].clone()
    }];
    assert!(matches!(
        talk(&cast, &voice, None, None, &unknown),
        Err(EditorError::BadRequest(why)) if why.contains("happy")
    ));
}

#[test]
fn a_use_clip_runs_as_long_as_asked_or_as_its_sound() {
    let cast = Cast::of(&figure(true));
    let used = uses::made(&cast, Some(8.0), None).unwrap();
    assert_eq!(used.length, 8 * 60 + 1);
    assert!(used.lanes.iter().any(|l| l.viseme.is_some()), "it talks");
    assert!(
        used.lanes
            .iter()
            .any(|l| l.expression.as_deref() == Some("happy"))
    );
    let voice = vowels();
    let spoken = uses::made(&cast, Some(30.0), Some(&voice)).unwrap();
    assert!((spoken.length as f32 / 60.0 - voice.duration() - 0.5).abs() < 0.05);
    // Its last blink is over by then, wherever it falls.
    for n in 40..200 {
        let seconds = n as f32 * 0.05;
        let used = uses::made(&cast, Some(seconds), None).unwrap();
        let frames = (seconds * RATE).round() as u32;
        assert_eq!(used.length, frames + 1, "{seconds} s");
    }
    assert!(uses::made(&cast, Some(f32::NAN), None).is_err());
}
