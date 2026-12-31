//! The line a strand hangs along, the mesh across it and how both bend.

use glam::DVec2;

use super::line_lengths;
use crate::ops::math::{interp, linspace, range};
use crate::rig::layers::Layer;
use crate::rig::parts::{PartMesh, row_triangles};

/// Rows of the mesh along a strand, in face widths, and the most of them.
const ROWS: (f64, f64) = (0.12, 16.0);
/// The same for one that bends over the shoulders.
const DRAPED: (f64, f64) = (0.09, 22.0);
/// They lie closer together towards the root, where the strand bends most.
const CLOSER: f64 = 1.3;
/// The widths from which on a strand has one more column.
const COLUMNS: [f64; 3] = [0.22, 0.50, 0.80];
const POINTS: usize = 121;

/// A smooth line in even steps.
#[derive(Debug, Clone)]
pub struct Line {
    points: Vec<DVec2>,
    /// The direction at each point.
    ways: Vec<DVec2>,
    step: f64,
}

impl Line {
    pub fn new(guide: &[DVec2]) -> Self {
        let guide = if guide.is_empty() {
            &[DVec2::ZERO]
        } else {
            guide
        };
        let along = line_lengths(guide);
        let length = along.last().copied().unwrap_or(0.0);
        let axis = |k: usize| guide.iter().map(|p| p[k]).collect::<Vec<_>>();
        let [xs, ys] = [axis(0), axis(1)];
        let at = linspace(0.0, length, POINTS).into_iter();
        let points: Vec<_> = at
            .map(|at| DVec2::new(interp(at, &along, &xs), interp(at, &along, &ys)))
            .collect();
        let last = POINTS - 1;
        let way = |i: usize| points[(i + 1).min(last)] - points[i.saturating_sub(1)];
        let ways = (0..POINTS).map(|i| way(i).normalize_or(DVec2::Y));
        Self {
            ways: ways.collect(),
            points,
            step: length / last as f64,
        }
    }

    pub fn length(&self) -> f64 {
        self.step * (POINTS - 1) as f64
    }

    pub fn points(&self) -> &[DVec2] {
        &self.points
    }

    /// The direction from its upper end to its lower one.
    pub fn chord(&self) -> DVec2 {
        (self.points[POINTS - 1] - self.points[0]).normalize_or(DVec2::Y)
    }

    pub fn at(&self, along: f64) -> DVec2 {
        self.mixed(along, |i| self.points[i])
    }

    fn mixed(&self, along: f64, value: impl Fn(usize) -> DVec2) -> DVec2 {
        let at = (along / self.step.max(1e-9)).clamp(0.0, (POINTS - 1) as f64);
        let before = (at as usize).min(POINTS - 2);
        value(before).lerp(value(before + 1), at - before as f64)
    }

    /// How far along the line `p` lies. It goes on straight past its ends.
    pub fn along(&self, p: DVec2) -> f64 {
        let gaps = self.points.iter().map(|q| p.distance_squared(*q));
        let nearest = gaps.enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
        let i = nearest.map_or(0, |(i, _)| i);
        let past = if i == 0 || i == POINTS - 1 {
            (p - self.points[i]).dot(self.ways[i])
        } else {
            0.0
        };
        i as f64 * self.step + past
    }

    /// The place that lies beside the line as `p` does, but that much further
    /// along it.
    pub fn beside(&self, p: DVec2) -> impl Fn(f64) -> DVec2 {
        let frame = |along: f64| {
            let along = along.clamp(0.0, self.length());
            let way = self.mixed(along, |i| self.ways[i]);
            (self.at(along), way.normalize_or(DVec2::Y))
        };
        let along = self.along(p);
        let (from, way) = frame(along);
        let off = DVec2::new(way.dot(p - from), way.perp_dot(p - from));
        move |further| {
            let (to, way) = frame(along + further);
            to + way.rotate(off)
        }
    }

    /// Where `points` go when the line turns by `angle` at each distance
    /// along it.
    pub fn bent(&self, points: &[DVec2], angle: impl Fn(f64) -> f64) -> Vec<DVec2> {
        let (turns, shifts) = self.turned(angle);
        let place = |&p: &DVec2| {
            let along = self.along(p);
            let from = self.at(along);
            let turn = self.mixed(along, |i| turns[i]).normalize_or(DVec2::X);
            from + self.mixed(along, |i| shifts[i]) + turn.rotate(p - from)
        };
        points.iter().map(place).collect()
    }

    /// As [`Self::bent`], for a sheet that is wide against the line: what lies
    /// beside the line goes with it and does not turn.
    pub fn slid(&self, points: &[DVec2], angle: impl Fn(f64) -> f64) -> Vec<DVec2> {
        let (_, shifts) = self.turned(angle);
        let place = |&p: &DVec2| p + self.mixed(self.along(p), |i| shifts[i]);
        points.iter().map(place).collect()
    }

    /// How far each of its points turns and moves.
    fn turned(&self, angle: impl Fn(f64) -> f64) -> (Vec<DVec2>, Vec<DVec2>) {
        let turns: Vec<_> = (0..POINTS)
            .map(|i| DVec2::from_angle(angle(i as f64 * self.step)))
            .collect();
        let mut shifts = Vec::with_capacity(POINTS);
        let (mut shift, mut before) = (DVec2::ZERO, None);
        for (turn, &way) in turns.iter().zip(&self.ways) {
            let change = turn.rotate(way) - way;
            if let Some(before) = before.replace(change) {
                shift += 0.5 * self.step * (before + change);
            }
            shifts.push(shift);
        }
        (turns, shifts)
    }
}

