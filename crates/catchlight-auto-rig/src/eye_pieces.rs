//! The finer pieces of an eye given as its white, iris and lash: the opening
//! the lids close, the white hidden behind them, the lower lash and the lid
//! crease.

use std::collections::BTreeMap;

use glam::{DVec2, dvec2};

use crate::grid::{Mask, Rgba8, Window};
use crate::lashsplit::eyelash_split;
use crate::layers::{Layers, Part};
use crate::ops::label::label;
use crate::ops::math::{median_rgb, smoothstep};
use crate::ops::morph::{dilate, disk};
use crate::ops::sample::distance;
use crate::paint::nc_fill;
use crate::repair::lid_crease;
use crate::rig::frame::SIDES;
use crate::rig::layers::{Layer, Rect, SOLID, opacity};

/// How far the white reaches past the drawn opening, as a share of the
/// opening's height: further than the lids part at their widest.
const BEHIND_LIDS: f64 = 0.35;

/// How much of a scrap in the nose's layer lies on an eye that owns it.
const ON_EYE: f64 = 0.35;

/// How far beside the opening a face can keep the eye's white, in the
/// opening's widths.
const RIM: f64 = 0.2;

/// How far the colour of drawn lines is from the skin's around them.
const INK: f32 = 40.0;

/// How near a line its faint rim lies, in pixels of the picture.
const LINE_RIM: f64 = 3.0;

/// Paint with this alpha looks the same under a second coat of itself. Lines
/// cut out of a drawing are rarely quite solid.
const SOLID_INK: u8 = 240;

/// How opaque a lid is that hides the eye behind it.
const HIDES: f64 = 0.9;
/// How far the opening goes on under the edge of a lid, in the opening's widths,
/// and the share of it that has to lie farther behind for the rest to be cut off.
const UNDER_LID: f64 = 0.02;
const BEHIND: f64 = 0.04;
/// The least share of the opening that is in view. Less is a chink in a shut eye.
const IN_VIEW: f64 = 0.05;

pub fn separate(layers: &mut Vec<Layer>) {
    for side in SIDES {
        open(layers, side);
        uncovered(layers, side);
    }
    split_lashes(layers);
    for side in SIDES {
        crease(layers, side);
        corner(layers, side);
        rim(layers, side);
    }
}

/// A crease cut out around a line of the lash keeps the faint rim of that line,
/// which would stay behind as the lash moves. Hand it on.
fn crease(layers: &mut Vec<Layer>, side: &str) {
    let find = |tag: &str| {
        let tag = format!("{tag}-{side}");
        layers.iter().position(|l| l.tag == tag && l.plain())
    };
    let (Some(at), Some(lash)) = (find("eyelid-crease"), find("eyelash")) else {
        return;
    };
    let crease = &layers[at];
    let ink = opacity([&layers[lash]], crease.place, crease.image.shape());
    let ink = ink.map(|&alpha| f64::from(alpha) > SOLID);
    if !ink.any() {
        return;
    }
    let marks = label(&crease.image.map(|pixel| pixel[3] > 10), true);
    let near = distance(&ink.not()).map(|&away| away <= LINE_RIM);
    let (near, whole) = (marks.counts(&near), marks.areas());
    let rim = |mark: usize| 2 * near[mark - 1] > whole[mark - 1];
    let Some(moved) = crease.cut_out(&marks.mask_where(rim), &crease.name) else {
        return;
    };
    let rest = crease.cut_out(&marks.mask_where(|mark| !rim(mark)), &crease.name);
    layers[lash] = layers[lash].over(&moved);
    match rest {
        Some(rest) => {
            let tag = layers[at].tag.clone();
            layers[at] = Layer { tag, ..rest };
        }
        None => drop(layers.remove(at)),
    }
}

/// On a turned head the nose is cut out right beside the farther eye, and can
/// bring scraps of its corner along. Hand them to the eye, which closes over
/// them.
fn corner(layers: &mut Vec<Layer>, side: &str) {
    let own = ["eye-aperture", "eyelash"].map(|tag| format!("{tag}-{side}"));
    let bounds = layers
        .iter()
        .filter(|layer| own.contains(&layer.tag))
        .map(|layer| layer.bbox(SOLID));
    let Some(eye) = Rect::union_all(bounds) else {
        return;
    };
    let Some(at) = layers.iter().position(|l| l.tag == "nose" && l.plain()) else {
        return;
    };
    let nose = &mut layers[at];
    let pieces = label(&nose.image.map(|pixel| pixel[3] > 4), true);
    let mut paint = vec![[0.0; 2]; pieces.count];
    for (y, x, &piece) in pieces.map.cells().filter(|cell| *cell.2 > 0) {
        let p = nose.centre(y, x);
        let alpha = f64::from(nose.image[(y, x)][3]);
        let [whole, inside] = &mut paint[piece as usize - 1];
        *whole += alpha;
        let on = (eye.x0..=eye.x1).contains(&p.x) && (eye.y0..=eye.y1).contains(&p.y);
        *inside += if on { alpha } else { 0.0 };
    }
    let scraps = pieces.mask_where(|piece| {
        let [whole, inside] = paint[piece - 1];
        inside >= ON_EYE * whole
    });
    if !scraps.any() {
        return;
    }
    let kept = |keep: bool| {
        nose.image.zip(&scraps, |&[r, g, b, a], &scrap| {
            [r, g, b, if scrap == keep { a } else { 0 }]
        })
    };
    let scrap = Layer::new(format!("eye-corner-{side}"), nose.place, kept(true));
    nose.image = kept(false);
    nose.alpha = nose.image.alpha_unit();
    layers.insert(at + 1, scrap);
}

