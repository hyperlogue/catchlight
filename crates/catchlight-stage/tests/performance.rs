#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

use catchlight_core::geometry::{Bounds2, EvaluatedGeometry};
use catchlight_core::{Model, ModelFormat, NodeId, Puppet, load_model};
use catchlight_extension_animations::{AnimationPlayer, LiveInputs, Rig};
use catchlight_extension_expressions::{EMOTIONS, Expressions, Group, LIP_SYNC_VISEMES, Target};
use catchlight_extension_humanoid::{ControlValues, HeadGaze, Humanoid, control};
use catchlight_stage::obs::Gpu;
use catchlight_stage::performance::Performance;
use catchlight_stage::shot::{Shot, Subject, Subjects};
use catchlight_wgpu::{CameraEasing, CameraTransition, Framing};
use glam::Vec2;

fn gpu() -> Gpu {
    pollster::block_on(Gpu::open(None)).unwrap().0
}

fn lan() -> Model {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/characters/lan.clm"
    );
    load_model(&std::fs::read(path).unwrap(), ModelFormat::Clm).unwrap()
}

fn drawn(performance: &mut Performance, inputs: &LiveInputs) -> Vec<u8> {
    let mut pixels = Vec::new();
    performance.draw(1.0 / 60.0, inputs).unwrap();
    performance.read(&mut pixels).unwrap();
    pixels
}

#[test]
fn a_live_control_moves_the_drawn_puppet() {
    let gpu = gpu();
    let mut performance = Performance::new(lan(), &gpu.device, &gpu.queue, 256, 384).unwrap();

    let rest = drawn(&mut performance, &LiveInputs::default());
    assert_eq!(rest.len(), 256 * 384 * 4);
    // The model at rest fills the frame's height and leaves its corners clear.
    assert_eq!(rest[3], 0);
    assert!(rest.as_chunks::<4>().0.iter().any(|px| px[3] == 255));

    let mut inputs = LiveInputs::default();
    inputs.controls.set("head_yaw", 1.0);
    let turned = drawn(&mut performance, &inputs);
    assert_ne!(rest, turned);
}

#[test]
fn eyes_that_hold_their_aim_stay_on_what_the_performer_looks_at() {
    let gpu = gpu();
    // Their eyes on the camera and their head turned from it.
    let tracked: ControlValues = [
        ("head_yaw", 0.6),
        ("eye_left_gaze_x", -0.6),
        ("eye_right_gaze_x", -0.6),
    ]
    .into_iter()
    .collect();
    let mut model = lan();
    for (head, gaze) in [
        (None, -0.6),
        (
            Some(HeadGaze {
                yaw: [-0.7, 0.7],
                pitch: [-0.4, 0.4],
            }),
            0.0,
        ),
    ] {
        let humanoid = model.extension_mut::<Humanoid>().unwrap();
        humanoid.set_head_gaze(head);
        let performance = Performance::new(model.clone(), &gpu.device, &gpu.queue, 32, 32).unwrap();
        let mut aimed = tracked.clone();
        performance.aim(&mut aimed);
        assert_eq!(aimed.get("eye_left_gaze_x"), Some(gaze));
        assert_eq!(aimed.get("eye_right_gaze_x"), Some(gaze));
        assert_eq!(aimed.get("head_yaw"), Some(0.6));
        assert_eq!(aimed.get("eye_left_gaze_y"), None);
    }
}

#[test]
fn the_initial_shot_uses_the_actual_render_size() {
    let gpu = gpu();
    let mut performance = Performance::new(lan(), &gpu.device, &gpu.queue, 0, 144).unwrap();
    assert_eq!(performance.size(), (1, 144));
    let initial = performance.framing();
    performance.frame(&Shot::default());
    assert_eq!(initial.height, performance.framing().height);
}

