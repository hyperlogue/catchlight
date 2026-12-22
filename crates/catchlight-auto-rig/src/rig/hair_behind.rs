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
use crate::ops::math::smoothstep;
use crate::ops::{par, sample};

/// Cells across a face radius. Ink between two locks stays visible.
const CELLS: f64 = 64.0;
/// How much farther a step reaches across one unit of colour difference.
const INK: f32 = 0.6;
/// How far above the eyes, in face radii, all of it is in front.
const CROWN: f64 = 0.35;
/// How far, in cells, hair may lap over the outline it was cut along.
const SEAM: f64 = 2.0;
/// How near, in cells, hair that was cut along skin comes to it.
const CUT: f64 = 2.3;
/// How softly the hair behind passes into the hair in front, in face radii.
const SOFT: f64 = 0.05;
/// How far the jaw carries the hair that was cut along it, in face radii. The
/// jaw and the back of the head move apart by up to a third of one, which
/// takes this much hair to even out.
const HOLD: f64 = 0.8;
/// How far from where the head cut it hair does not swing at all, and over how
/// much more it comes to swing freely, in face radii. Any nearer, and a swing
/// toward the head squeezes the hair in between.
const STILL: f64 = 0.12;
const FREE: f64 = 0.8;
/// How many times sooner that is above and below, where hair only shears.
const SHEAR: usize = 2;

