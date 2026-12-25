//! The auto-rig as a program outside of it takes it apart: with the steps
//! called by hand, some of them left out and others put in their place.

#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

use std::sync::Arc;

use catchlight_auto_rig::grid::{Rgb8, Rgba8};
use catchlight_auto_rig::motion::{Axis, Deform, Feel, HEAD_ROLL, Spring, Swing};
use catchlight_auto_rig::{Character, ExpressionArt, Layer, Rig, Stack, cut, finish, images};
use catchlight_core::geometry::EvaluatedGeometry;
use catchlight_core::{Model, ModelNode, ModelNodeKind, NodeId, ParamId, Puppet};
use glam::{DVec2, dvec2};

const HAIR: [u8; 3] = [120, 80, 60];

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

/// A bust with a sleeve behind its side, two locks of front hair with gloss on
/// them, and a hat.
fn layers() -> Vec<Layer> {
    let mut fringe = rectangle("front hair", [95.0, 25.0, 110.0, 60.0], HAIR);
    let mut image = fringe.image.clone();
    for (y, x, pixel) in image.cells_mut() {
        let gap = x.abs_diff(55) < 1 + y / 8;
        match y {
            30.. if gap => *pixel = [0; 4],
            20..28 if !gap => *pixel = [215, 180, 160, 255],
            _ => {}
        }
    }
    fringe.repaint(image);
    vec![
        ellipse("back hair", [85.0, 20.0, 130.0, 190.0], HAIR),
        rectangle("upper-arm-l", [185.0, 185.0, 30.0, 70.0], [90, 90, 140]),
        rectangle("neck", [138.0, 145.0, 24.0, 45.0], [225, 180, 160]),
        rectangle("torso", [105.0, 180.0, 90.0, 180.0], [90, 90, 150]),
        ellipse("face", [100.0, 40.0, 100.0, 120.0], [235, 195, 175]),
        ellipse("eyewhite-r", [112.0, 90.0, 24.0, 12.0], [250; 3]),
        ellipse("eyewhite-l", [164.0, 90.0, 24.0, 12.0], [250; 3]),
        ellipse("irides-r", [119.0, 90.0, 10.0, 12.0], [70, 90, 60]),
        ellipse("irides-l", [171.0, 90.0, 10.0, 12.0], [70, 90, 60]),
        rectangle("nose", [147.0, 110.0, 6.0, 6.0], [210, 160, 140]),
        rectangle("mouth", [140.0, 130.0, 20.0, 3.0], [150, 70, 70]),
        fringe,
        rectangle("headwear", [125.0, 15.0, 50.0, 18.0], [160, 50, 60]),
    ]
}

