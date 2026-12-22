//! Which front hair really hangs behind the head. A drawing has one sheet of
//! visible hair, so a front layer often carries the hair beside the neck too.
//! Skin painted on under a lock shows that the lock lies over it. Hair cut
//! off along the outline of a jaw, an ear or a shoulder lies behind.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use glam::{DVec2, dvec2};

use super::frame::Anchors;
use super::layers::{HairPiece, Layer, Rect, Stack};
use crate::grid::{Grid, Mask};
use crate::layers::Blend;
use crate::ops::color::srgb_to_lab;
use crate::ops::filter::{Edge, gaussian, gaussian_rgb};
use crate::ops::{par, sample};

/// Cells across a face radius. Ink between two locks stays visible.
const CELLS: f64 = 64.0;
/// How much farther a step reaches across one unit of colour difference.
const INK: f32 = 0.6;
/// How softly the hair behind passes into the hair in front, in face radii.
const SOFT: f64 = 0.05;

/// The share of the hair at each place that hangs behind the head.
#[derive(Debug, Clone)]
pub struct Behind {
    share: Grid<f64>,
    origin: DVec2,
    scale: f64,
}

impl Behind {
    /// Reads `layer`, a front hair layer of `stack`.
    pub fn read(stack: &Stack, a: &Anchors, layer: &Layer) -> Option<Self> {
        let texels = layer.texels_per_unit();
        let scale = (CELLS / a.rx).min(texels.x).min(texels.y);
        let [top, bottom] = [a.eye_y - a.rx, a.chin_y + 1.4 * a.rx];
        let corners = [top, bottom]
            .map(|y| [-2.2, 2.2].map(|side| a.roll.to_canvas(dvec2(a.axis + side * a.rx, y))));
        let near = Rect::of(corners.as_flattened());
        let [x, y, w, h] = layer.place;
        let origin = dvec2(near.x0.max(x), near.y0.max(y));
        let size = (dvec2(near.x1.min(x + w), near.y1.min(y + h)) - origin) * scale;
        if size.min_element() < 8.0 {
            return None;
        }
        let shape = (size.y as usize, size.x as usize);
        let centre = |y: usize, x: usize| origin + dvec2(x as f64 + 0.5, y as f64 + 0.5) / scale;

        let paint = gathered(layer, origin, scale, shape);
        let hair = paint.map(|p| p[3] > 0.5);
        let cover = |fits: &dyn Fn(&Layer) -> bool| {
            let over = |l: &&Layer| {
                HairPiece::of(l).is_none()
                    && l.tag != "headwear"
                    && l.opacity == 1.0
                    && l.blend == Blend::Normal
                    && l.masks.is_empty()
                    && fits(l)
            };
            let layers: Vec<_> = stack.layers.iter().filter(over).collect();
            let masks = par::map(&layers, |l| {
                Mask::from_fn(shape.0, shape.1, |y, x| l.sample(centre(y, x)) > 0.5)
            });
            let empty = Mask::new(shape.0, shape.1, false);
            masks.iter().fold(empty, |all, mask| all.or(mask))
        };
        let neck = cover(&|l| l.tag == "neck");
        let over = cover(&|l| l.tag != "neck");
        let skin = neck.or(&over).and_not(&hair);
        let edge = sample::distance(&skin.not());
        let seed = |y: usize, x: usize| {
            let at = (y, x);
            let height = a.roll.to_aligned(centre(y, x)).y - a.eye_y;
            if !hair[at] || skin[at] {
                None
            } else if over[at] || height < -0.35 * a.rx {
                Some(false)
            } else {
                // The neck is painted on under the hair beside it, so its
                // hidden part tells nothing.
                (!neck[at] && edge[at] <= 2.3 && height > -0.05 * a.rx).then_some(true)
            }
        };
        let behind = nearest(&paint, &hair, seed);
        let width = SOFT * a.rx * scale;
        let (own, all) = (
            gaussian(&behind.to_gray(), width),
            gaussian(&hair.to_gray(), width),
        );
        let share = own.zip(&all, |&own, &all| f64::from(own) / f64::from(all).max(1e-3));
        let area = behind.count() as f64 / (a.rx * scale).powi(2);
        (area > 0.01).then_some(Self {
            share,
            origin,
            scale,
        })
    }

