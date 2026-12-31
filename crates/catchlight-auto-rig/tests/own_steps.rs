//! The auto-rig as a program outside of it takes it apart: with the steps
//! called by hand, some of them left out and others put in their place.

#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

use std::sync::Arc;

use catchlight_auto_rig::grid::{Mask, Rgb8, Rgba8};
use catchlight_auto_rig::motion::{
    Axis, Deform, Feel, HEAD_ROLL, Motion, Param, PartMesh, Spring, Swing,
};
use catchlight_auto_rig::{
    Character, ExpressionArt, Layer, Rig, Stack, Step, Strand, cut, finish, images,
};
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
        rectangle("eyelash-r", [110.0, 88.0, 28.0, 3.0], [60, 40, 40]),
        rectangle("eyelash-l", [162.0, 88.0, 28.0, 3.0], [60, 40, 40]),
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
    cut::blush(&mut rig);
    cut::shut_lash(&mut rig);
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
fn an_eye_shuts_by_its_drawn_lash_alone_when_none_is_painted_for_it() {
    let shows = |character: Character, open: f32| {
        let model = rigged(character).model().unwrap();
        let mut puppet = Puppet::new(&model);
        puppet.set_param_value(&ParamId::new("eye_right_open").unwrap(), open);
        puppet.tick(&model, 0.0);
        ["eyelash-r", "eyelash-shut-r"].map(|part| {
            let at = puppet.node_idx(&id(part))?;
            puppet.opacity(at)
        })
    };
    assert_eq!(shows(character(), 1.0), [Some(1.0), Some(0.0)]);
    assert_eq!(shows(character(), 0.0), [Some(0.0), Some(1.0)]);
    let without = || character().without(Step::ShutLash);
    for open in [0.0, 1.0] {
        assert_eq!(shows(without(), open), [Some(1.0), None]);
    }
}

/// The front hair cut down its middle into two strands.
fn halves(rig: &Rig) -> (Vec<Layer>, Vec<Strand>) {
    let hair = &rig.pieces()[place(rig.pieces(), "front hair")];
    let (h, w) = hair.image.shape();
    let half = |(number, name): (usize, &str)| {
        let side = Mask::from_fn(h, w, |_, x| (x < w / 2) == (name == "left lock"));
        let mut lock = hair.cut_out(&side, name).unwrap();
        lock.tag.clone_from(&hair.tag);
        let [x, y, w, h] = lock.place;
        let guide = [dvec2(150.0, 30.0), dvec2(x + w / 2.0, y + h)];
        let strand = Strand::new(hair, number, vec![name.to_owned()], &guide);
        (lock, strand.swinging(rig.anchors(), Feel::HAIR))
    };
    let halves = [(7, "left lock"), (8, "right lock")];
    halves.map(half).into_iter().unzip()
}

#[test]
fn strands_that_a_caller_cut_swing_in_the_place_of_the_default_ones() {
    let character = character();
    let guides = character.guides(&ExpressionArt::default()).unwrap();
    let mut rig = character.uncut(&guides).unwrap();
    let (locks, strands) = halves(&rig);
    let lay = |rig: &mut Rig| {
        rig.edit_pieces(|pieces| {
            let hair = place(pieces, "front hair");
            pieces.splice(hair..=hair, locks.clone());
        });
    };
    let mut other = rig.clone();
    lay(&mut rig);
    rig.set_strands(strands.clone());

    // The other way round, they have no pieces for a while.
    other.set_strands(strands);
    let error = other.motion().unwrap_err().to_string();
    let names = ["front hair strand 7", "left lock"];
    assert!(names.iter().all(|name| error.contains(name)), "{error}");
    lay(&mut other);

    let [model, other] = [rig, other].map(|rig| rig.model().unwrap());
    assert_eq!(model.to_clm_bytes().unwrap(), other.to_clm_bytes().unwrap());
    for (lock, number) in [("left lock", 7), ("right lock", 8)] {
        let bend = format!("front_hair_strand_{number}_bend_1");
        assert!(swung(&model, &bend).abs() > 0.01, "{lock}");
        let far = moved(&model, lock, &bend, 0.1).into_iter();
        assert!(far.map(DVec2::length).fold(0.0, f64::max) > 1.0, "{lock}");
    }
    let strands = model.param_ids().iter().map(ParamId::as_str);
    let mut strands = strands.filter(|id| id.contains("_strand_"));
    assert!(strands.all(|id| id.contains("_strand_7_") || id.contains("_strand_8_")));
}

#[test]
fn strands_that_only_swing_in_another_way_keep_what_the_cut_found() {
    let rig = rigged(character());
    let given = |change: fn(&mut Swing)| {
        let mut strands = rig.strands().to_vec();
        let swings = strands.iter_mut().filter_map(Strand::swing_mut);
        swings.for_each(change);
        let mut rig = rig.clone();
        rig.set_strands(strands);
        rig.model().unwrap()
    };
    let own = rig.model().unwrap();
    let same = given(|_| ());
    assert_eq!(same.to_clm_bytes().unwrap(), own.to_clm_bytes().unwrap());

    let slow = given(|swing| swing.feel.period *= 2.0);
    let (part, bend) = ("front hair strand 1", "front_hair_strand_1_bend_1");
    let [before, after] = [&own, &slow].map(|model| moved(model, part, bend, 0.1));
    assert_eq!(before, after);
    assert_ne!(swung(&slow, bend), swung(&own, bend));
}

