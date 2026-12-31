#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

use std::path::Path;

use catchlight_extension_animations::{Animations, Clip};
use catchlight_player::Playback;

fn lan() -> Playback {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan.clm");
    Playback::from_clm(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn a_file_is_posed_and_measured_without_an_editor() {
    let mut playback = lan();
    let bounds = playback.bounds().unwrap();
    assert!(bounds.min.x < bounds.max.x && bounds.min.y < bounds.max.y);
    assert!(playback.zone_bounds("full_body").is_some());
    assert!(playback.zone_bounds("no such zone").is_none());

    let params = playback.params();
    let param = params.iter().find(|p| p.min < p.max).unwrap();
    assert!(playback.set_param(&param.id, param.max));
    assert_eq!(playback.param_value(&param.id), Some(param.max));
    assert!(!playback.play("no such clip"));
}

#[test]
fn a_file_that_is_not_a_model_is_refused() {
    assert!(Playback::from_clm(b"not a model").is_err());
}

#[test]
fn a_held_puppet_stops_its_clip_and_keeps_its_own_pause() {
    let mut playback = Playback::new();
    let clip = Clip {
        name: "wave".to_owned(),
        timestep: 0.1,
        length: 11,
        lead_in: None,
        lead_out: None,
        lanes: Vec::new(),
    };
    playback.update_model(|model| {
        *model.extension_or_default::<Animations>().unwrap() = Animations::from_clips([clip]);
    });
    assert_eq!(playback.clips(), ["wave"]);
    assert!(playback.play("wave"));

    playback.set_motion_paused(true);
    assert!(playback.playing().is_some());
    playback.set_held(true);
    assert!(playback.playing().is_none());
    playback.set_held(false);
    assert!(playback.motion_paused() && !playback.motion_running());
}

/// The value of the param the model maps `control` onto.
fn mapped(playback: &Playback, control: &str) -> f32 {
    let mapping = playback
        .model()
        .extension::<catchlight_extension_humanoid::Humanoid>()
        .unwrap()
        .mapping(control)
        .unwrap();
    value(playback, &mapping.param)
}

/// A param's value, which is its default while nothing has posed it.
fn value(playback: &Playback, id: &catchlight_core::ParamId) -> f32 {
    let default = || {
        playback
            .params()
            .iter()
            .find(|p| &p.id == id)
            .unwrap()
            .default
    };
    playback.param_value(id).unwrap_or_else(default)
}

/// Ticks at 60 Hz until the puppet stops moving; the seconds that took.
fn settle(playback: &mut Playback) -> f32 {
    let mut seconds = 0.0;
    while playback.tick(1.0 / 60.0) {
        seconds += 1.0 / 60.0;
        assert!(seconds < 10.0, "still moving after ten seconds");
    }
    seconds
}

#[test]
fn queued_speech_blends_over_the_expression_on_the_next_tick() {
    let mut playback = lan();
    playback.set_motion_paused(true);
    assert!(playback.express(Some("surprised"), 1.0, 0.0, None));
    playback.tick(0.0);
    let opening = |pose: &Playback| mapped(pose, "mouth_open");
    let surprised = opening(&playback);
    playback.queue_viseme_weight("pp", Some(1.0));
    assert_eq!(opening(&playback), surprised);
    playback.tick(0.016);
    let closed = opening(&playback);
    assert!(closed < surprised);
    playback.queue_viseme_weight("pp", Some(0.5));
    playback.queue_viseme_weight("ae", Some(0.5));
    assert_eq!(opening(&playback), closed);
    playback.tick(0.016);
    assert!(opening(&playback) > closed);
    playback.queue_viseme_weight("ae", None);
    playback.queue_viseme_weight("pp", None);
    playback.tick(0.016);
    assert_eq!(opening(&playback), surprised);
}

#[test]
fn an_expression_is_shown_by_easing_into_it_and_out_of_the_last() {
    let mut playback = lan();
    playback.set_motion_paused(true);
    assert!(!playback.express(Some("no such expression"), 1.0, 0.3, None));
    assert!(!playback.tick(1.0 / 60.0), "nothing to ease");

    let expression = playback.expressions().into_iter().next().unwrap();
    let pose = |playback: &Playback| -> Vec<f32> {
        let params = playback.params();
        params.iter().map(|p| value(playback, &p.id)).collect()
    };
    let rest = pose(&playback);
    assert!(playback.express(Some(&expression), 1.0, 0.3, None));
    assert_eq!(pose(&playback), rest, "it starts from where the face was");
    assert!(playback.tick(0.15));
    let halfway = pose(&playback);
    assert_ne!(halfway, rest);
    let took = settle(&mut playback);
    assert!((0.1..0.2).contains(&took), "{took}");
    let shown = pose(&playback);
    assert_ne!(shown, halfway);
    assert!(playback.inputs().expressions.is_empty(), "not a live input");

    assert!(playback.express(None, 1.0, 0.3, None));
    settle(&mut playback);
    assert_eq!(pose(&playback), rest);
}

#[test]
fn the_eyes_and_head_turn_toward_a_point_beside_the_head() {
    let mut playback = lan();
    playback.set_motion_paused(true);
    let head = playback.zone_bounds("head").unwrap();
    let center = (head.min + head.max) * 0.5;
    let width = head.max.x - head.min.x;
    let rest = (
        mapped(&playback, "eye_left_gaze_x"),
        mapped(&playback, "head_yaw"),
    );

    let turned = |playback: &mut Playback, x: f32| {
        playback.look_at(Some(catchlight_core::Vec2::new(center.x + x, center.y)));
        settle(playback);
        (
            mapped(playback, "eye_left_gaze_x"),
            mapped(playback, "head_yaw"),
        )
    };
    let left = turned(&mut playback, 3.0 * width);
    let right = turned(&mut playback, -3.0 * width);
    assert_ne!(left.0, rest.0);
    assert_ne!(left.1, rest.1);
    assert!(
        (left.0 - rest.0) * (right.0 - rest.0) < 0.0
            && (left.1 - rest.1) * (right.1 - rest.1) < 0.0,
        "either side of ahead: {left:?} {rest:?} {right:?}"
    );

    playback.set_control("head_yaw", Some(0.0));
    assert_eq!(mapped(&playback, "head_yaw"), rest.1, "a live value wins");
    playback.set_control("head_yaw", None);
    playback.look_at(None);
    settle(&mut playback);
    assert_eq!(
        (
            mapped(&playback, "eye_left_gaze_x"),
            mapped(&playback, "head_yaw")
        ),
        rest
    );
}

#[test]
fn eyes_blink_only_when_asked_and_keep_the_puppet_moving() {
    let mut playback = lan();
    playback.set_motion_paused(true);
    let open = mapped(&playback, "eye_left_open");
    let shut = |playback: &mut Playback| {
        let mut most = 0.0_f32;
        for _ in 0..(8 * 60) {
            playback.tick(1.0 / 60.0);
            most = most.max((mapped(playback, "eye_left_open") - open).abs());
        }
        most
    };
    assert_eq!(shut(&mut playback), 0.0);
    playback.set_blinking(true);
    assert!(playback.tick(1.0 / 60.0));
    assert!(shut(&mut playback) > 0.0);
    playback.set_blinking(false);
    assert!(!playback.tick(1.0 / 60.0));
    assert_eq!(mapped(&playback, "eye_left_open"), open);
}

#[test]
fn the_posed_meshes_and_motion_responses_of_a_file_are_read() {
    let mut playback = lan();
    let bounds = playback.bounds().unwrap();
    let edges = playback.mesh_edges();
    assert!(edges.len() > 4 * 10_000 && edges.len().is_multiple_of(4));
    let within = edges.chunks(2).all(|at| {
        let at = catchlight_core::Vec2::new(at[0], at[1]);
        at.cmpge(bounds.min).all() && at.cmple(bounds.max).all()
    });
    assert!(within, "`bounds` holds every vertex of what is drawn");

    // Only what a rig of Lan cannot lose is asked of her: the art may be rigged again.
    let rest = playback.motion_responses();
    assert!(rest.iter().any(|response| response.origin.is_some()));
    for (index, response) in rest.iter().enumerate() {
        let id = &response.id;
        if let Some(parent) = &response.parent {
            let before = rest[..index].iter().any(|other| &other.id == parent);
            assert!(before, "{id} follows a response evaluated before it");
        }
        for at in [response.origin, response.anchor].into_iter().flatten() {
            assert!(bounds_hold(&bounds, at), "{id}");
        }
        assert_eq!((response.lag, response.output), (0.0, 0.0), "{id} at rest");
    }

    let head = playback.zone_bounds("head").unwrap();
    let beside =
        catchlight_core::Vec2::new(head.max.x + 3.0 * (head.max.x - head.min.x), head.min.y);
    playback.look_at(Some(beside));
    let swung = (0..30).any(|_| {
        playback.tick(1.0 / 60.0);
        let now = playback.motion_responses();
        now.iter()
            .zip(&rest)
            .any(|(now, rest)| now.output.abs() > 0.05 && now.anchor != rest.anchor)
    });
    assert!(swung, "a turning head swings the hair");
}

/// Whether a point is no further outside a box than its own size.
fn bounds_hold(bounds: &catchlight_core::geometry::Bounds2, at: catchlight_core::Vec2) -> bool {
    let size = bounds.max - bounds.min;
    at.cmpge(bounds.min - size).all() && at.cmple(bounds.max + size).all()
}

#[test]
fn a_mirrored_actor_looks_toward_the_pointer_on_its_motion_plane() {
    use catchlight_core::{Model, Vec2};
    use catchlight_extension_scene::{Cast, Layout, Scene};
    use catchlight_player::composition::Composition;
    use serde_json::json;
    let source = lan();
    let mut room = Model::new();
    let mut layout = Layout::default();
    layout.planes[0].parallax_depth = Some(-1.);
    let scene = Scene::new(&room, layout).unwrap();
    *room.extension_or_default::<Scene>().unwrap() = scene;
    let turn = |flip: bool, offset: f32| {
        let cast: Cast = serde_json::from_value(json!({
            "scene":"set", "placements":[{"id":"lan", "model":"lan","layer":"characters","flip_x":flip}],
            "shot":{"observer":[offset,0]}
        })).unwrap();
        let mut stage = Composition::new(
            cast,
            |key| {
                Some(if key == "set" {
                    room.clone()
                } else {
                    source.model().clone()
                })
            },
            1.,
        )
        .unwrap();
        let head = stage
            .framing(&["lan".into()], Some("head"), 1.)
            .unwrap()
            .unwrap();
        let size = Vec2::splat(500.);
        let point = stage
            .coordinates(Some("stage"), head.center + Vec2::X * 0.03, size, false)
            .unwrap();
        let p = stage.playback_mut("lan").unwrap();
        p.set_motion_paused(true);
        let rest = mapped(p, "eye_left_gaze_x");
        stage.look_at("lan", Some(point), size).unwrap();
        let p = stage.playback_mut("lan").unwrap();
        settle(p);
        mapped(p, "eye_left_gaze_x") - rest
    };
    let straight = turn(false, 0.);
    let mirrored = turn(true, 0.);
    assert!(straight * mirrored < 0.);
    assert_eq!(turn(true, 0.25), mirrored);
}

#[test]
fn two_placements_of_one_model_perform_independent_clips_and_speech() {
    use catchlight_core::{InterpolateMode, Model};
    use catchlight_extension_animations::{Keyframe, Lane, LaneTarget};
    use catchlight_extension_expressions::ShapeReader;
    use catchlight_player::composition::Composition;
    use serde_json::json;

    let mut source = lan();
    let turn = |name: &str, value| Clip {
        length: 61,
        lanes: vec![Lane::new(
            LaneTarget::Control("head_yaw".into()),
            InterpolateMode::Linear,
            vec![
                Keyframe {
                    frame: 0,
                    value: 0.0,
                },
                Keyframe { frame: 60, value },
            ],
        )],
        ..Clip::new(name)
    };
    source.update_model(|model| {
        *model.extension_or_default::<Animations>().unwrap() =
            Animations::from_clips([turn("left", -1.0), turn("right", 1.0)]);
    });
    let cast = serde_json::from_value(json!({
        "scene":"room",
        "placements":[
            {"id":"alice","model":"lan","layer":"characters","position":[-0.5,0]},
            {"id":"bob","model":"lan","layer":"characters","position":[0.5,0]}
        ]
    }))
    .unwrap();
    let mut stage = Composition::new(
        cast,
        |key| match key {
            "room" => Some(Model::new()),
            "lan" => Some(source.model().clone()),
            _ => None,
        },
        1.0,
    )
    .unwrap();

    let alice = stage.playback_mut("alice").unwrap();
    let rest = mapped(alice, "head_yaw");
    assert!(alice.play("left"));
    alice.set_viseme_weight("ae", Some(1.0));
    let open = mapped(alice, "mouth_open");
    let bob = stage.playback_mut("bob").unwrap();
    assert!(bob.play("right"));
    bob.set_viseme_weight("pp", Some(1.0));
    assert!(mapped(bob, "mouth_open") < open);

    let tone: Vec<f32> = (0..4096).map(|i| (i as f32 * 0.1).sin() * 0.5).collect();
    bob.push_voice(&tone, 16000.0, ShapeReader::Fitted);
    let speech = bob.voice().unwrap();
    assert!(speech.level > 0.0);
    let alice = stage.playback_mut("alice").unwrap();
    assert!(alice.voice().is_none());
    alice.push_voice(&[0.0; 4096], 16000.0, ShapeReader::Formants);
    stage.tick(0.25);
    let alice = stage.playback_mut("alice").unwrap();
    assert_eq!(alice.voice().unwrap().level, 0.0);
    let yaw = mapped(alice, "head_yaw") - rest;
    alice.clear_voice();
    alice.stop();
    assert_eq!(mapped(alice, "mouth_open"), open);
    stage.tick(0.25);
    let bob = stage.playback_mut("bob").unwrap();
    assert!(yaw * (mapped(bob, "head_yaw") - rest) < 0.0);
    assert_eq!(bob.voice().unwrap(), speech);
    let playing = bob.playing().unwrap();
    assert_eq!(playing.name, "right");
    assert_eq!(playing.time, 0.5);
    assert!(stage.playback_mut("alice").unwrap().playing().is_none());
    assert!(stage.playback_mut("").unwrap().voice().is_none());
}
