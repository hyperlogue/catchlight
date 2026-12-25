//! The auto-rig as a program outside of it takes it apart: with the steps
//! called by hand, some of them left out and others put in their place.

#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

use catchlight_auto_rig::grid::{Rgb8, Rgba8};
use catchlight_auto_rig::{Character, ExpressionArt, Layer, Rig, Stack, cut, finish, images};
use catchlight_core::{Model, ModelNode, ModelNodeKind, NodeId};
use glam::dvec2;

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

fn node<'a>(model: &'a Model, name: &str) -> &'a ModelNode {
    let id = NodeId::new(name.replace(' ', "-")).unwrap();
    model.node(&id).unwrap()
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
