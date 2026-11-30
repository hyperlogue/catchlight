use std::ops::Range;

use crate::figure::{PAGE_TOLERANCE, figure_mask};
use crate::grid::{Gray, Mask, Rgba8, Window};
use crate::layers::{Layers, Order, Part, Region};
use crate::ops::filter::gaussian;
use crate::ops::label::{label, runs};
use crate::ops::math::{interp, median};
use crate::ops::morph::{close_1d, dilate, disk, open};

const UNCLAIMED_COVER: f32 = 0.25;
const UNCLAIMED_OPEN: usize = 2;
const UNCLAIMED_PIECE: f64 = 0.004;
const UNCLAIMED_MIN: f64 = 0.02;
const UNCLAIMED_FEATHER: f64 = 0.6;

fn large(mask: &Mask, eight: bool, figure: &Mask) -> Mask {
    let least = UNCLAIMED_PIECE * figure.count() as f64;
    let labels = label(mask, eight);
    let areas = labels.areas();
    labels.mask_where(|found| areas[found - 1] as f64 >= least)
}

fn unclaimed(layers: &Layers, figure: &Mask) -> Mask {
    let mut cover = Gray::new(layers.height, layers.width, 0.0);
    for part in &layers.parts {
        let opacity = part.opacity as f32;
        cover.zip_apply(&layers.own_canvas_alpha(part), |cover, &alpha| {
            *cover = cover.max(alpha * opacity);
        });
    }
    let head = layers
        .parts
        .iter()
        .filter(|part| {
            matches!(
                part.region,
                Some(Region::Head | Region::Hair | Region::Ears)
            )
        })
        .map(|part| (part.place[1] + part.place[3]).ceil().max(0.0) as usize)
        .max()
        .unwrap_or(0);
    let mut loose = figure.zip(&cover, |&figure, &cover| figure && cover < UNCLAIMED_COVER);
    for y in 0..head.min(loose.h()) {
        loose.row_mut(y).fill(false);
    }
    large(&open(&loose, &disk(UNCLAIMED_OPEN), 1), true, figure)
}

fn split_adopted_trousers(layers: &mut Layers) {
    let Some(part) = layers.get("bottomwear") else {
        return;
    };
    let [x, y, w, h] = part.place;
    let (rows, columns) = part.image.shape();
    let (tall, wide) = (rows as f64, columns as f64);
    let (low, high) = ((wide * 0.32) as usize, (wide * 0.68) as usize);
    let legs = ["legwear", "legwear-l", "legwear-r"];
    if h < 1.45 * w || legs.iter().any(|tag| layers.has(tag)) || rows < 16 || high <= low {
        return;
    }
    let tex = part.image.clone();
    let solid = |row: usize, column: usize| tex[(row, column)][3] > 128;
    let clear = |row: usize| -> Vec<f64> {
        (low..high)
            .filter(|&column| !solid(row, column))
            .map(|column| (column - low) as f64)
            .collect()
    };
    let gap: Vec<bool> = (0..rows)
        .map(|row| {
            let side = |columns: Range<usize>| {
                columns.filter(|&column| solid(row, column)).count() as f64 > 0.06 * wide
            };
            side(0..low) && side(high..columns) && !clear(row).is_empty()
        })
        .collect();
    let smooth = (0.015 * tall).round_ties_even().max(3.0) as usize;
    let spans: Vec<Range<usize>> = runs(&close_1d(&gap, smooth))
        .into_iter()
        .filter(|run| {
            let start = run.start as f64;
            0.08 * tall < start && start < 0.48 * tall && run.end as f64 > 0.90 * tall
        })
        .collect();
    let [span] = &spans[..] else {
        return;
    };
    let start = span.start;
    let waist = (0.06 * tall).round_ties_even() as usize;
    let crotch = start.saturating_sub(waist)..start;
    if !crotch.into_iter().any(|row| clear(row).is_empty()) {
        return;
    }
    let (evidence, middles): (Vec<f64>, Vec<f64>) = span
        .clone()
        .filter(|&row| gap[row])
        .map(|row| (row as f64, low as f64 + median(&clear(row))))
        .unzip();
    let split: Vec<f64> = (start..rows)
        .map(|row| interp(row as f64, &evidence, &middles))
        .collect();
    for (name, left_leg) in [("trouser-r", false), ("trouser-l", true)] {
        let mut leg = tex.crop_rows(start..rows);
        for (row, &split) in split.iter().enumerate() {
            for (column, pixel) in leg.row_mut(row).iter_mut().enumerate() {
                if (column as f64 >= split) != left_leg {
                    pixel[3] = 0;
                }
            }
        }
        let Some(painted) = leg.map(|pixel| pixel[3] > 0).bounds() else {
            continue;
        };
        let left = painted.x0.saturating_sub(1);
        let leg = leg.crop(Window {
            y0: 0,
            y1: rows - start,
            x0: left,
            x1: (painted.x1 + 1).min(columns),
        });
        let place = [
            x + left as f64 * w / wide,
            y + start as f64 * h / tall,
            leg.w() as f64 * w / wide,
            leg.h() as f64 * h / tall,
        ];
        layers.mint(name, leg, place, Order::Before("topwear"), &[]);
        if let Some(part) = layers.get_mut(name) {
            part.region = Some(Region::Body);
        }
    }
    let cut = (start + 2).min(rows);
    if let Some(part) = layers.get_mut("bottomwear") {
        part.image = tex.crop_rows(0..cut);
        part.place = [x, y, w, cut as f64 * h / tall];
    }
}

