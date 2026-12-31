//! Structural invariants enforced in CI for `catchlight-auto-rig`:
//! byte-for-byte determinism, independent step skipping, finite pose geometry,
//! and layer-mutation stress resilience.

#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

use catchlight_auto_rig::grid::{Rgb8, Rgba8};
use catchlight_auto_rig::{Character, ExpressionArt, Layer, Stack, Step, images};
use catchlight_core::geometry::EvaluatedGeometry;
use catchlight_core::{Model, ModelNodeKind, NodeId, ParamId, Puppet};
use glam::{Vec2, dvec2};

const HAIR: [u8; 3] = [120, 80, 60];
const SKIN: [u8; 3] = [235, 195, 175];
const INK: [u8; 3] = [50, 35, 35];

const WORLD_W: usize = 180;
const WORLD_H: usize = 240;

type Place = [f64; 4];

fn rectangle(name: &str, place: Place, [r, g, b]: [u8; 3]) -> Layer {
    let [_, _, w, h] = place.map(|side| side as usize);
    Layer::new(name, place, Rgba8::new(h, w, [r, g, b, 255]))
}

fn ellipse(name: &str, place: Place, colour: [u8; 3]) -> Layer {
    let mut layer = rectangle(name, place, colour);
    let (h, w) = layer.image.shape();
    let half = dvec2(w as f64, h as f64) / 2.0;
    let mut image = layer.image.clone();
    for (y, x, pixel) in image.cells_mut() {
        let off = (dvec2(x as f64, y as f64) + 0.5 - half) / half;
        if off.length() > 1.0 {
            *pixel = [0; 4];
        }
    }
    layer.repaint(image);
    layer
}

/// Synthetic bust covering face, eyes, lashes, brows, ears, hair, neck, torso,
/// arms, and headwear.
fn fixture_layers() -> Vec<Layer> {
    let mut fringe = rectangle("front hair", [57.0, 15.0, 66.0, 36.0], HAIR);
    let mut image = fringe.image.clone();
    for (y, x, pixel) in image.cells_mut() {
        let gap = x.abs_diff(33) < 1 + y / 8;
        match y {
            18.. if gap => *pixel = [0; 4],
            12..16 if !gap => *pixel = [215, 180, 160, 255],
            _ => {}
        }
    }
    fringe.repaint(image);
    vec![
        ellipse("back hair", [51.0, 12.0, 78.0, 114.0], HAIR),
        rectangle("upper-arm-r", [51.0, 111.0, 18.0, 42.0], [90, 90, 140]),
        rectangle("upper-arm-l", [111.0, 111.0, 18.0, 42.0], [90, 90, 140]),
        rectangle("neck", [83.0, 87.0, 14.0, 27.0], [225, 180, 160]),
        rectangle("torso", [63.0, 108.0, 54.0, 108.0], [90, 90, 150]),
        ellipse("ears-r", [54.0, 55.0, 10.0, 16.0], SKIN),
        ellipse("ears-l", [116.0, 55.0, 10.0, 16.0], SKIN),
        ellipse("face", [60.0, 24.0, 60.0, 72.0], SKIN),
        ellipse("eyewhite-r", [67.0, 54.0, 14.0, 8.0], [250; 3]),
        ellipse("eyewhite-l", [99.0, 54.0, 14.0, 8.0], [250; 3]),
        ellipse("irides-r", [71.0, 54.0, 6.0, 8.0], [70, 90, 60]),
        ellipse("irides-l", [103.0, 54.0, 6.0, 8.0], [70, 90, 60]),
        rectangle("eyelash-r", [66.0, 52.0, 16.0, 3.0], INK),
        rectangle("eyelash-l", [98.0, 52.0, 16.0, 3.0], INK),
        rectangle("eyebrow-r", [67.0, 46.0, 14.0, 2.0], HAIR),
        rectangle("eyebrow-l", [99.0, 46.0, 14.0, 2.0], HAIR),
        rectangle("nose", [88.0, 66.0, 4.0, 4.0], [210, 160, 140]),
        rectangle("mouth", [84.0, 78.0, 12.0, 2.0], [150, 70, 70]),
        fringe,
        rectangle("headwear", [75.0, 9.0, 30.0, 11.0], [160, 50, 60]),
    ]
}