    pub fn at(&self, p: DVec2) -> f64 {
        let cell = (p - self.origin) * self.scale - 0.5;
        sample::at(&self.share, cell.y, cell.x, Edge::Nearest)
    }
}

/// The mean colour and coverage of a layer's texels in each cell.
fn gathered(layer: &Layer, origin: DVec2, scale: f64, (h, w): (usize, usize)) -> Grid<[f32; 4]> {
    let mut sums = Grid::new(h, w, [0.0f32; 5]);
    let texels = layer.texels_per_unit();
    let cell = |at: f64, n: usize| (at >= 0.0 && at < n as f64).then_some(at as usize);
    let columns: Vec<_> = (0..layer.image.w())
        .map(|x| {
            cell(
                ((x as f64 + 0.5) / texels.x + layer.place[0] - origin.x) * scale,
                w,
            )
        })
        .collect();
    for y in 0..layer.image.h() {
        let Some(row) = cell(
            ((y as f64 + 0.5) / texels.y + layer.place[1] - origin.y) * scale,
            h,
        ) else {
            continue;
        };
        for (column, &[r, g, b, alpha]) in columns.iter().zip(layer.image.row(y)) {
            let Some(column) = *column else { continue };
            let alpha = f32::from(alpha) / 255.0;
            let sum = &mut sums[(row, column)];
            for (total, value) in sum.iter_mut().zip([r, g, b]) {
                *total += f32::from(value) * alpha;
            }
            sum[3] += alpha;
            sum[4] += 1.0;
        }
    }
    sums.map(|&[r, g, b, alpha, count]| {
        let colour = [r, g, b].map(|v| v / alpha.max(1e-3));
        [colour[0], colour[1], colour[2], alpha / count.max(1.0)]
    })
}

#[derive(PartialEq)]
struct Step {
    far: f32,
    at: (usize, usize),
}

impl Eq for Step {}

impl Ord for Step {
    fn cmp(&self, other: &Self) -> Ordering {
        // The nearest first.
        other.far.total_cmp(&self.far).then(self.at.cmp(&other.at))
    }
}

impl PartialOrd for Step {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The hair nearer to a `true` seed than to a `false` one, where crossing a
/// line of ink is a long way.
fn nearest(
    paint: &Grid<[f32; 4]>,
    hair: &Mask,
    seed: impl Fn(usize, usize) -> Option<bool>,
) -> Mask {
    let (h, w) = hair.shape();
    let lab = paint.map(|&[r, g, b, alpha]| {
        let lab = srgb_to_lab([r, g, b]);
        [lab[0] * alpha, lab[1] * alpha, lab[2] * alpha, alpha]
    });
    let lab =
        gaussian_rgb(&lab, 0.7).map(|&[l, a, b, alpha]| [l, a, b].map(|v| v / alpha.max(1e-3)));
    let mut found = Grid::new(h, w, (f32::INFINITY, false));
    let mut open = BinaryHeap::new();
    for y in 0..h {
        for x in 0..w {
            if let Some(side) = seed(y, x) {
                found[(y, x)] = (0.0, side);
                open.push(Step {
                    far: 0.0,
                    at: (y, x),
                });
            }
        }
    }
    while let Some(Step { far, at }) = open.pop() {
        let (known, side) = found[at];
        if far > known {
            continue;
        }
        let around = |v: usize, n: usize| v.saturating_sub(1)..(v + 2).min(n);
        for next in around(at.0, h).flat_map(|y| around(at.1, w).map(move |x| (y, x))) {
            if next == at || !hair[next] {
                continue;
            }
            let length = if next.0 == at.0 || next.1 == at.1 {
                1.0
            } else {
                1.41
            };
            let ink: f32 = lab[at]
                .iter()
                .zip(lab[next])
                .map(|(a, b)| (a - b).abs())
                .sum();
            let far = far + length * (1.0 + INK * ink);
            if far < found[next].0 {
                found[next] = (far, side);
                open.push(Step { far, at: next });
            }
        }
    }
    found.map(|&(far, side)| side && far.is_finite())
}