pub fn unclaimed_adopt(layers: &mut Layers) {
    let Some(source) = &layers.source else {
        return;
    };
    let (figure, distance) = figure_mask(source);
    let page = distance.map(|&distance| distance <= f32::from(PAGE_TOLERANCE));
    let figure = figure.and_not(&large(&figure.and(&page), false, &figure));
    let keep = unclaimed(layers, &figure);
    let share = keep.count() as f64 / figure.count().max(1) as f64;
    if share < UNCLAIMED_MIN || layers.has("bottomwear") {
        return;
    }
    let (Some(top), Some(window)) = (layers.get("topwear"), keep.bounds()) else {
        return;
    };
    let (dx, dy) = top.texels_per_unit();
    let (x, y) = (window.x0 as f64 - 1.0, window.y0 as f64 - 1.0);
    let texels =
        |span: usize, scale: f64| ((span + 2) as f64 * scale).round_ties_even().max(1.0) as usize;
    let (h, w) = (texels(window.h(), dy), texels(window.w(), dx));
    let place = [x, y, w as f64 / dx, h as f64 / dy];
    let mut part = Part::new("bottomwear", place, Rgba8::new(h, w, [0; 4]));
    let mut alpha = gaussian(
        &dilate(&keep, &disk(1), 1).and(&figure).to_gray(),
        UNCLAIMED_FEATHER,
    );
    alpha.fill_where(&figure.not(), 0.0);
    if let Some(drawn) = layers.sample_source(&part) {
        part.image.set_rgb(&drawn);
    }
    let alpha = part.sample_canvas(&alpha);
    part.image.zip_apply(&alpha, |pixel, &alpha| {
        pixel[3] = (alpha * 255.0).clamp(0.0, 255.0) as u8;
    });
    part.region = Some(Region::Body);
    part.before = Some("topwear".to_owned());
    layers.parts.push(part);
    split_adopted_trousers(layers);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::grid::Grid;
    use crate::layers::{Layers, Part, Region};

    #[test]
    fn unclaimed_trousers_are_adopted_as_two_legs() {
        let drawn = |y: usize, x: usize| match (y, x) {
            (5..25, 50..70) => [230, 190, 170],
            (30..72, 40..80) | (72..130, 40..56 | 64..80) => [60, 60, 120],
            _ => [250; 3],
        };
        let mut face = Part::new(
            "face",
            [50.0, 5.0, 20.0, 20.0],
            Grid::new(20, 20, [230, 190, 170, 255]),
        );
        face.region = Some(Region::Head);
        let cloth = Grid::new(30, 40, [60, 60, 120, 255]);
        let mut layers = Layers {
            width: 120,
            height: 150,
            parts: vec![face, Part::new("topwear", [40.0, 30.0, 40.0, 30.0], cloth)],
            source: Some(Grid::from_fn(150, 120, drawn)),
            mattes: BTreeMap::new(),
            head: None,
        };
        super::unclaimed_adopt(&mut layers);
        layers.place_additions(2);
        let seen: Vec<_> = layers.parts[1..4]
            .iter()
            .map(|part| {
                let solid = part.image.map(|pixel| pixel[3] == 255).count();
                (part.name.as_str(), part.place, solid)
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("bottomwear", [39.0, 59.0, 42.0, 15.0], 414),
                ("trouser-r", [39.0, 72.0, 18.0, 59.0], 670),
                ("trouser-l", [63.0, 72.0, 18.0, 59.0], 670),
            ]
        );
    }
}