/// The layers laid over each other on white.
fn drawing(layers: &[Layer]) -> Rgb8 {
    Rgb8::from_fn(400, 300, |y, x| {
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

fn character() -> Character {
    let layers = layers();
    let picture = drawing(&layers);
    Character::from_stack(Stack::new(dvec2(300.0, 400.0), layers), picture).unwrap()
}

fn place(layers: &[Layer], name: &str) -> usize {
    layers.iter().position(|layer| layer.name == name).unwrap()
}

fn id(name: &str) -> NodeId {
    NodeId::new(name.replace(' ', "-")).unwrap()
}

fn node<'a>(model: &'a Model, name: &str) -> &'a ModelNode {
    model.node(&id(name)).unwrap()
}

/// How far `param` at `value` moves each vertex of a part, with y down.
fn moved(model: &Model, part: &str, param: &str, value: f32) -> Vec<DVec2> {
    let place = |value| {
        let mut puppet = Puppet::new(model);
        puppet.set_motion_responses_enabled(false);
        puppet.set_param_value(&ParamId::new(param).unwrap(), value);
        puppet.tick(model, 0.0);
        let posed = EvaluatedGeometry::new(model, &puppet).unwrap();
        let mesh = posed.mesh(&id(part)).unwrap();
        let places = mesh.vertices().map(|vertex| vertex.world.as_dvec3());
        places.collect::<Vec<_>>()
    };
    let (rest, posed) = (place(0.0), place(value));
    let moved = posed.iter().zip(&rest).map(|(to, from)| *to - *from);
    moved.map(|by| dvec2(by.x, -by.y)).collect()
}

/// What the springs make of `param` shortly after the head tilts.
fn swung(model: &Model, param: &str) -> f32 {
    let mut puppet = Puppet::new(model);
    puppet.tick(model, 1.0 / 60.0);
    puppet.set_param_value(&ParamId::new("head_roll").unwrap(), 30.0);
    for _ in 0..4 {
        puppet.tick(model, 1.0 / 60.0);
    }
    let value = puppet.param_value(&ParamId::new(param).unwrap());
    value.unwrap_or(0.0)
}

fn rigged(character: Character) -> Rig {
    let guides = character.guides(&ExpressionArt::default()).unwrap();
    character.rig(&guides).unwrap()
}

#[test]
fn the_steps_by_hand_build_the_same_model() {
    let character = character();
    let guides = character.guides(&ExpressionArt::default()).unwrap();

    let mut rig = character.clone().uncut(&guides).unwrap();
    let whole = rig.pieces().len();
    cut::arms(&mut rig);
    cut::hair(&mut rig);
    cut::limbs(&mut rig);
    cut::cloth(&mut rig);
    cut::gloss(&mut rig);
    cut::hair_shadow(&mut rig);
    assert!(rig.pieces().len() > whole);
    let mut by_hand = rig.model().unwrap();
    finish::visemes(&mut by_hand, &rig).unwrap();
    finish::controls(&mut by_hand, &rig).unwrap();
    finish::emotions(&mut by_hand).unwrap();
    finish::thin(&mut by_hand).unwrap();

    let model = character.build_with_guides(&guides).unwrap();
    assert_eq!(
        by_hand.to_clm_bytes().unwrap(),
        model.to_clm_bytes().unwrap()
    );
}

#[test]
fn a_corrected_anchor_outlasts_what_is_measured_after_it() {
    let mut character = character();
    let before = character.anchors().clone();
    character.anchors_mut().chin_y += 4.0;
    let lower = |layers: &mut Vec<Layer>| {
        let mouth = place(layers, "mouth");
        layers[mouth].place[1] += 3.0;
    };
    character.edit_layers(lower).unwrap();
    for anchors in [&character.anchors().clone(), rigged(character).anchors()] {
        assert_eq!(anchors.chin_y, before.chin_y + 4.0);
        assert_eq!(anchors.mouth_y, before.mouth_y + 3.0);
    }
}

#[test]
fn an_added_piece_is_drawn_at_its_place_in_the_order() {
    const RED: [u8; 3] = [190, 90, 90];
    let mut rig = rigged(character());
    rig.edit_pieces(|pieces| {
        let scar = rectangle("scar", [168.0, 118.0, 12.0, 4.0], RED);
        pieces.insert(place(pieces, "face") + 1, scar);
    });
    let model = rig.model().unwrap();
    let above = &rig.pieces()[place(rig.pieces(), "scar") + 1].name;
    let [below, scar, above] = ["face", "scar", above].map(|name| node(&model, name));
    let height = |node: &ModelNode| node.properties.z_order;
    assert!(height(below) < height(scar) && height(scar) < height(above));
    let ModelNodeKind::Part(part) = &scar.kind else {
        unreachable!()
    };
    let texture = model.texture(part.albedo().unwrap()).unwrap();
    let paint = images::read(&texture.data, "scar").unwrap();
    assert_eq!(paint[(0, 0)][..3], RED);
}

#[test]
fn the_neck_tilts_as_a_caller_says() {
    let rig = rigged(character());
    let mut motion = rig.motion().unwrap();
    let keys = Axis::new(&HEAD_ROLL, [-30.0, 0.0, 30.0]);
    let aside = Deform::each([keys], |p, v| p + dvec2(v[0] / 10.0, 0.0));
    motion.part("neck").unwrap().deforms = vec![aside];
    let model = motion.model().unwrap();
    for by in moved(&model, "neck", "head_roll", 30.0) {
        assert!(by.distance(dvec2(3.0, 0.0)) < 0.01, "{by}");
    }
}

#[test]
fn a_part_goes_with_the_group_a_caller_puts_it_in() {
    let rig = rigged(character());
    let far = |model: &Model| {
        let moved = moved(model, "headwear", "head_roll", 30.0).into_iter();
        moved.map(DVec2::length).fold(0.0, f64::max)
    };
    let mut motion = rig.motion().unwrap();
    let hat = motion.take("headwear").unwrap();
    let error = motion.model().unwrap_err().to_string();
    assert!(error.contains("headwear"), "{error}");
    let torso = motion.group("Torso Yaw Breath").unwrap();
    torso.children.push(hat);
    let (worn, dropped) = (rig.model().unwrap(), motion.model().unwrap());
    assert!(far(&worn) > 5.0 && far(&dropped) < 0.01);
}

#[test]
fn springs_are_taken_out_and_put_in() {
    let rig = rigged(character());
    let guide = [dvec2(150.0, 33.0), dvec2(150.0, 15.0)];
    let hat = Swing::new("hat", 1, &guide, rig.anchors(), Feel::HAIR);
    let mut motion = rig.motion().unwrap();
    motion.springs.remove(0);
    let bends = rig.swings(&hat);
    motion.part("headwear").unwrap().deforms.extend(bends);
    motion.springs.push(Spring {
        parts: vec!["headwear".to_owned()],
        swing: Arc::new(hat),
    });
    let model = motion.model().unwrap();
    let swings = |model: &Model, name: &str| {
        let spring = format!("motion/{name}_bend_1").replace(' ', "_");
        model.node(&NodeId::new(spring).unwrap()).is_some()
    };
    let [first, second] = [0, 1].map(|at| rig.strands()[at].name());
    assert!(swings(&rig.model().unwrap(), first));
    assert!(!swings(&model, first) && swings(&model, second));
    assert!(swings(&model, "hat"));
    let bent = moved(&model, "headwear", "hat_bend_1", 0.2);
    assert!(bent.iter().any(|by| by.length() > 1.0), "{bent:?}");

    let bend = swung(&model, "hat_bend_1");
    assert!(bend.abs() > 0.01, "{bend}");
}
