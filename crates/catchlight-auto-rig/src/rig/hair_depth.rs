use glam::{DVec2, dvec2};

use super::layers::{Layer, Rect};
use super::parts::lattice;
use crate::grid::{Grid, Rgba8};
use crate::ops::math::smoothstep;
use crate::ops::{filter, resample, sample};

/// A registered depth map stores confidence and signed depth times confidence.
/// Premultiplication keeps unpainted RGB out of transitions.
#[derive(Debug, Clone)]
pub struct Guide {
    field: Grid<[f64; 2]>,
    origin: DVec2,
    scale: DVec2,
    /// The grid the depths move, over more than the layer.
    frame: Rect,
    cells: (usize, usize),
}

impl Guide {
    const CELLS_PER_RADIUS: f64 = 15.;

    pub fn new(layer: &Layer, rgba: &Rgba8, radius: f64) -> Self {
        let [x, y, w, h] = layer.place;
        let cells = |span: f64| (span / radius * 32.).ceil().clamp(1., 512.) as usize;
        let (rows, cols) = (cells(h).min(rgba.h()), cells(w).min(rgba.w()));
        let scale = dvec2(cols as f64 / w, rows as f64 / h);
        let moving = |span: f64| {
            let cells = span / radius * Self::CELLS_PER_RADIUS;
            cells.ceil().clamp(12., 144.) as usize
        };
        let mut sums = Grid::new(rows, cols, [0.; 3]);
        let (mut light, mut dark) = (u8::MIN, u8::MAX);
        for (j, i, &[grey, _, _, alpha]) in rgba.cells() {
            if alpha > 0 {
                light = light.max(grey);
                dark = dark.min(grey);
            }
            let a = f64::from(alpha) / 255.;
            let z = (f64::from(grey) - 128.) / if grey < 128 { 128. } else { 127. };
            let cell = &mut sums[(j * rows / rgba.h(), i * cols / rgba.w())];
            cell[0] += a;
            cell[1] += z * a;
            cell[2] += 1.;
        }
        let means = sums.map(|[weight, depth, count]| [weight, depth].map(|v| (v / count) as f32));
        let smooth = |width: f64| {
            let sigma = width * radius * scale;
            let [down, across] = [sigma.y, sigma.x].map(|sigma| sigma.min(16.));
            resample::gaussian_axes(&means, down, across).map(|v| v.map(f64::from))
        };
        // Confidence needs a broad join to the inferred surface. Inside
        // the guide a one-cell footprint removes sub-mesh noise without
        // flattening depth ramps along individual locks.
        let broad = smooth(0.20);
        let relief = (light > dark).then(|| smooth(1. / Self::CELLS_PER_RADIUS));
        // A fully painted patch can be narrower than the transition into
        // the rest of a sheet. Carry its plane through the edge of the
        // patch and ease the displacement out in the surrounding mesh.
        let outside = sums.map(|v| v[0] < 0.99 * v[2]);
        let edge = outside
            .data()
            .contains(&false)
            .then(|| sample::distance_scaled(&outside, (1. / scale.y, 1. / scale.x)));
        let field = Grid::from_fn(rows, cols, |j, i| {
            let [a, depth] = broad[(j, i)];
            let broad = depth / a.max(1e-9);
            let z = relief.as_ref().map_or(broad, |relief| {
                // Outside the paint, the narrow estimate loses support first.
                let [near, depth] = relief[(j, i)];
                let local = depth / near.max(1e-9);
                broad + (local - broad) * smoothstep(near / a.max(1e-9))
            });
            let plateau = edge
                .as_ref()
                .map_or(0., |d| smoothstep((0.47 - d[(j, i)] / radius) / 0.4));
            let painted = sums[(j, i)];
            // Preserve a supplied falloff. Extend the plane across a
            // bare cut only when the map gives no transition of its own.
            let extended = if painted[0] == 0. {
                plateau
            } else {
                plateau * (painted[0] / painted[2])
            };
            let weight = a.max(extended);
            [weight, weight * z]
        });
        Self {
            field,
            origin: dvec2(x, y),
            scale,
            frame: Rect::new(x, y, x + w, y + h).pad(0.06, 3.),
            cells: (moving(w), moving(h)),
        }
    }

    /// How far the map moves hair in a turn that moves what lies one unit in
    /// front of the axis by `front`. `base` places what it leaves open.
    pub fn shifts(&self, base: impl Fn(DVec2) -> DVec2, front: DVec2) -> Shifts {
        let (cols, rows) = self.cells;
        let (grid, ..) = lattice(&self.frame, cols, rows, &[]);
        let shift = |&p: &DVec2| {
            let uv = (p - self.origin) * self.scale - 0.5;
            let [weight, depth] = sample::at_rgb(&self.field, uv.y, uv.x, filter::Edge::Nearest);
            // The visible rear surface is closer to the axis than the
            // tips of the fringe projecting in front of the brows.
            let z = if depth < 0. { depth * 0.77 } else { depth };
            let open = 1. - weight;
            let own = if open > 1e-9 {
                (base(p) - p) * open
            } else {
                DVec2::ZERO
            };
            own + front * z
        };
        let mut low: Vec<_> = grid.iter().map(shift).collect();

        // Bound each component of the displacement over both axes of
        // the rectangular lattice. Sweeps along its rows and columns give
        // the lower and upper envelopes at this slope. Their mean keeps
        // constant planes flat away from the join. Since the two slopes
        // sum to less than one, a depth discontinuity cannot reverse a
        // triangle, even between sampled poses.
        let mut high = low.clone();
        let count = grid.len();
        let stride = cols + 1;
        for step in [1, stride] {
            let limit = grid[step].distance(grid[0]) * dvec2(0.51, 0.36);
            let mut propagate = |i: usize, j: usize| {
                low[i] = low[i].min(low[j] + limit);
                high[i] = high[i].max(high[j] - limit);
            };
            for i in step..count {
                if step != 1 || !i.is_multiple_of(stride) {
                    propagate(i, i - step);
                }
            }
            for i in (step..count).rev() {
                if step != 1 || !i.is_multiple_of(stride) {
                    propagate(i - step, i);
                }
            }
        }
        Shifts {
            corner: dvec2(self.frame.x0, self.frame.y0),
            cell: dvec2(self.frame.w() / cols as f64, self.frame.h() / rows as f64),
            by: Grid::from_fn(rows + 1, stride, |y, x| {
                let i = y * stride + x;
                ((low[i] + high[i]) * 0.5).to_array()
            }),
        }
    }
}

/// How far each place moves in one pose.
#[derive(Debug, Clone)]
pub struct Shifts {
    corner: DVec2,
    cell: DVec2,
    by: Grid<[f64; 2]>,
}

impl Shifts {
    pub fn moved(&self, p: DVec2) -> DVec2 {
        let at = (p - self.corner) / self.cell;
        p + DVec2::from(sample::at_rgb(&self.by, at.y, at.x, filter::Edge::Nearest))
    }
}
