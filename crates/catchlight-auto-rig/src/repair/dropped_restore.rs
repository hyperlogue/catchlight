use std::ops::Range;

use crate::figure::figure_mask;
use crate::grid::{Grid, Mask};
use crate::layers::{Blend, Layers};
use crate::ops::filter::Edge;
use crate::ops::label::label;
use crate::ops::math::argmax;
use crate::ops::morph::{dilate, disk, open};
use crate::ops::resample::gaussian;
use crate::ops::sample::{at, at_rgb};

const DROPPED_DIFF: f32 = 56.0;
const DROPPED_MIN_FRAC: f64 = 8e-4;
const DROPPED_MIN_PX: f64 = 48.0;
const DROPPED_OPEN: usize = 1;
const REDRAWN_PREFIXES: [&str; 3] = ["eyewhite", "irides", "eyelash"];

pub fn dropped_restore(layers: &mut Layers) {
    let Some(source) = &layers.source else {
        return;
    };
    let (composite, _) = layers.rest_composite();
    let (figure, _) = figure_mask(source);

    let mut redrawn = layers.blank_mask();
    let mut front: Grid<Option<usize>> = redrawn.map(|_| None);
    for (index, part) in layers.parts.iter().enumerate() {
        let eye = REDRAWN_PREFIXES
            .iter()
            .any(|prefix| part.name.starts_with(prefix));
        if part.region.is_none() || eye {
            redrawn.zip_apply(&layers.own_canvas_alpha(part), |redrawn, &alpha| {
                *redrawn |= alpha > 0.1;
            });
        } else if part.opacity > 0.0 && part.blend == Blend::Normal && part.masks.is_empty() {
            front.zip_apply(&layers.own_canvas_alpha(part), |front, &alpha| {
                if alpha > 0.5 {
                    *front = Some(index);
                }
            });
        }
    }

    let redrawn = dilate(&redrawn, &disk(2), 1);
    let hit = Grid::from_fn(layers.height, layers.width, |y, x| {
        let (shown, drawn) = (composite[(y, x)], source[(y, x)]);
        let [r, g, b] = [0, 1, 2].map(|c: usize| (shown[c] * 255.0 - f32::from(drawn[c])).abs());
        r + g + b > DROPPED_DIFF * 3.0 && figure[(y, x)] && !redrawn[(y, x)]
    });
    let labels = label(&open(&hit, &disk(DROPPED_OPEN), 1), true);
    let least = DROPPED_MIN_PX.max(DROPPED_MIN_FRAC * figure.count() as f64);
    let found = labels.areas().into_iter().zip(labels.windows());
    for ((area, bounds), blob) in found.zip(1..) {
        if (area as f64) < least {
            continue;
        }
        let window = bounds.grown(6, figure.shape());
        let blob: Mask = labels.map.crop(window).map(|&label| label == blob);
        let mut votes = vec![0; layers.parts.len()];
        let around = front.crop(window).select(&dilate(&blob, &disk(3), 1));
        for host in around.into_iter().flatten() {
            votes[host] += 1;
        }
        let host = argmax(&votes);
        if votes[host] == 0 {
            continue;
        }
        let grown = dilate(&blob, &disk(1), 1).and(&figure.crop(window));
        let weight = gaussian(&grown.to_gray(), 0.6);
        let part = &mut layers.parts[host];
        part.widen([
            bounds.x0 as f64 - 1.0,
            bounds.y0 as f64 - 1.0,
            (bounds.w() + 2) as f64,
            (bounds.h() + 2) as f64,
        ]);
        let (rows, columns) = part.image.shape();
        let inside = |at: f64, side: usize, window: Range<usize>| {
            let at = (at - 0.5).clamp(0.0, (side - 1) as f64);
            (window.start as f64..window.end as f64)
                .contains(&at)
                .then_some(at)
        };
        for row in 0..rows {
            let Some(y) = inside(part.texel_y(row), figure.h(), window.y0..window.y1) else {
                continue;
            };
            for column in 0..columns {
                let x = inside(part.texel_x(column), figure.w(), window.x0..window.x1);
                let Some(x) = x else {
                    continue;
                };
                let (tile_y, tile_x) = (y - window.y0 as f64, x - window.x0 as f64);
                let weight = at(&weight, tile_y, tile_x, Edge::Nearest).min(1.0) as f32;
                let drawn = at_rgb(source, y, x, Edge::Nearest).map(|v| v as f32);
                let pixel = &mut part.image[(row, column)];
                for c in 0..3 {
                    let mixed = f32::from(pixel[c]) * (1.0 - weight) + drawn[c] * weight;
                    pixel[c] = mixed.clamp(0.0, 255.0) as u8;
                }
                pixel[3] = pixel[3].max((weight * 255.0).round() as u8);
            }
        }
    }
}
