//! Arms drawn in front of the body they cross.
//!
//! A drawing paints the arms behind the torso, the legs and their garments,
//! and hides part of each arm under them. Each arm piece is split by what
//! covers it at rest. The hidden part keeps the piece's place in paint order.
//! The visible part is drawn above the body, and a copy of the hidden part
//! above the body fades in as the arm swings or bends inward. All three
//! share the piece's mesh and motion. The cast shadows that fell on the arm
//! are cast again over its visible part, so at rest the split draws the
//! original.

use glam::{DVec2, dvec2};

use super::layers::{Layer, Stack, opacity, span};
use super::limbs;
use super::seam::Seam;
use crate::grid::{Grid, Rgba8};
use crate::layers::Blend;
use crate::ops::{filter, sample};

const FRONT: &str = "-front";
const REACH: &str = "-reach";
/// A texel is hidden once the body above it covers more than this.
const COVERED: f64 = 0.02;
/// The window, in texels, that keeps paint under the visible part away from
/// the arm's outline.
const INSET: usize = 5;

/// Tags of the body an arm can pass in front of.
const TRUNK: [&str; 12] = [
    "neck",
    "neckwear",
    "topwear",
    "bottomwear",
    "legwear",
    "legwear-l",
    "legwear-r",
    "trouser-l",
    "trouser-r",
    "footwear",
    "footwear-l",
    "footwear-r",
];

/// The layers an arm piece is split into above the body: its visible part,
/// then the copy of its hidden part that fades in as the arm reaches.
#[must_use]
pub fn copies(piece: &str) -> [String; 2] {
    [format!("{piece}{FRONT}"), format!("{piece}{REACH}")]
}

/// The node names of a split piece and its two copies, which say where
/// each is drawn: the piece's hidden part, its visible part and the copy of
/// its hidden part.
#[must_use]
pub fn labels(piece: &str) -> [String; 3] {
    [
        format!("{piece}: behind the body, hidden at rest"),
        format!("{piece}{FRONT}: in front of the body, shown at rest"),
        format!("{piece}{REACH}: in front, fades in as the arm reaches in"),
    ]
}

/// Whether `name` is the copy of a hidden part that fades in on a reach.
#[must_use]
pub fn reaches(name: &str) -> bool {
    name.ends_with(REACH)
}