#[test]
fn a_camera_move_renders_the_intermediate_framing_and_retargets_from_it() {
    let gpu = gpu();
    let mut performance = Performance::new(lan(), &gpu.device, &gpu.queue, 256, 144).unwrap();
    let inputs = LiveInputs::default();
    let wide = performance.framing();
    let transition = CameraTransition {
        duration: std::time::Duration::from_secs(1),
        easing: CameraEasing::EaseOut,
    };
    let shot = Shot::of(Subject::Head).panned(Vec2::new(0.1, -0.1));
    let target = shot.framing(performance.subjects(), 256.0 / 144.0);
    assert!(performance.move_to_shot(&shot, transition));
    assert_eq!(performance.framing(), wide);
    performance.draw(0.25, &inputs).unwrap();
    let mid = transition.sample_fit(wide, target, 0.25);
    assert_eq!(performance.framing(), mid);
    let mut pixels = Vec::new();
    performance.read(&mut pixels).unwrap();

    assert!(performance.move_to_framing(wide, transition));
    assert!(!performance.move_to_framing(Framing::centered(f32::NAN), transition));
    performance.draw(0.5, &inputs).unwrap();
    assert_eq!(performance.framing(), transition.sample(mid, wide, 0.5));
    let mut returned = Vec::new();
    performance.read(&mut returned).unwrap();
    assert_ne!(pixels, returned);

    performance.set_framing(mid);
    performance.draw(0.0, &inputs).unwrap();
    performance.read(&mut returned).unwrap();
    assert_eq!(pixels, returned);
    performance.draw(1.0, &inputs).unwrap();
    assert_eq!(performance.framing(), mid);
}

#[test]
fn a_move_lands_on_the_requested_head_shot_before_following_the_turned_head() {
    let gpu = gpu();
    let mut performance = Performance::new(lan(), &gpu.device, &gpu.queue, 256, 256).unwrap();
    let shot = Shot::of(Subject::Head);
    let target = shot.framing(performance.subjects(), 1.0);
    let mut turned = LiveInputs::default();
    turned.controls.set("head_yaw", 1.0);
    assert!(performance.move_to_shot(&shot, CameraTransition::default()));
    performance.draw(1.2, &turned).unwrap();
    assert_eq!(performance.framing(), target);
    performance.draw(0.0, &turned).unwrap();
    assert_eq!(performance.framing(), target);
    performance.draw(0.3, &turned).unwrap();
    assert_ne!(performance.framing().center, target.center);
    assert_eq!(performance.framing().height, target.height);
}

#[test]
fn a_head_shot_fills_a_resized_frame_with_lans_face() {
    let gpu = gpu();
    let mut performance = Performance::new(lan(), &gpu.device, &gpu.queue, 256, 144).unwrap();
    let full = performance.framing();
    performance.resize(144, 256);
    performance.frame(&Shot::of(Subject::Head));
    let head = performance.framing();
    assert!(head.height < full.height / 2.0, "{head:?} against {full:?}");

    let frame = drawn(&mut performance, &LiveInputs::default());
    assert_eq!(frame.len(), 144 * 256 * 4);
    let alpha = |x: usize, y: usize| frame.as_chunks::<4>().0[y * 144 + x][3];
    // Her face covers the middle; the head shot's margin leaves the top
    // corners clear.
    assert_eq!(alpha(72, 128), 255);
    assert_eq!(alpha(0, 0), 0);
    assert_eq!(alpha(143, 0), 0);
}