#[test]
fn a_strand_whose_pieces_are_gone_moves_nothing() {
    let mut rig = rigged(character());
    let gone = rig.strands()[1].clone();
    rig.edit_pieces(|pieces| pieces.retain(|piece| !gone.parts().contains(&piece.name)));
    let model = rig.model().unwrap();
    let mut params = model.param_ids().iter().map(ParamId::as_str);
    let params_of = gone.name().replace(' ', "_") + "_";
    assert!(params.all(|param| !param.starts_with(&params_of)));
}

#[test]
fn hair_is_held_as_far_as_a_caller_says() {
    let rig = rigged(character());
    let held = |layer: &str, share: f64| {
        let mut rig = rig.clone();
        rig.hold_hair(layer, move |_| share);
        rig.model().map(|model| model.to_clm_bytes().unwrap())
    };
    let [still, free] = [0.0, 1.0].map(|share| held("front hair", share).unwrap());
    assert!(still != free);
    assert!(still == held("front-hair", -3.0).unwrap());
    assert!(free == held("front-hair", 2.0).unwrap());
    let error = held("horn", 0.0).unwrap_err().to_string();
    assert!(error.contains("horn"), "{error}");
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
fn layers_that_are_added_go_through_what_those_of_a_folder_do() {
    let sleeve = |name| rectangle(name, [85.0, 185.0, 20.0, 150.0], [90, 90, 140]);
    let mut character = character();
    let before = character.layers().to_vec();
    character.edit_layers(|_| {}).unwrap();
    assert!(character.layers() == before);

    for name in ["scar", "topwear"] {
        let mut character = character.clone();
        let added = character.edit_layers(|layers| layers.insert(0, sleeve(name)));
        // What was refused is still there.
        for done in [added, character.edit_layers(|_| {})] {
            let error = done.unwrap_err().to_string();
            assert!(error.contains(name), "{error}");
        }
        let mended = character.edit_layers(|layers| drop(layers.remove(0)));
        mended.unwrap();
    }

    let added = character.edit_layers(|layers| layers.insert(0, sleeve("arm-r")));
    added.unwrap();
    let names = character.layers().iter().map(|layer| &*layer.name);
    let names: Vec<_> = names.take(3).collect();
    assert_eq!(names, ["hand-r", "forearm-r", "upper-arm-r"]);
}

#[test]
fn a_layer_without_a_place_or_a_picture_is_refused_by_name() {
    let (character, picture) = (character(), drawing(&layers()));
    let guides = character.guides(&ExpressionArt::default()).unwrap();
    let rig = character.clone().uncut(&guides).unwrap();
    let refused = |change: &dyn Fn(&mut Layer)| {
        let change = |layers: &mut Vec<Layer>| {
            let hair = place(layers, "front hair");
            change(&mut layers[hair]);
        };
        let (mut character, mut rig) = (character.clone(), rig.clone());
        rig.edit_pieces(change);
        cut::hair(&mut rig);
        let mut layers = layers();
        change(&mut layers);
        let stack = Stack::new(dvec2(300.0, 400.0), layers);
        let errors = [
            Character::from_stack(stack, picture.clone()).unwrap_err(),
            character.edit_layers(change).unwrap_err(),
            rig.motion().unwrap_err(),
        ];
        for error in errors.map(|error| error.to_string()) {
            assert!(error.contains("front hair"), "{error}");
        }
    };
    refused(&|hair| hair.place[2] = 0.0);
    refused(&|hair| hair.place[0] = f64::NAN);
    refused(&|hair| hair.place[3] = 1e6);
    refused(&|hair| hair.repaint(Rgba8::new(0, 0, [0; 4])));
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
fn what_no_model_can_hold_is_refused_by_name() {
    let rig = rigged(character());
    let nods = |motion: &mut Motion<'_>, param: &Param, keys: [f64; 2]| {
        let still = Deform::each([Axis::new(param, keys)], |p, _| p);
        motion.part("nose").unwrap().deforms.push(still);
    };
    let refused = |name: &str, change: &dyn Fn(&mut Motion<'_>)| {
        let mut motion = rig.motion().unwrap();
        change(&mut motion);
        let error = motion.model().unwrap_err().to_string();
        assert!(error.contains(name), "{error}");
    };
    refused("nose", &|motion| nods(motion, &HEAD_ROLL, [30.0, -30.0]));
    let wider = Param::new("head_roll", -60.0, 60.0, 0.0);
    refused("head_roll", &|motion| nods(motion, &wider, [-60.0, 60.0]));
    refused("nose", &|motion| {
        motion.part("nose").unwrap().mesh = PartMesh::default();
    });
    refused("horn", &|motion| {
        motion.springs[0].parts = vec!["horn".to_owned()];
    });
    let nowhere = Swing::new("hat", 1, &[DVec2::NAN; 2], rig.anchors(), Feel::HAIR);
    let mut motion = rig.motion().unwrap();
    let hat = motion.part("headwear").unwrap();
    hat.deforms.extend(rig.swings(&nowhere));
    let error = motion.model().unwrap_err().to_string();
    assert!(error.contains("headwear"), "{error}");

    let mut strands = rig.strands().to_vec();
    strands[1].swing_mut().unwrap().feel.limit = f64::NAN;
    let mut wild = rig.clone();
    wild.set_strands(strands);
    let error = wild.motion().unwrap_err().to_string();
    assert!(error.contains(rig.strands()[1].name()), "{error}");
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
