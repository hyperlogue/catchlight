//! The finer pieces of an eye given as its white, iris and lash: the opening
//! the lids close, the white hidden behind them, the lower lash and the lid
//! crease.

use std::collections::BTreeMap;

use crate::grid::Rgba8;
use crate::lashsplit::eyelash_split;
use crate::layer_stack::plain;
use crate::layers::{Layers, Part};
use crate::ops::morph::{dilate, disk};
use crate::paint::nc_fill;
use crate::repair::lid_crease;
use crate::rig::frame::SIDES;
use crate::rig::layers::Layer;

/// How far the white reaches past the drawn opening, as a share of the
/// opening's height: further than the lids part at their widest.
const BEHIND_LIDS: f64 = 0.35;

pub fn separate(layers: &mut Vec<Layer>) {
    for side in SIDES {
        open(layers, side);
    }
    split_lashes(layers);
}

/// Let the lids close over the white: what it shows becomes the eye's
/// opening, and the white itself goes on behind the lids.
fn open(layers: &mut Vec<Layer>, side: &str) {
    let aperture = format!("eye-aperture-{side}");
    let white = format!("eyewhite-{side}");
    let Some(at) = layers.iter().position(|l| l.tag == white && plain(l)) else {
        return;
    };
    if layers.iter().any(|l| l.tag == aperture) {
        return;
    }
    let layer = &mut layers[at];
    let solid = layer.image.map(|pixel| pixel[3] > 127);
    let rows = || solid.cells().filter(|(_, _, hit)| **hit).map(|cell| cell.0);
    let (Some(top), Some(bottom)) = (rows().min(), rows().max()) else {
        return;
    };
    let opening = layer.image.map(|pixel| [255, 255, 255, pixel[3]]);
    let mut opening = Layer::new(aperture.clone(), layer.place, opening);
    opening.opacity = 0.0;

    let by = (BEHIND_LIDS * (bottom + 1 - top) as f64).ceil() as usize;
    let known = solid.pad(by, by, by, by, false);
    let paint = layer.image.pad(by, by, by, by, [0; 4]);
    let behind = dilate(&known, &disk(by), 1);
    let fill = nc_fill(&paint.rgb(), &known, 0.5 * by as f64);
    let image = Rgba8::from_fn(paint.h(), paint.w(), |y, x| {
        let at = (y, x);
        let [r, g, b] = if known[at] {
            [paint[at][0], paint[at][1], paint[at][2]]
        } else {
            fill[at].map(|v| v.clamp(0.0, 255.0) as u8)
        };
        [r, g, b, if behind[at] { 255 } else { 0 }]
    });
    let [x, y, w, h] = layer.place;
    let step = layer.texels_per_unit().recip() * by as f64;
    let place = [x - step.x, y - step.y, w + 2.0 * step.x, h + 2.0 * step.y];
    *layer = Layer {
        masks: vec![aperture],
        tag: layer.tag.clone(),
        ..Layer::new(layer.name.clone(), place, image)
    };
    layers.insert(at, opening);
}

/// A lash drawn in one piece closes as a whole. Cut off the lower lash and
/// the crease above, which move on their own.
fn split_lashes(layers: &mut Vec<Layer>) {
    let given = |tag: String| layers.iter().any(|l| l.tag == tag);
    let whole = SIDES.into_iter().filter(|side| {
        let cut = [
            "eyelash-bottom",
            "eyelid-crease",
            "eyelid-top",
            "eyelid-bottom",
        ];
        given(format!("eye-aperture-{side}"))
            && !cut.iter().any(|piece| given(format!("{piece}-{side}")))
    });
    let lashes: Vec<String> = whole.map(|side| format!("eyelash-{side}")).collect();
    let mut near = Layers {
        width: 0,
        height: 0,
        parts: Vec::new(),
        source: None,
        mattes: BTreeMap::new(),
        head: None,
    };
    for layer in layers.iter() {
        let socket = layer.tag == "face" || layer.tag.starts_with("eye-aperture-");
        if socket || (lashes.contains(&layer.tag) && plain(layer)) {
            near.parts
                .push(Part::new(&layer.tag, layer.place, layer.image.clone()));
        }
    }
    eyelash_split(&mut near);
    lid_crease(&mut near);
    for lash in lashes {
        let Some(at) = layers.iter().position(|l| l.tag == lash && plain(l)) else {
            continue;
        };
        let Some(upper) = near.get(&lash) else {
            continue;
        };
        let whole = std::mem::replace(&mut layers[at].image, upper.image.clone());
        layers[at].alpha = upper.image.alpha_unit();
        let side = &lash[lash.len() - 2..];
        let cut = near
            .parts
            .iter()
            .filter(|part| part.name != lash && part.name.starts_with("eyel"))
            .filter(|part| part.name.ends_with(side))
            .map(|part| {
                let image = run_under(&part.image, &whole);
                Layer::new(part.name.clone(), part.place, image)
            });
        layers.splice(at..at, cut.collect::<Vec<_>>());
    }
}