#[test]
fn a_head_shot_follows_her_head_as_she_tilts_it_and_keeps_its_size() {
    let gpu = gpu();
    let mut performance = Performance::new(lan(), &gpu.device, &gpu.queue, 256, 256).unwrap();
    performance.frame(&Shot::of(Subject::Head));
    let mut tilted = LiveInputs::default();
    tilted.controls.set("head_roll", 1.0);
    let run = |performance: &mut Performance, inputs: &LiveInputs, frames: u32| {
        for _ in 0..frames {
            performance.draw(1.0 / 60.0, inputs).unwrap();
        }
        performance.framing()
    };
    let rest = run(&mut performance, &LiveInputs::default(), 30);
    let pixel = rest.height / 256.0;

    // A frame later the camera has barely begun to move.
    let started = run(&mut performance, &tilted, 1);
    let settled = run(&mut performance, &tilted, 120);
    let moved = settled.center - rest.center;
    assert!(
        moved.length() > 3.0 * pixel,
        "the head shot moved {moved} for a tilted head"
    );
    assert!((started.center - rest.center).length() < moved.length() / 4.0);
    assert_eq!(settled.height, rest.height);

    // Two seconds in, the camera has all but reached her tilted head.
    performance.draw(10.0, &tilted).unwrap();
    let reached = performance.framing();
    assert!(
        settled.center.distance(reached.center) < moved.length() / 50.0,
        "settled at {} short of {}",
        settled.center,
        reached.center
    );

    // Where her head lies tilted, measured apart from the performance.
    let model = lan();
    let mut puppet = Puppet::new(&model);
    let mut player = AnimationPlayer::default();
    for _ in 0..2 {
        player.advance_with(&mut puppet, 10.0, Rig::of(&model), &tilted);
        puppet.tick(&model, 10.0);
    }
    let geometry = EvaluatedGeometry::new(&model, &puppet).unwrap();
    let head = Subjects::measure_one(&model, &geometry, &Subject::Head)
        .unwrap()
        .unwrap();
    let head = (head.min + head.max) / 2.0;
    let at_rest = performance.subjects().head.unwrap();
    assert!(
        reached.center.distance(head) < pixel,
        "framed {} for her tilted head at {head}",
        reached.center
    );
    assert!(head.distance((at_rest.min + at_rest.max) / 2.0) > 3.0 * pixel);
}

#[test]
fn only_an_authors_own_zones_are_offered_and_one_is_framed_and_followed() {
    let gpu = gpu();
    let mut model = lan();
    let humanoid = model.extension_or_default::<Humanoid>().unwrap();
    let face = || [NodeId::new("mg-face").unwrap()];
    humanoid.set_zone("mystudio.face", face());
    humanoid.set_zone("face", face());
    let mut performance = Performance::new(model, &gpu.device, &gpu.queue, 256, 256).unwrap();
    let custom: Vec<_> = performance.subjects().custom.keys().cloned().collect();
    assert_eq!(custom, ["mystudio.face".into()]);

    let full = performance.framing();
    performance.frame(&Shot::of(Subject::Custom("mystudio.face".into())));
    performance.draw(0.0, &LiveInputs::default()).unwrap();
    let rest = performance.framing();
    assert!(rest.height < full.height / 2.0, "{rest:?} against {full:?}");
    let mut turned = LiveInputs::default();
    turned.controls.set("head_yaw", 1.0);
    for _ in 0..120 {
        performance.draw(1.0 / 60.0, &turned).unwrap();
    }
    let moved = performance.framing();
    assert!(moved.center.distance(rest.center) > rest.height / 64.0);
    assert_eq!(moved.height, rest.height);
}

/// Lan drawn square, framed on her face or on the whole of her, with the
/// controls she maps held at neutral unless a frame says otherwise. The
/// held neutrals undo what the previous frame set, as tracking does by
/// sending every control each frame.
struct Lan {
    performance: Performance,
    neutral: LiveInputs,
    framing: Framing,
}

const SIDE: u32 = 384;

impl Lan {
    fn new(model: Model, gpu: &Gpu) -> Self {
        let mut neutral = LiveInputs::default();
        if let Ok(humanoid) = model.extension::<Humanoid>() {
            for (name, _) in humanoid.mappings() {
                neutral.controls.set(name, 0.0);
            }
        }
        let mut performance = Performance::new(model, &gpu.device, &gpu.queue, SIDE, SIDE).unwrap();
        let framing = performance.framing();
        // Held still, so a changed pixel is a moved puppet.
        performance.set_framing(framing);
        Self {
            performance,
            neutral,
            framing,
        }
    }

