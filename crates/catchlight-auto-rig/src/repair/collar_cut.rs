use crate::grid::{Grid, Mask, Rgb, Window};
use crate::layers::{Blend, Layers, Region};
use crate::ops::label::{label, touching};
use crate::ops::math::argmax;
use crate::ops::morph::{close, dilate, disk, fill_holes, open};
use crate::ops::sample::distance;
use crate::paint::page_colour;
use crate::tags;

const COLLAR_MARGIN: f32 = 12.0;
const COLLAR_FIT: f32 = 12.0;
const COLLAR_SLIVER: usize = 3;
const COLLAR_ALPHA_FLOOR: f32 = 8.0 / 255.0;
const COLLAR_NECK_OPAQUE: f32 = 0.95;
const COLLAR_HIDDEN: f32 = 0.1;
const COLLAR_SEED_MIN: f64 = 0.02;
const COLLAR_EVIDENCE: f64 = 0.08;
const COLLAR_EVIDENCE_OPEN: usize = 2;
const COLLAR_ACROSS: f64 = 0.75;
const COLLAR_ISLAND: f64 = 0.9;
const COLLAR_SLACK: usize = 2;
const COLLAR_NECKLINE: f64 = 0.05;
const COLLAR_FEATHER: f64 = 1.0;

fn gap(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).abs() + (a[1] - b[1]).abs() + (a[2] - b[2]).abs()) / 3.0
}

fn collar_seed(over_neck: &Mask, worse: &Mask, hidden: &Mask, neck_opaque: &Mask) -> Mask {
    let labels = label(&open(over_neck, &disk(1), 1), false);
    let neck_area = neck_opaque.count() as f64;
    let areas = labels.areas();
    let mass = open(worse, &disk(COLLAR_EVIDENCE_OPEN), 1);
    let wrong = labels.counts(&mass);
    let boxes = labels.windows_within(&mass);
    let tucked = labels.counts(&dilate(hidden, &disk(COLLAR_SLACK + 1), 1));
    let across = |index: usize| {
        let Some(window) = boxes[index] else {
            return false;
        };
        let rows = Window {
            x0: 0,
            x1: mass.w(),
            ..window
        };
        let width = neck_opaque.crop(rows).bounds().map_or(0, |span| span.w());
        let band = labels.mask(index + 1).and(&mass).any_column();
        let band = band.into_iter().filter(|&set| set).count();
        band as f64 >= COLLAR_ACROSS * width as f64
    };
    labels.mask_where(|found| {
        let index = found - 1;
        areas[index] as f64 >= COLLAR_SEED_MIN * neck_area
            && (wrong[index] as f64 >= COLLAR_EVIDENCE * neck_area
                || tucked[index] > 0
                || across(index))
    })
}

fn collar_interior(
    layers: &Layers,
    at: usize,
    src: &Rgb,
    page: [f32; 3],
    figure: &Mask,
    neck_opaque: &Mask,
) -> Option<Mask> {
    let (h, w) = neck_opaque.shape();
    let part = &layers.parts[at];
    let opacity = part.opacity as f32;
    let alpha = layers.own_canvas_alpha(part).map(|&a| a * opacity);
    let present = alpha.map(|&a| a > COLLAR_ALPHA_FLOOR);
    if !present.and(neck_opaque).any() {
        return None;
    }
    let mut front = alpha.map(|_| 0.0_f32);
    let mut front_head = front.clone();
    let mut front_hair = front.clone();
    for other in &layers.parts[at + 1..] {
        let opacity = other.opacity as f32;
        let alpha = layers.own_canvas_alpha(other);
        let raise = |out: &mut f32, &alpha: &f32| *out = out.max(alpha * opacity);
        front.zip_apply(&alpha, raise);
        match other.region {
            Some(Region::Head | Region::Ears) => front_head.zip_apply(&alpha, raise),
            Some(Region::Hair) => front_hair.zip_apply(&alpha, raise),
            _ => {}
        }
    }

    let (behind, backing) = layers.composite(&layers.parts[..at], page.map(|v| v / 255.0));
    let colour = layers.canvas_rgb(part);
    let deep = distance(neck_opaque);
    let mut worse = layers.blank_mask();
    let cand = Grid::from_fn(h, w, |y, x| {
        let at = (y, x);
        let a = alpha[at];
        let under = behind[at].map(|v| v * 255.0);
        let shown = std::array::from_fn(|c| colour[at][c] * 255.0 * a + under[c] * (1.0 - a));
        let off_behind = gap(under, src[at]);
        worse[at] = gap(shown, src[at]) - off_behind > COLLAR_MARGIN && off_behind <= COLLAR_FIT;
        let redundant = deep[at] > 1.0 + COLLAR_FEATHER && off_behind <= COLLAR_MARGIN;
        present[at]
            && front[at] <= COLLAR_HIDDEN
            && (worse[at] || redundant)
            && (backing[at] >= 0.5 || !figure[at])
    });
    let hidden = Grid::from_fn(h, w, |y, x| {
        let at = (y, x);
        present[at]
            && neck_opaque[at]
            && front_head[at] > COLLAR_HIDDEN
            && front_hair[at] <= COLLAR_HIDDEN
    });
    let seed = collar_seed(&cand.and(neck_opaque), &worse, &hidden, neck_opaque);
    if !seed.any() {
        return None;
    }
    let reach = dilate(&cand, &disk(COLLAR_SLACK), 1).or(&hidden);
    let cut = touching(&reach, &seed).and(&cand.or(&hidden));
    let small = COLLAR_SEED_MIN * neck_opaque.count() as f64;
    let neck = neck_opaque.zip(&front_hair, |&neck, &hair| neck && hair <= COLLAR_HIDDEN);
    let cut = cut.or(&stranded(&present.and_not(&cut), &cut, small, &neck));
    Some(cut.or(&above_neckline(&present.and_not(&cut), neck_opaque)))
}