/// Let the lids close over the white: what it shows becomes the eye's
/// opening, and the white itself goes on behind the lids.
fn open(layers: &mut Vec<Layer>, side: &str) {
    let aperture = format!("eye-aperture-{side}");
    let white = format!("eyewhite-{side}");
    let Some(at) = layers.iter().position(|l| l.tag == white && l.plain()) else {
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
    let image = paint.like(|at| {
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

/// The eye can be painted on behind a lid that is half shut. Only what the lid
/// leaves in view is its opening.
fn uncovered(layers: &mut [Layer], side: &str) {
    let find = |kind: &str| {
        let tag = format!("{kind}-{side}");
        layers.iter().position(|l| l.tag == tag)
    };
    let (Some(at), Some(white)) = (find("eye-aperture"), find("eyewhite")) else {
        return;
    };
    let lids = ["eyelid-top", "eyelid-bottom"].map(find).into_iter();
    let lids: Vec<&Layer> = lids
        .flatten()
        .filter(|&lid| lid > white)
        .map(|lid| &layers[lid])
        .collect();
    let opening = &layers[at];
    let open = opening.image.map(|pixel| pixel[3] > 127);
    let Some(bounds) = open.bounds().filter(|_| !lids.is_empty()) else {
        return;
    };
    let seen = open.like(|(y, x)| {
        let p = opening.centre(y, x);
        let hides = |lid: &&Layer| lid.opacity * lid.sample(p) > HIDES;
        open[(y, x)] && !lids.iter().any(hides)
    });
    let under = (UNDER_LID * bounds.w() as f64).max(2.0);
    let away = distance(&seen.not());
    let behind = open.like(|at| open[at] && away[at] > under);
    let share = |of: &Mask| of.count() as f64 / open.count() as f64;
    if share(&behind) < BEHIND || share(&seen) < IN_VIEW {
        return;
    }
    let opening = &mut layers[at];
    opening.image = opening.image.zip(&away, |&[r, g, b, alpha], &away| {
        let kept = (under + 0.5 - away).clamp(0.0, 1.0);
        [r, g, b, (f64::from(alpha) * kept).round() as u8]
    });
    opening.alpha = opening.image.alpha_unit();
}

/// The face can keep a sliver of the eye's white beside the opening. Lift it
/// onto the eye, so that both together still show what was drawn.
fn rim(layers: &mut Vec<Layer>, side: &str) {
    let find = |tag: String| layers.iter().position(|l| l.tag == tag);
    let (Some(opening), Some(white), Some(at)) = (
        find(format!("eye-aperture-{side}")),
        find(format!("eyewhite-{side}")),
        layers.iter().position(|l| l.tag == "face" && l.plain()),
    ) else {
        return;
    };
    let Some(eye) = layers[opening].bbox(SOLID) else {
        return;
    };
    let (opening, white, face) = (&layers[opening], &layers[white], &layers[at]);
    let shown = white.image.cells().filter(|(y, x, pixel)| {
        let p = white.to_canvas(dvec2(*x as f64 + 0.5, *y as f64 + 0.5));
        pixel[3] == 255 && opening.sample(p) > SOLID
    });
    let shown: Vec<[f32; 3]> = shown
        .map(|(_, _, &[r, g, b, _])| [r, g, b].map(f32::from))
        .collect();
    let around = eye.pad(0.0, 2.0 * RIM * eye.w());
    let start = face.to_texel(dvec2(around.x0, around.y0)).max(DVec2::ZERO);
    let end = face.to_texel(dvec2(around.x1, around.y1)).min(face.size());
    if shown.is_empty() || !start.cmplt(end - 1.0).all() {
        return;
    }
    let window = Window {
        y0: start.y as usize,
        y1: end.y as usize,
        x0: start.x as usize,
        x1: end.x as usize,
    };
    let patch = face.image.crop(window);
    let open = patch.like(|(y, x)| {
        let texel = dvec2((x + window.x0) as f64, (y + window.y0) as f64) + 0.5;
        opening.sample(face.to_canvas(texel)) > SOLID
    });
    let reach = RIM * eye.w() * face.texels_per_unit().x;
    let away = distance(&open.not());
    let rgb = patch.rgb();
    let beside = patch.like(|at| away[at] > reach && patch[at][3] == 255);
    if !beside.any() {
        return;
    }
    // The outline of the cheek can run right beside the eye.
    let tone = median_rgb(&rgb.select(&beside));
    let plain_skin = rgb.zip(&beside, |colour, &beside| {
        beside && (0..3).all(|c| (colour[c] - tone[c]).abs() < INK)
    });
    let skin = nc_fill(&rgb, &plain_skin, 0.5 * reach);
    // Above this the upper lid is, which is shaded and never this white.
    let lid = face.to_texel(dvec2(eye.x0, eye.y0 + 0.3 * eye.h())).y - start.y.floor();
    let lid = lid.max(0.0) as usize;
    let white = median_rgb(&shown);
    let mut lifted = Rgba8::new(patch.h(), patch.w(), [0; 4]);
    let mut left = patch.clone();
    for (y, x, &[.., alpha]) in patch.cells() {
        let i = (y, x);
        let toward = [0, 1, 2].map(|c| f64::from(white[c] - skin[i][c]));
        let off = [0, 1, 2].map(|c| f64::from(rgb[i][c] - skin[i][c]));
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let far = dot(toward, toward);
        if open[i] || y < lid || away[i] > reach || alpha < 255 || far < 20.0 * 20.0 {
            continue;
        }
        let share = (dot(off, toward) / far).clamp(0.0, 1.0);
        let taken =
            smoothstep((share - 0.25) / 0.15) * smoothstep((reach - away[i]) / (0.3 * reach));
        let cover = (255.0 * share * taken).round();
        if cover == 0.0 {
            continue;
        }
        let byte = |v: f64| v.round().clamp(0.0, 255.0) as u8;
        let kept = [0, 1, 2].map(|c| byte(f64::from(skin[i][c]) + (1.0 - taken) * off[c]));
        let [r, g, b] = [0, 1, 2].map(|c| {
            let over = f64::from(rgb[i][c]) - (1.0 - cover / 255.0) * f64::from(kept[c]);
            byte(over * 255.0 / cover)
        });
        lifted[i] = [r, g, b, cover as u8];
        let [r, g, b] = kept;
        left[i] = [r, g, b, 255];
    }
    if lifted.data().iter().all(|pixel| pixel[3] == 0) {
        return;
    }
    let mut rim = Layer::new(format!("eye-rim-{side}"), face.place_of(window), lifted);
    rim.tag = format!("eye-corner-{side}");
    layers[at].image.paste(window.y0, window.x0, &left);
    layers.insert(at + 1, rim);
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
        if socket || (lashes.contains(&layer.tag) && layer.plain()) {
            near.parts
                .push(Part::new(&layer.tag, layer.place, layer.image.clone()));
        }
    }
    eyelash_split(&mut near);
    lid_crease(&mut near);
    for lash in lashes {
        let Some(at) = layers.iter().position(|l| l.tag == lash && l.plain()) else {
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
pub fn run_under(piece: &Rgba8, whole: &Rgba8) -> Rgba8 {
    let by = (piece.w() / 100).max(2);
    let near = dilate(&piece.map(|pixel| pixel[3] > 127), &disk(by), 1);
    let under = whole.zip(&near, |&pixel, &near| {
        (near && pixel[3] >= SOLID_INK).then_some(pixel)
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
    fn an_opening_ends_where_a_lid_hides_the_eye() {
        let lid = |rows: usize, alpha: u8| {
            let image = Rgba8::new(rows, 44, [240, 200, 180, alpha]);
            Layer::new("eyelid-top-l", [28.0, 36.0, 44.0, rows as f64], image)
        };
        // How many rows of the opening are left in its middle.
        let open = |lid: Layer| {
            let mut layers = eye();
            layers.insert(2, lid);
            separate(&mut layers);
            let opening = layers.iter().find(|l| l.tag == "eye-aperture-l");
            let column = opening.unwrap().alpha.column(20);
            column.iter().filter(|&&alpha| alpha > 0.5).count()
        };
        assert_eq!(open(lid(14, 255)), 12);
        // Neither the edge of a lid cuts it off, nor a shade, nor a shut eye.
        assert_eq!(open(lid(5, 255)), 20);
        assert_eq!(open(lid(14, 120)), 20);
        assert_eq!(open(lid(26, 255)), 20);
    }

    fn composite(layers: &[Layer]) -> Rgba8 {
        let mut page = Rgba8::new(100, 100, [255; 4]);
        for layer in layers.iter().filter(|layer| layer.opacity > 0.0) {
            let at = layer.place.map(|v| v as usize);
            assert_eq!([at[2], at[3]], [layer.image.w(), layer.image.h()]);
            crate::ops::pil::alpha_composite(&mut page, &layer.image, (at[1], at[0]));
        }
        page
    }

    #[test]
    fn scraps_of_an_eye_go_with_it_and_not_with_the_nose_or_the_face() {
        let mut layers = eye();
        // A sliver of the white, left on the face beside the opening.
        for y in 46..54 {
            for x in 26..30 {
                layers[0].image[(y, x)] = [245, 245, 245, 255];
            }
        }
        let nose = Rgba8::from_fn(50, 20, |y, x| match (y, x) {
            (40..50, 4..10) => [150, 90, 80, 200],
            (0..8, 14..20) => [60, 40, 40, 180],
            _ => [0; 4],
        });
        layers.insert(1, Layer::new("nose", [12.0, 40.0, 20.0, 50.0], nose));
        let layers = layers.into_iter().map(|mut layer| {
            layer.alpha = layer.image.alpha_unit();
            layer
        });
        let given: Vec<Layer> = layers.collect();
        let mut layers = given.clone();
        for side in SIDES {
            corner(&mut layers, side);
            open(&mut layers, side);
            rim(&mut layers, side);
        }
        let names: Vec<&str> = layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "face",
                "eye-rim-l",
                "nose",
                "eye-corner-l",
                "eye-aperture-l",
                "eyewhite-l",
                "eyelash-l"
            ]
        );
        let [face, rim, nose, corner] = [0, 1, 2, 3].map(|at| &layers[at]);
        assert!([rim, corner].iter().all(|l| l.tag == "eye-corner-l"));
        let skin = face.image[(50, 27)];
        assert!(skin[2] < 190, "{skin:?}");
        assert_eq!([nose.image[(4, 16)][3], nose.image[(44, 6)][3]], [0, 200]);
        assert_eq!(
            [corner.image[(4, 16)][3], corner.image[(44, 6)][3]],
            [180, 0]
        );
        // Both skins together still show what was drawn.
        let count = |layers: &[Layer], n: usize| composite(&layers[..n]);
        for (a, b) in count(&given, 2).data().iter().zip(count(&layers, 4).data()) {
            assert!((0..3).all(|c| a[c].abs_diff(b[c]) <= 2), "{a:?} {b:?}");
        }
    }

    #[test]
    fn the_faint_rim_of_a_line_of_the_lash_leaves_the_crease() {
        let drawn = |name: &str, alpha: fn(usize, usize) -> u8| {
            let image = Rgba8::from_fn(30, 50, |y, x| [50, 30, 30, alpha(y, x)]);
            Layer::new(name, [25.0, 35.0, 50.0, 30.0], image)
        };
        let given = vec![
            eye().remove(0),
            drawn("eyelid-crease-l", |y, x| match (y, x) {
                (3 | 6, 10..40) => 90,
                (14, 20..40) => 200,
                _ => 0,
            }),
            drawn("eyelash-l", |y, x| match (y, x) {
                (4 | 5, 10..40) | (20..25, _) => 255,
                _ => 0,
            }),
        ];
        let mut layers = given.clone();
        layers[1].name = "fold".to_owned();
        separate(&mut layers);
        let [left, lash] = [&layers[1], &layers[2]];
        assert_eq!((&*left.name, &*left.tag), ("fold", "eyelid-crease-l"));
        assert_eq!(left.place, [45.0, 49.0, 20.0, 1.0]);
        assert_eq!([lash.image[(3, 20)][3], lash.image[(14, 30)][3]], [90, 0]);
        let (before, after) = (composite(&given), composite(&layers));
        for (a, b) in before.data().iter().zip(after.data()) {
            assert!((0..3).all(|c| a[c].abs_diff(b[c]) <= 1), "{a:?} {b:?}");
        }
    }

    #[test]
    fn a_cut_runs_under_ink_that_is_not_quite_solid() {
        let whole = Rgba8::from_fn(10, 40, |y, _| [50, 30, 30, if y < 9 { 244 } else { 0 }]);
        let mut piece = whole.clone();
        piece.fill_where(&whole.like(|(y, x)| y < 4 && x != 30), [0; 4]);
        for y in 0..4 {
            piece[(y, 30)][3] = 9;
        }
        let under = run_under(&piece, &whole);
        let alpha = |y, x| under[(y, x)][3];
        assert_eq!([alpha(3, 10), alpha(2, 10), alpha(1, 10)], [244, 244, 0]);
        // It does not grow from a faint trace.
        assert_eq!([alpha(0, 30), alpha(0, 29)], [9, 0]);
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