    fn frame_face(&mut self) {
        let face = part_bounds(self.performance.model(), &["face-out"]);
        self.framing = Framing {
            center: (face.min + face.max) / 2.0,
            height: (face.max.y - face.min.y) * 1.1,
        };
        self.performance.set_framing(self.framing);
    }

    /// Drawn without advancing time, so motion responses hold still and only
    /// the inputs move her.
    fn draw(&mut self, inputs: impl FnOnce(&mut LiveInputs)) -> Vec<u8> {
        let mut live = self.neutral.clone();
        inputs(&mut live);
        let mut pixels = Vec::new();
        self.performance.draw(0.0, &live).unwrap();
        self.performance.read(&mut pixels).unwrap();
        pixels
    }

    fn rest(&mut self) -> Vec<u8> {
        self.draw(|_| {})
    }

    /// The world-space centres of the pixels that differ between two frames by
    /// more than the rounding of a texture that slides under them.
    fn changed(&self, a: &[u8], b: &[u8]) -> Vec<Vec2> {
        let Framing { center, height } = self.framing;
        let per_pixel = height / SIDE as f32;
        let half = SIDE as f32 / 2.0;
        a.as_chunks::<4>()
            .0
            .iter()
            .zip(b.as_chunks::<4>().0)
            .enumerate()
            .filter(|(_, (p, q))| p.iter().zip(*q).any(|(p, q)| p.abs_diff(*q) > 4))
            .map(|(i, _)| {
                let (x, y) = ((i as u32 % SIDE) as f32, (i as u32 / SIDE) as f32);
                center + Vec2::new(x + 0.5 - half, half - y - 0.5) * per_pixel
            })
            .collect()
    }

    /// `bounds` grown by two pixels, for antialiased edges.
    fn padded(&self, bounds: Bounds2) -> Bounds2 {
        let pad = Vec2::splat(2.0 * self.framing.height / SIDE as f32);
        Bounds2 {
            min: bounds.min - pad,
            max: bounds.max + pad,
        }
    }
}

/// The world-space bounds of Lan's named parts at rest.
fn part_bounds(model: &Model, parts: &[&str]) -> Bounds2 {
    let mut puppet = Puppet::new(model);
    puppet.tick(model, 0.0);
    let geometry = EvaluatedGeometry::new(model, &puppet).unwrap();
    parts
        .iter()
        .map(|id| {
            let mesh = geometry.mesh(&NodeId::new(id).unwrap()).unwrap();
            mesh.world_bounds().unwrap().unwrap()
        })
        .reduce(Bounds2::union)
        .unwrap()
}

fn inside(bounds: Bounds2, p: Vec2) -> bool {
    (bounds.min.x..=bounds.max.x).contains(&p.x) && (bounds.min.y..=bounds.max.y).contains(&p.y)
}