/// What a stack holds since its arms were split around the body.
#[derive(Debug, Clone, Default)]
pub struct Split {
    /// Each shadow cast again over one side's visible arm, by name. The body
    /// casts it only while the arm is where the drawing put it, so it fades
    /// as the arm reaches in front.
    pub recast: Vec<(String, &'static str)>,
}

/// How far a hanging arm goes past the chest as that leans all the way, for
/// each unit below the shoulder, and the most of it that counts, in face
/// heights.
const SWINGS: f64 = 0.25;
const MOST: f64 = 0.14;
/// Over how much of the body above the waist that starts, in face heights.
const RISE: f64 = 0.3;
/// Paint this many texels from where it shows is part of a soft edge there.
const BESIDE: f64 = 3.0;

/// Clears paint of the chest that lies hidden behind an arm, near the arm's
/// free edge, where a lean would bring it out: a shirt's sleeve under that of
/// a jacket. `shoulder` gives where each side's arm hangs from.
pub fn tuck(stack: &mut Stack, shoulder: impl Fn(&str) -> Option<DVec2>, [face, waist]: [f64; 2]) {
    let pieces: Vec<(&Layer, DVec2)> = limbs::arm_pieces()
        .filter_map(|(side, piece)| Some((stack.piece(&piece)?, shoulder(side)?)))
        .collect();
    let trunk: Vec<&Layer> = stack.layers.iter().filter(|l| is_trunk(l)).collect();
    let cleared: Vec<(usize, Rgba8)> = trunk
        .iter()
        .filter_map(|layer| {
            let above = pieces.iter().filter(|(piece, _)| piece.rank > layer.rank);
            let above: Vec<_> = above.copied().collect();
            Some((layer.rank, clear(layer, &above, &trunk, [face, waist])?))
        })
        .collect();
    for (rank, image) in cleared {
        stack.layers[rank].repaint(image);
    }
}

fn clear(
    layer: &Layer,
    arms: &[(&Layer, DVec2)],
    trunk: &[&Layer],
    [face, waist]: [f64; 2],
) -> Option<Rgba8> {
    let (h, w) = layer.alpha.shape();
    let at = |y: f64, x: f64| layer.to_canvas(dvec2(x, y) + 0.5);
    let below = |p: DVec2| {
        let arm = arms.iter().find(|(arm, _)| arm.sample(p) > COVERED);
        arm.map(|&(_, shoulder)| p.distance(shoulder))
    };
    let painted = layer.image.map(|pixel| pixel[3] > 0);
    let covered = opacity(arms.iter().map(|(arm, _)| *arm), layer.place, (h, w));
    let covered = painted.zip(&covered, |&on, &alpha| on && f64::from(alpha) > COVERED);
    if !covered.any() {
        return None;
    }
    let shown = painted.and_not(&covered);
    let apart = if shown.any() {
        sample::distance(&shown.not())
    } else {
        Grid::new(h, w, f64::INFINITY)
    };
    let hidden = covered.zip(&apart, |&covered, &apart| covered && apart > BESIDE);
    let window = hidden.bounds()?;
    let unit = layer.texels_per_unit().x;
    let most = MOST * face * unit;
    // An arm's edge may lie outside the layer.
    let around = most.ceil() as usize + 1;
    let (high, wide) = (window.h() + 2 * around, window.w() + 2 * around);
    let [top, left] = [window.y0, window.x0].map(|v| v as f64 - around as f64);
    let corner = layer.to_canvas(dvec2(left, top));
    let place = span(corner, layer.texels_per_unit().recip(), (high, wide));
    let body = trunk.iter().chain(arms.iter().map(|(arm, _)| arm)).copied();
    let body = body.filter(|layer| layer.opacity > 0.5);
    let drawn = opacity(body, place, (high, wide)).map(|&alpha| alpha > 0.5);
    let free = sample::inset(&drawn);
    let mut image = layer.image.clone();
    let mut changed = false;
    for y in window.y0..window.y1 {
        for x in window.x0..window.x1 {
            let p = at(y as f64, x as f64);
            let Some(below) = below(p).filter(|_| hidden[(y, x)]) else {
                continue;
            };
            let free = free[(y - window.y0 + around, x - window.x0 + around)];
            let above = ((waist - p.y) / (RISE * face)).clamp(0.0, 1.0);
            let clear = (SWINGS * below * unit).min(most) * above;
            let kept = (free - clear + 0.5).clamp(0.0, 1.0);
            if kept < 1.0 {
                let alpha = &mut image[(y, x)][3];
                *alpha = (f64::from(*alpha) * kept).round() as u8;
                changed = true;
            }
        }
    }
    changed.then_some(image)
}

/// Splits each arm piece of `stack` around the body above it. `seam` gives a
/// side's sewn sleeve, whose sewn part stays behind the body.
pub fn split<'s>(stack: &mut Stack, seam: impl Fn(&str) -> Option<&'s Seam>) -> Split {
    let trunk = stack.layers.iter().filter(|layer| is_trunk(layer));
    let Some(top) = trunk.map(|layer| layer.rank).max() else {
        return Split::default();
    };
    let mut replacements = Vec::new();
    let mut above = Vec::new();
    // Each shadow between an arm and the top of the body, with the visible
    // parts it falls on, by side.
    let mut shades: Vec<(usize, &'static str, Vec<String>)> = Vec::new();
    for (side, piece) in limbs::arm_pieces() {
        let Some(layer) = stack.piece(&piece) else {
            continue;
        };
        if layer.rank > top || layer.blend != Blend::Normal {
            continue;
        }
        let between = &stack.layers[layer.rank + 1..=top];
        let sewn = seam(side).filter(|_| limbs::is_upper_arm(&piece));
        let [behind, front, reach] = parts(layer, between, sewn);
        for shade in between.iter().filter(|shade| shades_piece(shade, &piece)) {
            let same = |(rank, on, _): &&mut (usize, &str, _)| *rank == shade.rank && *on == side;
            match shades.iter_mut().find(same) {
                Some((_, _, fronts)) => fronts.push(front.name.clone()),
                None => shades.push((shade.rank, side, vec![front.name.clone()])),
            }
        }
        replacements.push((layer.rank, behind));
        above.push((layer.rank, [reach, front]));
    }
    if above.is_empty() {
        return Split::default();
    }
    above.sort_by_key(|(rank, _)| *rank);
    shades.sort_by_key(|(rank, side, _)| (*rank, *side));
    let mut split = Split::default();
    let recast: Vec<Layer> = shades
        .into_iter()
        .map(|(rank, side, fronts)| {
            let shade = &stack.layers[rank];
            let name = format!("{}{FRONT}-{side}", shade.name);
            split.recast.push((name.clone(), side));
            Layer {
                name,
                masks: fronts,
                ..shade.clone()
            }
        })
        .collect();
    let above = above.into_iter().flat_map(|(_, copies)| copies);
    let mut layers = std::mem::take(&mut stack.layers);
    for (rank, behind) in replacements {
        layers[rank] = behind;
    }
    layers.splice(top + 1..top + 1, above.chain(recast));
    *stack = Stack::new(stack.world, layers);
    split
}

fn is_trunk(layer: &Layer) -> bool {
    layer.blend == Blend::Normal
        && layer.opacity > 0.0
        && layer.arm_side().is_none()
        && TRUNK.contains(&layer.motion_tag())
}

fn shades_piece(shade: &Layer, piece: &str) -> bool {
    shade.blend != Blend::Normal
        && (shade.masks.is_empty() || shade.masks.iter().any(|mask| mask == piece))
}

/// The piece's hidden part, its visible part and the copy of its hidden part
/// that can reach in front, each the piece's paint with its own alpha. All
/// three keep the piece's whole silhouette as their geometry, so they mesh
/// alike.
fn parts(piece: &Layer, between: &[Layer], sewn: Option<&Seam>) -> [Layer; 3] {
    let covers = between.iter().filter(|layer| {
        layer.blend == Blend::Normal && layer.opacity > COVERED && layer.arm_side().is_none()
    });
    let (h, w) = piece.image.shape();
    let at = |y: usize, x: usize| piece.centre(y, x);
    // A cover's soft edge must keep drawing over the arm, so the split is
    // hard. The other parts also paint the solid arm under the visible part,
    // so however a small render filters the cut, nothing shows through it.
    // They leave out the arm's soft outline there, which would thicken.
    let hidden = opacity(covers, piece.place, (h, w));
    let hidden = piece.image.zip(&hidden, |pixel, &alpha| {
        pixel[3] > 0 && f64::from(alpha) > COVERED
    });
    let solid = piece.image.map(|pixel| pixel[3] == u8::MAX);
    let inside = filter::minimum(&solid, (INSET, INSET));
    let mut behind = piece.clone();
    let mut front = piece.clone();
    let mut reach = piece.clone();
    let [front_name, reach_name] = copies(&piece.name);
    front.name = front_name;
    reach.name = reach_name;
    for y in 0..h {
        for x in 0..w {
            let alpha = piece.image[(y, x)][3];
            if alpha == 0 {
                continue;
            }
            if hidden[(y, x)] {
                front.image[(y, x)][3] = 0;
            } else if !inside[(y, x)] {
                behind.image[(y, x)][3] = 0;
                reach.image[(y, x)][3] = 0;
                continue;
            }
            let free = sewn.map_or(1.0, |seam| seam.free(at(y, x)));
            reach.image[(y, x)][3] = (f64::from(alpha) * free).round() as u8;
        }
    }
    [behind, front, reach]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::layers::Place;

    fn layer(name: &str, place: Place, pixel: [u8; 4]) -> Layer {
        let (h, w) = (place[3] as usize, place[2] as usize);
        Layer::new(name, place, Rgba8::new(h, w, pixel))
    }

    #[test]
    fn a_covered_arm_is_drawn_above_the_body_but_for_its_hidden_part() {
        let mut arm = layer("forearm-l", [0.0, 0.0, 20.0, 10.0], [200, 150, 100, 255]);
        for y in 0..10 {
            arm.image[(y, 0)][3] = 128;
        }
        let shadow = Layer {
            blend: Blend::Multiply,
            masks: vec!["forearm-l".to_owned()],
            ..layer(
                "topwear-cast-shadow",
                [0.0, 0.0, 20.0, 10.0],
                [128, 128, 128, 255],
            )
        };
        let torso = layer("torso", [10.0, 0.0, 20.0, 10.0], [50, 50, 50, 255]);
        let hair = layer("front hair", [0.0, 0.0, 30.0, 4.0], [20, 20, 20, 255]);
        let mut stack = Stack::new(dvec2(40.0, 20.0), vec![arm, shadow, torso, hair]);
        let made = split(&mut stack, |_| None);

        let names: Vec<&str> = stack.layers.iter().map(|l| l.name.as_str()).collect();
        let order = ["forearm-l", "topwear-cast-shadow", "torso"];
        let above = [
            "forearm-l-reach",
            "forearm-l-front",
            "topwear-cast-shadow-front-l",
        ];
        assert_eq!(names, [&order[..], &above, &["front hair"]].concat());
        assert_eq!(made.recast, [(above[2].to_owned(), "l")]);
        let recast = stack.piece(above[2]).unwrap();
        assert_eq!(recast.masks, ["forearm-l-front"]);
        assert_eq!(
            recast.image,
            stack.piece("topwear-cast-shadow").unwrap().image
        );
        let [behind, front, reach] =
            ["forearm-l", "forearm-l-front", "forearm-l-reach"].map(|n| stack.piece(n).unwrap());
        let piece = &behind.alpha;
        assert!(front.alpha == *piece && reach.alpha == *piece);
        for x in 0..20 {
            let alpha = |layer: &Layer| layer.image[(5, x)][3];
            let drawn = if x == 0 { 128 } else { 255 };
            let covered = x >= 10;
            assert_eq!(alpha(front), if covered { 0 } else { drawn }, "{x}");
            // The solid arm is painted under the visible part too, but not
            // its soft outline.
            let under = if x >= 3 { 255 } else { 0 };
            assert_eq!((alpha(behind), alpha(reach)), (under, under), "{x}");
        }
        assert_eq!(front.image[(5, 1)], [200, 150, 100, 255]);
        assert_eq!(behind.image[(5, 15)], [200, 150, 100, 255]);
    }

    #[test]
    fn a_sleeve_under_an_arm_stays_clear_of_the_arms_free_edge() {
        // The shirt reaches as far out as the arm that hides its sleeve.
        let shirt = layer("neck", [10.0, 0.0, 80.0, 100.0], [250, 250, 250, 255]);
        let arm = layer("upper-arm-l", [60.0, 0.0, 30.0, 100.0], [50, 50, 50, 255]);
        let mut stack = Stack::new(dvec2(120.0, 120.0), vec![shirt, arm]);
        tuck(&mut stack, |_| Some(dvec2(75.0, 0.0)), [100.0, 90.0]);
        let shirt = stack.piece("neck").unwrap();
        let alpha = |x: usize, y: usize| shirt.image[(y, x - 10)][3];
        // Farther down a lean takes the arm farther from the body, but what
        // is below the waist stays.
        for (y, clear) in [(20, 6), (40, 11), (59, 14), (92, 0)] {
            let row: Vec<u8> = (60..90).map(|x| alpha(x, y)).collect();
            let kept = row.iter().filter(|&&alpha| alpha > 127).count();
            assert!(kept.abs_diff(30 - clear) <= 1, "{y} {kept}");
            assert_eq!(alpha(30, y), 255);
        }
        assert_eq!(shirt.alpha, shirt.image.alpha_unit());
    }

    #[test]
    fn an_arm_already_above_the_body_is_left_alone() {
        let torso = layer("torso", [10.0, 0.0, 20.0, 10.0], [50, 50, 50, 255]);
        let arm = layer("forearm-l", [0.0, 0.0, 20.0, 10.0], [200, 150, 100, 255]);
        let stack = Stack::new(dvec2(40.0, 20.0), vec![torso, arm]);
        let mut same = stack.clone();
        split(&mut same, |_| None);
        assert_eq!(same, stack);
    }
}