fn composite(layers: &[Layer]) -> Rgb8 {
    Rgb8::from_fn(WORLD_H, WORLD_W, |y, x| {
        let p = dvec2(x as f64, y as f64) + 0.5;
        let covers = |layer: &&Layer| layer.sample(p) > 0.5;
        let top = layers.iter().rfind(covers);
        top.map_or([255; 3], |layer| {
            let at = layer.to_texel(p);
            let [r, g, b, _] = layer.image[(at.y as usize, at.x as usize)];
            [r, g, b]
        })
    })
}

fn build_from_layers(layers: Vec<Layer>, thin: bool) -> catchlight_auto_rig::Result<Model> {
    let picture = composite(&layers);
    let world = dvec2(WORLD_W as f64, WORLD_H as f64);
    let mut character = Character::from_stack(Stack::new(world, layers), picture)?;
    if !thin {
        character = character.without(Step::Thinning);
    }
    let guides = character.guides(&ExpressionArt::default())?;
    character.build_with_guides(&guides)
}

const POSES: &[(&str, &[(&str, f32)])] = &[
    ("rest", &[]),
    ("yaw-left", &[("head_yaw", -30.0)]),
    ("yaw-right", &[("head_yaw", 30.0)]),
    ("pitch-up", &[("head_pitch", 30.0)]),
    ("pitch-down", &[("head_pitch", -30.0)]),
    ("corner-ll", &[("head_yaw", -30.0), ("head_pitch", -30.0)]),
    ("corner-lu", &[("head_yaw", -30.0), ("head_pitch", 30.0)]),
    ("corner-rl", &[("head_yaw", 30.0), ("head_pitch", -30.0)]),
    ("corner-ru", &[("head_yaw", 30.0), ("head_pitch", 30.0)]),
    ("roll-left", &[("head_roll", -30.0)]),
    ("roll-right", &[("head_roll", 30.0)]),
    (
        "blink-shut",
        &[("eye_left_open", 0.0), ("eye_right_open", 0.0)],
    ),
    (
        "blink-low",
        &[("eye_left_open", 0.15), ("eye_right_open", 0.15)],
    ),
    (
        "shut-smiling",
        &[
            ("eye_left_open", 0.0),
            ("eye_right_open", 0.0),
            ("eye_left_smile", 1.0),
            ("eye_right_smile", 1.0),
        ],
    ),
    (
        "shut-sad",
        &[
            ("eye_left_open", 0.0),
            ("eye_right_open", 0.0),
            ("eye_left_smile", -1.0),
            ("eye_right_smile", -1.0),
        ],
    ),
    ("gaze-left", &[("gaze_x", -1.0)]),
    ("gaze-right", &[("gaze_x", 1.0)]),
    ("mouth-open", &[("mouth_open", 1.0)]),
    (
        "shrug",
        &[("shoulder_left_lift", 1.0), ("shoulder_right_lift", 1.0)],
    ),
    (
        "slump",
        &[("shoulder_left_lift", -1.0), ("shoulder_right_lift", -1.0)],
    ),
    ("blush", &[("blush", 1.0)]),
];

fn set_pose(puppet: &mut Puppet, model: &Model, params: &[(&str, f32)]) {
    for id in model.param_ids() {
        puppet.clear_param_value(id);
    }
    for &(name, value) in params {
        if let Ok(id) = ParamId::new(name)
            && model.param_ids().contains(&id)
        {
            puppet.set_param_value(&id, value);
        }
    }
    puppet.tick(model, 0.0);
}

fn assert_valid_poses(model: &Model, label: &str) {
    let meshed: Vec<NodeId> = model
        .node_ids()
        .filter(|id| {
            model.node(id).is_some_and(|node| {
                matches!(
                    node.kind,
                    ModelNodeKind::Part(_) | ModelNodeKind::MeshGroup(_)
                )
            })
        })
        .cloned()
        .collect();
    assert!(!meshed.is_empty(), "{label}: model has no meshed nodes");

    let mut puppet = Puppet::new(model);
    puppet.set_motion_responses_enabled(false);
    for &(pose_name, params) in POSES {
        set_pose(&mut puppet, model, params);
        let geom = EvaluatedGeometry::new(model, &puppet).unwrap();
        for id in &meshed {
            let mesh = geom.mesh(id).unwrap();
            let bounds = mesh.world_bounds();
            assert!(bounds.is_ok(), "{label} [{pose_name}] {id}: {bounds:?}");
            for vertex in mesh.vertices() {
                assert!(
                    vertex.world.is_finite(),
                    "{label} [{pose_name}] {id}: non-finite vertex {}",
                    vertex.index
                );
            }
        }
    }
}