fn above_neckline(rest: &Mask, neck_opaque: &Mask) -> Mask {
    let width = neck_opaque.any_column().into_iter().filter(|&set| set);
    let radius = (COLLAR_NECKLINE * width.count() as f64).round_ties_even() as usize;
    let solid = open(rest, &disk(radius.max(COLLAR_SLIVER)), 1);
    let mut out = solid.map(|_| false);
    for x in 0..rest.w() {
        let top = (0..rest.h()).find(|&y| solid[(y, x)]).unwrap_or(0);
        for y in 0..top {
            out[(y, x)] = rest[(y, x)] && neck_opaque[(y, x)];
        }
    }
    out
}

fn stranded(rest: &Mask, cut: &Mask, small: f64, neck: &Mask) -> Mask {
    let labels = label(&open(rest, &disk(COLLAR_SLIVER), 1), false);
    let areas = labels.areas();
    let over = labels.counts(neck);
    let solid = labels.mask_where(|found| {
        let area = areas[found - 1] as f64;
        area >= small
            && (over[found - 1] as f64 / area < COLLAR_ISLAND || found == 1 + argmax(&areas))
    });
    let near_solid = dilate(&solid, &disk(COLLAR_SLIVER + 1), 1);
    let near_cut = dilate(cut, &disk(COLLAR_SLIVER + 1), 1);
    let scraps = Grid::from_fn(rest.h(), rest.w(), |y, x| {
        let at = (y, x);
        rest[at] && (!near_solid[at] || !solid[at] && near_cut[at])
    });
    let seed = scraps.and(&dilate(cut, &disk(COLLAR_SLACK), 1));
    touching(&scraps, &seed)
}

pub fn collar_cut(layers: &mut Layers) {
    let (Some(source), Some(neck_index)) = (&layers.source, layers.position("neck")) else {
        return;
    };
    let neck = &layers.parts[neck_index];
    if !neck.masks.is_empty() || neck.blend != Blend::Normal {
        return;
    }
    let neck_opaque = layers
        .own_canvas_alpha(neck)
        .map(|&alpha| alpha >= COLLAR_NECK_OPAQUE);
    let garments: Vec<usize> = (neck_index + 1..layers.parts.len())
        .filter(|&index| {
            let part = &layers.parts[index];
            tags::is_body_garment(&tags::norm(&part.name))
                && part.masks.is_empty()
                && part.blend == Blend::Normal
        })
        .collect();
    if !neck_opaque.any() || garments.is_empty() {
        return;
    }
    let src = source.to_rgb();
    let page = page_colour(source);
    let drawn = src.map(|&pixel| gap(pixel, page) > COLLAR_MARGIN);
    let figure = fill_holes(&close(&drawn, &disk(3), 1));
    for index in garments.into_iter().rev() {
        let cut = collar_interior(layers, index, &src, page, &figure, &neck_opaque);
        let Some(cut) = cut.filter(Mask::any) else {
            continue;
        };
        let fade = distance(&cut.not())
            .map(|&away| (1.0 - away / (1.0 + COLLAR_FEATHER)).clamp(0.0, 1.0) as f32);
        let part = &mut layers.parts[index];
        let fade = part.sample_canvas(&fade);
        part.image.zip_apply(&fade, |pixel, &fade| {
            let keep = (1.0 - fade).clamp(0.0, 1.0);
            pixel[3] = (f32::from(pixel[3]) * keep).round_ties_even() as u8;
        });
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::grid::Grid;
    use crate::layers::{Layers, Part};

    #[test]
    fn cloth_over_the_drawn_neck_is_cut() {
        let drawn = |y: usize, x: usize| match (y, x) {
            (20..90, 40..80) => [230, 190, 170],
            (90..110, 20..100) => [60, 60, 120],
            _ => [250; 3],
        };
        let neck = Grid::new(70, 40, [230, 190, 170, 255]);
        let cloth = Grid::new(50, 80, [60, 60, 120, 255]);
        let mut layers = Layers {
            width: 120,
            height: 120,
            parts: vec![
                Part::new("neck", [40.0, 20.0, 40.0, 70.0], neck),
                Part::new("topwear", [20.0, 60.0, 80.0, 50.0], cloth),
            ],
            source: Some(Grid::from_fn(120, 120, drawn)),
            mattes: BTreeMap::new(),
            head: None,
        };
        super::collar_cut(&mut layers);
        let alpha = layers.parts[1].image.alpha();
        let count = |value: u8| alpha.data().iter().filter(|&&v| v == value).count();
        assert_eq!((count(0), count(255)), (2404, 1506));
        assert_eq!(alpha.column(40)[28..33], [0, 0, 128, 255, 255]);
        assert_eq!(alpha.column(2)[28..33], [0, 0, 0, 128, 255]);
    }
}