/// The share of the hair at each place that hangs behind the head.
#[derive(Debug, Clone, PartialEq)]
pub struct Behind {
    share: Grid<f64>,
    /// How far each cell lies from hair that was cut along the jaw, in face
    /// radii.
    jaw: Grid<f64>,
    /// The same for the jaw or an ear, with heights counted [`SHEAR`] times.
    head: Grid<f64>,
    /// How far each cell lies from any paint, in cells.
    bare: Grid<f64>,
    origin: DVec2,
    scale: f64,
    /// Cells across a face radius.
    unit: f64,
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
        let within = sample::distance(&over);
        let height = |y: usize, x: usize| a.roll.to_aligned(centre(y, x)).y - a.eye_y;
        let seed = |y: usize, x: usize| {
            let (at, height) = ((y, x), height(y, x));
            if !hair[at] || skin[at] {
                None
            } else if height < -CROWN * a.rx || within[at] > SEAM {
                Some(false)
            } else if over[at] {
                None
            } else {
                // The neck is painted on under the hair beside it, so its
                // hidden part tells nothing.
                (!neck[at] && edge[at] <= CUT && height > -0.05 * a.rx).then_some(true)
            }
        };
        let behind = nearest(&paint, &hair, seed);
        let area = behind.count() as f64 / (a.rx * scale).powi(2);
        // The mesh between two locks goes with the nearer one.
        let (_, lock) = sample::nearest(&hair.not());
        let behind = Mask::from_fn(shape.0, shape.1, |y, x| {
            behind[lock[(y, x)]] && height(y, x) >= -CROWN * a.rx
        });
        let share = gaussian(&behind.to_gray(), SOFT * a.rx * scale).map(|&v| f64::from(v));
        let unit = a.rx * scale;
        // How far each cell lies from hair that was cut along such skin, with
        // heights counted `tall` times.
        let beside = |tall: usize, fits: &dyn Fn(&Layer) -> bool| {
            let skin = sample::distance(&cover(fits).and_not(&hair).not());
            let cut = Mask::from_fn(shape.0, shape.1, |y, x| {
                behind[(y, x)] && hair[(y, x)] && skin[(y, x)] <= CUT
            });
            if !cut.any() {
                return Grid::new(shape.0, shape.1, f64::MAX);
            }
            let bare = Mask::from_fn(shape.0 * tall, shape.1, |y, x| !cut[(y / tall, x)]);
            let far = sample::distance(&bare);
            Grid::from_fn(shape.0, shape.1, |y, x| {
                far[(y * tall + tall / 2, x)] / unit
            })
        };
        let jaw = beside(1, &|l| l.tag == "face");
        let head = beside(SHEAR, &|l| l.tag == "face" || l.tag.starts_with("ears"));
        (area > 0.01).then(|| Self {
            share,
            jaw,
            head,
            bare: sample::distance(&paint.map(|p| p[3] < 0.05)),
            origin,
            scale,
            unit,
        })
    }

    pub fn at(&self, p: DVec2) -> f64 {
        self.sample(&self.share, p)
    }

    /// How much of the jaw's motion the hair at `p` takes. Hair that was cut
    /// along the jaw is drawn over it, and would slide across it with any
    /// other. Up at the eyes nothing is left of it.
    pub fn hold(&self, a: &Anchors, p: DVec2) -> f64 {
        let down = (a.roll.to_aligned(p).y - a.eye_y) / (a.chin_y - a.eye_y);
        smoothstep(down / 0.4) * (1.0 - smoothstep(self.away(&self.jaw, p) / HOLD))
    }

    /// How much of its swing the hair at `p` loses: all of it where the head
    /// cut it, so that it does not swing over the face.
    pub fn still(&self, p: DVec2) -> f64 {
        1.0 - smoothstep((self.away(&self.head, p) - STILL) / FREE)
    }

    /// A distance at `p`, which grows on outside the cells.
    fn away(&self, field: &Grid<f64>, p: DVec2) -> f64 {
        let size = dvec2(field.w() as f64, field.h() as f64) / self.scale;
        let near = p.clamp(self.origin, self.origin + size);
        self.sample(field, p) + near.distance(p) * self.scale / self.unit
    }

    fn sample(&self, field: &Grid<f64>, p: DVec2) -> f64 {
        let cell = (p - self.origin) * self.scale - 0.5;
        sample::at(field, cell.y, cell.x, Edge::Nearest)
    }

    /// Whether the layer is known to have no paint within `reach` of `p`.
    pub fn is_bare(&self, p: DVec2, reach: f64) -> bool {
        let cell = (p - self.origin) * self.scale;
        let last = dvec2(self.bare.w() as f64, self.bare.h() as f64) - 1.0;
        cell.cmpge(DVec2::ZERO).all()
            && cell.cmple(last + 2.0).all()
            && self.bare[(cell.y.min(last.y) as usize, cell.x.min(last.x) as usize)]
                > reach * self.scale + 1.0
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::frame::{self, tests::portrait};
    use crate::rig::hair_depth::Guide;

    /// A lock over the cheek, and hair cut off along the ear and the
    /// shoulder, in one layer.
    fn read() -> (Behind, Anchors) {
        let mut layers = portrait().layers;
        let hair = Rgba8::from_fn(160, 150, |y, x| match (y, x) {
            (0..20, _) | (20..110, 35..45) => [110, 70, 50, 255],
            (90..160, 125..140) => [90, 50, 40, 255],
            _ => [0; 4],
        });
        layers.push(Layer::new("front hair", [80.0, 20.0, 150.0, 160.0], hair));
        let stack = Stack::new(dvec2(300.0, 400.0), layers);
        let a = frame::measure(&stack).unwrap();
        let behind = Behind::read(&stack, &a, stack.get("front hair").unwrap());
        (behind.unwrap(), a)
    }

    #[test]
    fn hair_swings_less_the_nearer_to_where_the_head_cut_it() {
        let (behind, a) = read();
        // It was cut along the ear, and does not come near the jaw.
        for y in [100.0, 130.0, 160.0] {
            assert_eq!(behind.hold(&a, dvec2(212.0, y)), 0.0);
        }
        let at = |x: f64, y: f64| behind.still(dvec2(206.0 + x, 111.0 + y));
        let down = [0.0, 6.0, 12.0, 18.0, 24.0].map(|y| at(0.0, y));
        assert!(down[0] == 1.0 && down[4] < 0.01, "{down:?}");
        assert!(down.is_sorted_by(|a, b| a > b), "{down:?}");
        // To the sides it reaches twice as far, also outside the layer.
        for side in [-1.0, 1.0] {
            let aside = [6.0, 12.0, 24.0, 36.0, 48.0].map(|x| at(side * x, 0.0));
            assert!(aside[0] > 0.99 && aside[4] < 0.01, "{aside:?}");
            assert!(aside.is_sorted_by(|a, b| a > b), "{aside:?}");
            assert!((aside[2] - down[2]).abs() < 0.05, "{aside:?} {down:?}");
        }
    }

    #[test]
    fn hair_cut_along_an_outline_hangs_behind_and_a_lock_over_the_cheek_does_not() {
        let (behind, _) = read();
        assert!(behind.at(dvec2(120.0, 100.0)) < 0.1);
        assert!(behind.at(dvec2(212.0, 150.0)) > 0.9);
        // Between them the nearer one decides.
        assert!(behind.at(dvec2(140.0, 120.0)) < 0.1);
        assert!(behind.at(dvec2(190.0, 150.0)) > 0.9);

        assert!(behind.is_bare(dvec2(165.0, 120.0), 10.0));
        assert!(!behind.is_bare(dvec2(130.0, 120.0), 10.0));
        assert!(!behind.is_bare(dvec2(212.0, 150.0), 0.0));
        assert!(!behind.is_bare(dvec2(5.0, 120.0), 10.0));
    }

    #[test]
    fn locks_that_move_apart_keep_their_places_across_bare_cells() {
        let guide = Guide::hanging(read().0);
        let (rows, columns) = (20, 30);
        let points: Vec<DVec2> = (0..=rows)
            .flat_map(|y| (0..=columns).map(move |x| (x, y)))
            .map(|(x, y)| dvec2(80.0, 20.0) + dvec2(f64::from(x) * 5.0, f64::from(y) * 8.0))
            .collect();
        let front = points.iter().map(|&p| p + dvec2(60.0, 0.0)).collect();
        let moved = guide.project(&points, front, || points.clone(), DVec2::ZERO, 30);
        for (p, moved) in points.iter().zip(moved) {
            let shift = (moved - p).x;
            if (110.0..=130.0).contains(&p.x) && (60.0..110.0).contains(&p.y) {
                assert!((shift - 60.0).abs() < 1e-9, "{p} {shift}");
            }
            if (205.0..=220.0).contains(&p.x) && (130.0..170.0).contains(&p.y) {
                assert!(shift.abs() < 1e-9, "{p} {shift}");
            }
        }
    }
}