fn tri_area(a: Vec2, b: Vec2, c: Vec2) -> f32 {
    0.5 * ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x))
}

fn face_fold_count(model: &Model) -> usize {
    let face_id = NodeId::new("face").unwrap();
    let ModelNodeKind::Part(part) = &model.node(&face_id).unwrap().kind else {
        unreachable!();
    };
    let texture = model.texture(part.albedo().unwrap()).unwrap();
    let image = images::read(&texture.data, "face").unwrap();
    let (h, w) = image.shape();

    let mut puppet = Puppet::new(model);
    puppet.set_motion_responses_enabled(false);
    set_pose(&mut puppet, model, &[]);
    let (rest_pos, uvs, triangles) = {
        let rest_geom = EvaluatedGeometry::new(model, &puppet).unwrap();
        let rest_mesh = rest_geom.mesh(&face_id).unwrap();
        let rest_pos: Vec<Vec2> = rest_mesh.vertices().map(|v| v.world.truncate()).collect();
        let uvs = rest_mesh.uvs().to_vec();
        let sample_alpha = |uv: Vec2| -> u8 {
            let x = ((uv.x * w as f32) as isize).clamp(0, w.saturating_sub(1) as isize) as usize;
            let y = ((uv.y * h as f32) as isize).clamp(0, h.saturating_sub(1) as isize) as usize;
            image[(y, x)][3]
        };
        let triangles: Vec<([usize; 3], f32)> = rest_mesh
            .triangles()
            .filter_map(|(_, [i0, i1, i2])| {
                let tri = [i0 as usize, i1 as usize, i2 as usize];
                let area = tri_area(rest_pos[tri[0]], rest_pos[tri[1]], rest_pos[tri[2]]);
                if area.abs() <= 1e-3 {
                    return None;
                }
                let u = [uvs[tri[0]], uvs[tri[1]], uvs[tri[2]]];
                let samples = [
                    (u[0] + u[1] + u[2]) / 3.0,
                    (u[0] * 4.0 + u[1] + u[2]) / 6.0,
                    (u[0] + u[1] * 4.0 + u[2]) / 6.0,
                    (u[0] + u[1] + u[2] * 4.0) / 6.0,
                ];
                let painted = samples.into_iter().any(|uv| sample_alpha(uv) > 40);
                painted.then_some((tri, area))
            })
            .collect();
        (rest_pos, uvs, triangles)
    };
    let _ = (rest_pos, uvs);

    let mut folds = 0;
    for &(_, params) in POSES {
        set_pose(&mut puppet, model, params);
        let geom = EvaluatedGeometry::new(model, &puppet).unwrap();
        let mesh = geom.mesh(&face_id).unwrap();
        let posed: Vec<Vec2> = mesh.vertices().map(|v| v.world.truncate()).collect();
        for &(tri, rest_area) in &triangles {
            let posed_area = tri_area(posed[tri[0]], posed[tri[1]], posed[tri[2]]);
            if rest_area * posed_area <= 0.0 {
                folds += 1;
            }
        }
    }
    folds
}

#[test]
fn rigging_is_byte_for_byte_deterministic() {
    let first = build_from_layers(fixture_layers(), true).unwrap();
    let second = build_from_layers(fixture_layers(), true).unwrap();
    assert!(
        first.to_clm_bytes().unwrap() == second.to_clm_bytes().unwrap(),
        "identical inputs produced different .clm bytes"
    );
}

#[test]
fn extreme_poses_keep_face_unfolded() {
    let model = build_from_layers(fixture_layers(), true).unwrap();
    assert_valid_poses(&model, "full");
    assert_eq!(face_fold_count(&model), 0, "face folded in extreme poses");
}

