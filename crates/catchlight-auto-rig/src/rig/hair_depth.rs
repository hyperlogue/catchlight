use glam::{DVec2, dvec2};

use super::hair_behind::Behind;
use super::layers::Layer;
use crate::grid::{Grid, Rgba8};
use crate::ops::{filter, math::smoothstep, sample};

/// A registered depth map stores confidence and signed depth times confidence.
/// Premultiplication keeps unpainted RGB out of transitions.
#[derive(Debug, Clone)]
pub struct Guide {
    field: Grid<[f64; 2]>,
    origin: DVec2,
    scale: DVec2,
    /// The hair that hangs behind the head, whatever the map says.
    pub behind: Option<Behind>,
}

impl Guide {
    pub const CELLS_PER_RADIUS: f64 = 15.;

    pub fn new(layer: &Layer, rgba: &Rgba8, radius: f64) -> Self {
        let [x, y, w, h] = layer.place;
        let cells = |span: f64| (span / radius * 32.).ceil().clamp(1., 512.) as usize;
        let (rows, cols) = (cells(h).min(rgba.h()), cells(w).min(rgba.w()));
        let scale = dvec2(cols as f64 / w, rows as f64 / h);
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
        let smooth = |width: f64| {
            let sigma = width * radius * scale;
            let channel = |k: usize| {
                let values = sums.map(|v| v[k] / v[2]);
                filter::gaussian_axes(&values, sigma.y.min(16.), sigma.x.min(16.))
            };
            (channel(0), channel(1))
        };
        // Confidence needs a broad join to the inferred surface. Inside
        // the guide a one-cell footprint removes sub-mesh noise without
        // flattening depth ramps along individual locks.
        let (alpha, depth) = smooth(0.20);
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
            let a = alpha[(j, i)];
            let broad = depth[(j, i)] / a.max(1e-9);
            let z = relief.as_ref().map_or(broad, |(support, value)| {
                // Outside the paint, the narrow estimate loses support first.
                let near = support[(j, i)];
                let local = value[(j, i)] / near.max(1e-9);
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
            behind: None,
        }
    }

    /// Hair with no depth map, some of it behind the head.
    pub fn hanging(behind: Behind) -> Self {
        Self {
            field: Grid::new(1, 1, [0.0; 2]),
            origin: DVec2::ZERO,
            scale: DVec2::ONE,
            behind: Some(behind),
        }
    }

    /// Moves `points` by the map. `base` places the points it leaves open,
    /// and `rear` those that hang behind the head.
    pub fn project(
        &self,
        points: &[DVec2],
        base: Vec<DVec2>,
        rear: impl FnOnce() -> Vec<DVec2>,
        front: DVec2,
        cols: usize,
    ) -> Vec<DVec2> {
        let mut low = Vec::with_capacity(points.len());
        let rear = self.behind.as_ref().map(|behind| (behind, rear()));
        for (i, (&p, mut q)) in points.iter().zip(base).enumerate() {
            let uv = (p - self.origin) * self.scale - 0.5;
            let [mut weight, mut depth] =
                sample::at_rgb(&self.field, uv.y, uv.x, filter::Edge::Nearest);
            if let Some((behind, rear)) = &rear {
                let share = behind.at(p);
                q = q.lerp(rear[i], share);
                weight *= 1.0 - share;
                depth *= 1.0 - share;
            }
            // The visible rear surface is closer to the axis than the
            // tips of the fringe projecting in front of the brows.
            let z = if depth < 0. { depth * 0.77 } else { depth };
            low.push((q - p) * (1. - weight) + front * z);
        }

        // Bound each component of the displacement over both axes of
        // the rectangular lattice. Sweeps along its rows and columns give
        // the lower and upper envelopes at this slope. Their mean keeps
        // constant planes flat away from the join. Since the two slopes
        // sum to less than one, a depth discontinuity cannot reverse a
        // triangle, even between sampled poses. A bare cell may fold: the
        // locks on both sides of it keep their places instead.
        let mut high = low.clone();
        let count = points.len();
        let stride = cols + 1;
        let bare: Vec<bool> = self.behind.as_ref().map_or_else(Vec::new, |behind| {
            let cell = points[stride + 1].distance(points[0]);
            points.iter().map(|&p| behind.is_bare(p, cell)).collect()
        });
        let free = |i: usize| bare.get(i).copied().unwrap_or(false);
        for step in [1, stride] {
            let limit = points[step].distance(points[0]) * dvec2(0.51, 0.36);
            let mut propagate = |i: usize, j: usize| {
                if free(i) && free(j) {
                    return;
                }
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
        points
            .iter()
            .enumerate()
            .map(|(i, p)| *p + (low[i] + high[i]) * 0.5)
            .collect()
    }
}