/// Pieces that only meet show a hairline between them once scaled. Carry a cut
/// piece a little way under the solid paint it was cut from.
fn run_under(piece: &Rgba8, whole: &Rgba8) -> Rgba8 {
    let by = (piece.w() / 100).max(2);
    let near = dilate(&piece.map(|pixel| pixel[3] > 0), &disk(by), 1);
    let under = whole.zip(&near, |&pixel, &near| {
        (near && pixel[3] == 255).then_some(pixel)
    });
    piece.zip(&under, |&own, under| match under {
        Some(under) if own[3] == 0 => *under,
        _ => own,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eye() -> Vec<Layer> {
        // Shaded under the lid, as an author paints it.
        let white = Rgba8::from_fn(20, 40, |y, x| {
            let (dx, dy) = ((x as f64 - 19.5) / 20.0, (y as f64 - 9.5) / 10.0);
            let shade = if y < 6 { 170 } else { 245 };
            [
                shade,
                shade,
                shade,
                if dx * dx + dy * dy < 1.0 { 255 } else { 0 },
            ]
        });
        let lash = Rgba8::from_fn(30, 50, |y, x| {
            let curve = ((x as f64 - 24.5) / 25.0).powi(2) * 12.5;
            let upper = (y as f64 - 2.0 - curve).abs() < 2.0;
            let lower = (y as f64 - 27.0 + curve).abs() < 1.5;
            [50, 30, 30, if upper || lower { 255 } else { 0 }]
        });
        vec![
            Layer::new(
                "face",
                [0.0, 0.0, 100.0, 100.0],
                Rgba8::new(100, 100, [240, 200, 180, 255]),
            ),
            Layer::new("eyewhite-l", [30.0, 40.0, 40.0, 20.0], white),
            Layer::new("eyelash-l", [25.0, 35.0, 50.0, 30.0], lash),
        ]
    }

    #[test]
    fn a_plain_eye_gains_an_opening_and_a_lower_lash_and_keeps_its_paint() {
        let given = eye();
        let mut layers = given.clone();
        separate(&mut layers);
        let names: Vec<&str> = layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "face",
                "eye-aperture-l",
                "eyewhite-l",
                "eyelash-bottom-l",
                "eyelash-l"
            ]
        );
        let [opening, white] = [&layers[1], &layers[2]];
        assert_eq!((opening.opacity, opening.place), (0.0, given[1].place));
        assert_eq!(white.masks, ["eye-aperture-l"]);
        let by = (white.image.h() - 20) / 2;
        assert!(by >= 7);
        assert!((white.place[0] - (30.0 - by as f64)).abs() < 1e-9);
        for (y, x, pixel) in given[1].image.cells().filter(|cell| cell.2[3] == 255) {
            assert_eq!(white.image[(y + by, x + by)], *pixel);
        }
        for (y, x, pixel) in given[2].image.cells() {
            let cut = [&layers[3], &layers[4]].map(|l| l.image[(y, x)][3]);
            assert_eq!(cut[0].max(cut[1]), pixel[3]);
        }
        let overlap = layers[3]
            .alpha
            .zip(&layers[4].alpha, |a, b| a.min(*b) > 0.5);
        assert!(overlap.any());
    }

    #[test]
    fn an_eye_given_in_its_finer_pieces_is_left_alone() {
        let mut layers = eye();
        separate(&mut layers);
        let cut: Vec<_> = layers.iter().map(|l| (l.name.clone(), l.place)).collect();
        let images: Vec<_> = layers.iter().map(|l| l.image.clone()).collect();
        separate(&mut layers);
        assert_eq!(
            cut,
            layers
                .iter()
                .map(|l| (l.name.clone(), l.place))
                .collect::<Vec<_>>()
        );
        assert!(
            layers
                .iter()
                .zip(&images)
                .all(|(l, image)| l.image == *image)
        );
    }
}