#[test]
fn every_step_can_be_skipped_independently() {
    let layers = fixture_layers();
    let picture = composite(&layers);
    let world = dvec2(WORLD_W as f64, WORLD_H as f64);
    let character = Character::from_stack(Stack::new(world, layers), picture).unwrap();
    let guides = character.guides(&ExpressionArt::default()).unwrap();

    // Verify Thinning against the full build, then skip Thinning when
    // exercising the remaining 11 steps so CI stays fast.
    let full = character.clone().build_with_guides(&guides).unwrap();
    let unthinned = character
        .clone()
        .without(Step::Thinning)
        .build_with_guides(&guides)
        .unwrap();
    assert_valid_poses(&unthinned, "without-thinning");
    let unthinned_bytes = unthinned.to_clm_bytes().unwrap();
    assert!(
        unthinned_bytes != full.to_clm_bytes().unwrap(),
        "skipping thinning unexpectedly produced identical output"
    );

    let fast = character.without(Step::Thinning);
    for step in Step::ALL {
        if step == Step::Thinning {
            continue;
        }
        let model = fast
            .clone()
            .without(step)
            .build_with_guides(&guides)
            .unwrap_or_else(|err| panic!("skipping {step} failed: {err}"));
        assert_valid_poses(&model, &format!("without-{step}"));
        if matches!(step, Step::Blush | Step::HairStrands | Step::Emotions) {
            assert!(
                model.to_clm_bytes().unwrap() != unthinned_bytes,
                "skipping {step} unexpectedly produced identical output"
            );
        }
    }
}

#[test]
fn structural_subset_drops_rig_cleanly() {
    let base = fixture_layers();
    let group_drops: &[(&str, &[&str])] = &[
        ("no-hair", &["front hair", "back hair"]),
        ("no-ears", &["ears-l", "ears-r"]),
        (
            "no-eye-l",
            &["eyewhite-l", "irides-l", "eyelash-l", "eyebrow-l"],
        ),
        (
            "no-eye-r",
            &["eyewhite-r", "irides-r", "eyelash-r", "eyebrow-r"],
        ),
        (
            "no-eyes",
            &[
                "eyewhite-l",
                "irides-l",
                "eyelash-l",
                "eyebrow-l",
                "eyewhite-r",
                "irides-r",
                "eyelash-r",
                "eyebrow-r",
            ],
        ),
        ("no-body", &["neck", "torso", "upper-arm-l", "upper-arm-r"]),
        (
            "no-brows-nose-mouth",
            &["eyebrow-l", "eyebrow-r", "nose", "mouth"],
        ),
    ];
    for &(label, names) in group_drops {
        let mutated: Vec<Layer> = base
            .iter()
            .filter(|l| !names.contains(&l.name.as_str()))
            .cloned()
            .collect();
        let model = build_from_layers(mutated, false)
            .unwrap_or_else(|err| panic!("{label} failed unexpectedly: {err}"));
        assert_valid_poses(&model, label);
    }

    let face_only: Vec<Layer> = base.iter().filter(|l| l.name == "face").cloned().collect();
    let model = build_from_layers(face_only, false).unwrap();
    assert_valid_poses(&model, "face-only");
}

#[test]
fn single_layer_drops_rig_cleanly() {
    let base = fixture_layers();
    let targets = [
        "front hair",
        "neck",
        "torso",
        "ears-l",
        "eyewhite-l",
        "mouth",
    ];
    for dropped in targets {
        let mutated: Vec<Layer> = base.iter().filter(|l| l.name != dropped).cloned().collect();
        let model = build_from_layers(mutated, false)
            .unwrap_or_else(|err| panic!("drop-{dropped} failed unexpectedly: {err}"));
        assert_valid_poses(&model, &format!("drop-{dropped}"));
    }
}

#[test]
fn blank_and_dot_layer_mutations_never_panic_or_emit_nans() {
    let base = fixture_layers();
    let targets = [
        "front hair",
        "neck",
        "ears-l",
        "eyewhite-l",
        "eyelash-l",
        "mouth",
    ];
    for target in targets {
        let mut blanked = base.clone();
        if let Some(layer) = blanked.iter_mut().find(|l| l.name == target) {
            let (h, w) = layer.image.shape();
            layer.repaint(Rgba8::new(h, w, [0; 4]));
        }
        if let Ok(model) = build_from_layers(blanked, false) {
            assert_valid_poses(&model, &format!("blank-{target}"));
        }

        let mut dotted = base.clone();
        if let Some(layer) = dotted.iter_mut().find(|l| l.name == target) {
            let (h, w) = layer.image.shape();
            let mut img = Rgba8::new(h, w, [0; 4]);
            img[(h / 2, w / 2)] = [40, 20, 20, 255];
            layer.repaint(img);
        }
        if let Ok(model) = build_from_layers(dotted, false) {
            assert_valid_poses(&model, &format!("dot-{target}"));
        }
    }
}