/// Rows straight across the strand's main direction, each as wide as the
/// paint on both sides of it, so that none falls outside.
pub fn mesh(layer: &Layer, line: &Line, face: f64, draped: bool) -> PartMesh {
    let down = line.chord();
    let across = DVec2::new(down.y, -down.x);
    let texel = layer.texels_per_unit().recip().max_element();
    let painted = layer.image.cells().filter(|(_, _, pixel)| pixel[3] > 0);
    let places: Vec<_> = painted
        .map(|(y, x, _)| {
            let p = layer.to_canvas(DVec2::new(x as f64 + 0.5, y as f64 + 0.5));
            (p.dot(down), p.dot(across))
        })
        .collect();
    let (low, high) = range(places.iter().map(|p| p.0));
    let (low, high) = (low - texel, high + texel);
    let (row, most) = if draped { DRAPED } else { ROWS };
    let rows = ((high - low) / (row * face)).round().clamp(1.0, most) as usize;
    let row = |i: usize| low + (high - low) * (i as f64 / rows as f64).powf(CLOSER);
    let band = |s: f64| ((s - low) / (high - low)).powf(CLOSER.recip()) * rows as f64;
    let mut spans = vec![(f64::INFINITY, f64::NEG_INFINITY); rows];
    for &(s, u) in &places {
        let span = &mut spans[(band(s) as usize).min(rows - 1)];
        *span = (span.0.min(u - texel), span.1.max(u + texel));
    }
    // A band without paint lies between two that have some.
    let known: Vec<_> = (0..rows).filter(|&i| spans[i].0.is_finite()).collect();
    let at: Vec<_> = known.iter().map(|&i| i as f64).collect();
    let sides = [
        known.iter().map(|&i| spans[i].0).collect::<Vec<_>>(),
        known.iter().map(|&i| spans[i].1).collect(),
    ];
    let edge = |i: usize, side: usize| interp(i as f64, &at, &sides[side]);
    let widest = (0..rows)
        .map(|i| edge(i, 1) - edge(i, 0))
        .fold(0.0, f64::max);
    let columns = 2 + COLUMNS.iter().filter(|&&w| widest >= w * face).count();
    let verts: Vec<_> = (0..=rows)
        .flat_map(|i| {
            let bands = [i.saturating_sub(1), i.min(rows - 1)];
            let left = edge(bands[0], 0).min(edge(bands[1], 0));
            let right = edge(bands[0], 1).max(edge(bands[1], 1));
            let from = row(i) * down;
            let u = linspace(left, right, columns).into_iter();
            u.map(move |u| from + u * across)
        })
        .collect();
    let columns: Vec<_> = (0..columns).collect();
    let tris = row_triangles(columns.len(), rows + 1, &columns);
    PartMesh::new(layer, verts, tris)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;

    fn curl() -> Line {
        let turn = |i: i32| f64::from(i) / 12.0;
        let points =
            (0..=12).map(|i| DVec2::new(40.0 + 15.0 * (3.0 * turn(i)).sin(), 100.0 * turn(i)));
        Line::new(&points.collect::<Vec<_>>())
    }

    #[test]
    fn few_vertices_cover_all_the_paint_of_a_curled_strand() {
        let line = curl();
        let image = Rgba8::from_fn(120, 80, |y, x| {
            let p = DVec2::new(x as f64 + 0.5, y as f64 - 9.5);
            let on = p.distance(line.at(line.along(p))) < 9.0;
            [90, 60, 40, if on { 255 } else { 0 }]
        });
        let layer = Layer::new("lock", [0.0, -10.0, 80.0, 120.0], image);
        let mesh = mesh(&layer, &line, 100.0, false);
        assert!(mesh.verts.len() <= 33, "{}", mesh.verts.len());
        let inside = |p: DVec2| {
            mesh.tris.iter().any(|tri| {
                let [a, b, c] = tri.map(|i| mesh.verts[i]);
                let sides = [(a, b), (b, c), (c, a)].map(|(a, b)| (b - a).perp_dot(p - a));
                sides.iter().all(|&s| s > -1e-9) || sides.iter().all(|&s| s < 1e-9)
            })
        };
        for (y, x, pixel) in layer.image.cells() {
            let p = layer.to_canvas(DVec2::new(x as f64 + 0.5, y as f64 + 0.5));
            assert!(pixel[3] == 0 || inside(p), "{p}");
        }
    }

    #[test]
    fn a_line_bends_without_growing_and_takes_what_lies_beside_it_along() {
        let line = curl();
        let points: Vec<_> = (0..=50)
            .map(|i| line.at(line.length() * f64::from(i) / 50.0))
            .collect();
        assert!(
            points
                .iter()
                .zip(line.bent(&points, |_| 0.0))
                .all(|(p, q)| p.distance(q) < 1e-9)
        );
        let bent = line.bent(&points, |along| 0.6 * along / line.length());
        let length = |points: &[DVec2]| points.windows(2).map(|p| p[0].distance(p[1])).sum::<f64>();
        assert!(bent[0].distance(points[0]) < 1e-9 && bent[50].distance(points[50]) > 20.0);
        assert!((length(&bent) / length(&points) - 1.0).abs() < 0.02);
        let beside = points[50] + DVec2::X * 5.0;
        let taken = line.bent(&[points[50], beside], |along| 0.6 * along / line.length());
        assert!((taken[0].distance(taken[1]) - 5.0).abs() < 0.5);
    }
}