#[test]
fn every_control_lan_maps_moves_her_where_it_acts() {
    let gpu = gpu();
    let model = lan();
    let mappings: Vec<_> = model
        .extension::<Humanoid>()
        .unwrap()
        .mappings()
        .map(|(name, m)| (name.to_owned(), m))
        .collect();
    assert!(mappings.len() >= 20, "Lan maps {} controls", mappings.len());
    let face = part_bounds(&model, &["face-out"]);
    let skirt = part_bounds(&model, &["pelvis"]);

    let mut whole = Lan::new(model.clone(), &gpu);
    let mut close = Lan::new(model, &gpu);
    close.frame_face();
    let whole_rest = whole.rest();
    let close_rest = close.rest();
    let face_in_close = close.padded(face);

    for (name, mapping) in &mappings {
        let standard = control(name).expect("Lan maps only standard controls");
        let of = |parts: &[&str]| parts.iter().any(|part| name.starts_with(part));
        let on_leg = of(&["leg_", "knee_", "ankle_"]);
        let on_arm = of(&["arm_", "elbow_", "wrist_", "shoulder_"]);
        let on_body = on_leg || on_arm || of(&["body_"]);
        let (lan, rest) = if on_body {
            (&mut whole, &whole_rest)
        } else {
            (&mut close, &close_rest)
        };
        // What shapes her mouth's opening shows only while it is open.
        let inside_mouth = [
            "mouth_width",
            "mouth_funnel",
            "teeth_upper_raise",
            "lip_lower_drop",
            "tongue_out",
        ]
        .contains(&name.as_str());
        let open = |live: &mut LiveInputs| {
            if inside_mouth {
                live.controls.set("mouth_open", 0.6);
            }
        };
        let rest = if inside_mouth { &lan.draw(open) } else { rest };
        let mut moved_at_all = false;
        for end in [standard.min(), standard.max()] {
            let frame = lan.draw(|live| {
                open(live);
                live.controls.set(name, end);
            });
            let changed = lan.changed(rest, &frame);
            // An end whose stop is the neutral one is an end Lan's rig has no
            // pose for, such as eyes wider than her drawn rest.
            if mapping.value_at(end) == mapping.value_at(0.0) {
                assert!(
                    changed.is_empty(),
                    "{name} at {end} moves her off its neutral stop"
                );
                continue;
            }
            assert!(!changed.is_empty(), "{name} at {end} draws her at rest");
            moved_at_all = true;
            let all_within = |subject: Bounds2| changed.iter().all(|&p| inside(subject, p));
            if on_leg {
                let below_waist = Bounds2 {
                    min: Vec2::splat(f32::NEG_INFINITY),
                    max: Vec2::new(f32::INFINITY, skirt.max.y),
                };
                assert!(
                    all_within(lan.padded(below_waist)),
                    "{name} at {end} moves her above the waist"
                );
            } else if name.starts_with("head_") {
                let on_face = changed.iter().filter(|&&p| inside(face, p)).count();
                assert!(
                    on_face > 100,
                    "{name} at {end} moves {on_face} pixels of her face"
                );
            } else if !on_body {
                assert!(
                    all_within(face_in_close),
                    "{name} at {end} moves her off her face"
                );
            }
            // Her own left is the +x side of the drawing.
            let side = if name.starts_with("eye_left") || name.starts_with("brow_left") {
                Some(1.0)
            } else if name.starts_with("eye_right") || name.starts_with("brow_right") {
                Some(-1.0)
            } else {
                None
            };
            if let Some(side) = side {
                let pixel = lan.framing.height / SIDE as f32;
                assert!(
                    changed.iter().all(|p| p.x * side > -pixel),
                    "{name} at {end} moves her other side"
                );
            }
        }
        assert!(moved_at_all, "{name} moves her at neither end");
    }
}

#[test]
fn each_emotion_and_spoken_viseme_changes_lans_face_and_no_two_draw_alike() {
    let gpu = gpu();
    let model = lan();
    let expressions = model.extension::<Expressions>().unwrap();
    for emotion in EMOTIONS {
        assert!(
            expressions.contains(Group::Expression, emotion),
            "Lan has no {emotion}"
        );
    }
    for viseme in LIP_SYNC_VISEMES {
        assert!(
            expressions.contains(Group::Viseme, viseme),
            "Lan has no {viseme}"
        );
    }
    let face = part_bounds(&model, &["face-out"]);
    let mut lan = Lan::new(model, &gpu);
    lan.frame_face();
    let face = lan.padded(face);
    let rest = lan.rest();

    let mut frames: Vec<(&str, Vec<u8>)> = Vec::new();
    for emotion in EMOTIONS {
        frames.push((emotion, lan.draw(|live| live.expressions.set(emotion, 1.0))));
    }
    for viseme in LIP_SYNC_VISEMES {
        frames.push((viseme, lan.draw(|live| live.visemes.set(viseme, 1.0))));
    }
    for (name, frame) in &frames {
        let changed = lan.changed(&rest, frame);
        assert!(!changed.is_empty(), "{name} draws her at rest");
        assert!(
            changed.iter().all(|&p| inside(face, p)),
            "{name} moves her off her face"
        );
    }
    for (i, (a, first)) in frames.iter().enumerate() {
        for (b, second) in &frames[i + 1..] {
            assert_ne!(first, second, "{a} and {b} draw alike");
        }
    }
}

#[test]
fn a_tracked_blink_shows_under_each_emotion_and_an_open_mouth_where_it_leaves_that_alone() {
    let gpu = gpu();
    let model = lan();
    let expressions = model.extension::<Expressions>().unwrap().clone();
    let mut lan = Lan::new(model, &gpu);
    lan.frame_face();

    for emotion in EMOTIONS {
        let sets: Vec<String> = expressions
            .get(Group::Expression, emotion)
            .unwrap()
            .settings
            .into_iter()
            .filter_map(|s| match s.target {
                Target::Control(name) => Some(name),
                Target::Param(_) => None,
            })
            .collect();
        let felt = lan.draw(|live| live.expressions.set(emotion, 1.0));
        for live_control in ["eye_left_open", "eye_right_open", "mouth_open"] {
            let end = if live_control == "mouth_open" {
                1.0
            } else {
                -1.0
            };
            if end > 0.0 && sets.iter().any(|c| c == live_control) {
                continue;
            }
            let tracked = lan.draw(|live| {
                live.expressions.set(emotion, 1.0);
                live.controls.set(live_control, end);
            });
            assert_ne!(
                felt, tracked,
                "{live_control} at {end} does not show under {emotion}"
            );
        }
    }
}

#[test]
fn lan_at_rest_draws_the_same_with_her_extensions_as_without() {
    let gpu = gpu();
    let model = lan();
    let mut bare = model.clone();
    assert!(bare.remove_extension::<Humanoid>());
    assert!(bare.remove_extension::<Expressions>());
    let names: Vec<String> = model
        .extension::<Expressions>()
        .unwrap()
        .names(Group::Expression)
        .map(str::to_owned)
        .collect();

    let mut with = Lan::new(model, &gpu);
    let mut without = Lan::new(bare, &gpu);
    let rest = without.rest();
    assert_eq!(with.draw(|live| *live = LiveInputs::default()), rest);
    // Every mapped control at its neutral, every emotion at no weight.
    assert_eq!(
        with.draw(|live| {
            for name in &names {
                live.expressions.set(name, 0.0);
            }
        }),
        rest
    );
}

#[test]
fn a_recipe_reuses_one_rig_in_two_positions_and_follows_the_lead() {
    use catchlight_extension_scene::Recipe;
    let gpu = gpu();
    let recipe:Recipe=serde_json::from_value(serde_json::json!({
        "version":1,"assets":{"set":"studio.clm","guest":"lan.clm"},"scene":"set",
        "placements":[
            {"id":"left","model":"guest","layer":"characters","position":[-0.35,0.]},
            {"id":"right","model":"guest","layer":"characters","position":[0.35,0.],"flip_x":true}
        ],
        "shot":{"frame":["left","right"],"moves":[{"start":0.,"center":[0.,0.5],"height":0.9,"duration":1.}]}
    })).unwrap();
    let models = [("set".into(), Model::new()), ("guest".into(), lan())].into();
    let mut perf =
        Performance::from_recipe(&recipe, &models, &gpu.device, &gpu.queue, 256, 192).unwrap();
    let pixels = drawn(&mut perf, &LiveInputs::default());
    for side in [0, 128] {
        assert!(pixels.as_chunks::<1024>().0.iter().any(|row| {
            row[side * 4..side * 4 + 512]
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[3] > 180)
        }));
    }
    perf.frame(&Shot {
        follow: true,
        ..Shot::of(Subject::Head)
    });
    let tracked = drawn(&mut perf, &LiveInputs::default());
    assert_ne!(pixels, tracked);
    assert!(perf.framing().center.x < 0.);
}
