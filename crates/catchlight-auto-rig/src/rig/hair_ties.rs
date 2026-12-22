use std::collections::BTreeSet;

use glam::{DVec2, dvec2};

use crate::grid::Grid;
use crate::ops::filter::Edge;
use crate::ops::math::linspace;
use crate::ops::mesh::Triangle;
use crate::ops::morph::{dilate, disk};
use crate::ops::sample;

/// How far, in face widths across and down, paint evens out the columns'
/// shares.
const REACH: DVec2 = dvec2(0.50, 0.20);

/// The margin around the paint that goes with it, in face widths. It leaves
/// the difference between two locks to the open gap.
const MARGIN: f64 = 0.15;

/// How far around a fold, in face widths, [`Ties::stiffen`] reaches.
const STIFF: f64 = 0.10;

/// How the paint of a hair sheet joins the vertices of its mesh.
///
/// A narrow lock can hang between two columns that swing apart and squeeze
/// it. Evening out the columns' shares along the paint lets each lock swing
/// as one.
#[derive(Debug)]
pub struct Ties {
    /// Two vertices, how strongly they hold together, and their middle.
    edges: Vec<(usize, usize, f64, DVec2)>,
    /// How strongly each vertex holds on to its own shares.
    own: Vec<f64>,
    face_width: f64,
}

impl Ties {
    /// `paint` covers the world in cells of `step` from `origin`.
    #[must_use]
    pub fn new(
        points: &[DVec2],
        triangles: &[Triangle],
        paint: &Grid<u8>,
        (origin, step): (DVec2, f64),
        face_width: f64,
    ) -> Self {
        let margin = disk((MARGIN * face_width / step).ceil() as usize);
        let margin = dilate(&paint.map(|&value| value >= 128), &margin, 1);
        let margin = margin.map(|&inked| u8::from(inked));
        let at = |grid: &Grid<u8>, p: DVec2| {
            let cell = (p - origin) / step;
            sample::at(grid, cell.y, cell.x, Edge::Constant)
        };
        let sides = triangles
            .iter()
            .flat_map(|&[a, b, c]| [[a, b], [b, c], [c, a]]);
        let sides: BTreeSet<_> = sides.map(|[a, b]| (a.min(b), a.max(b))).collect();
        let tie = |(a, b): (usize, usize)| {
            let (from, to) = (points[a], points[b]);
            let along = linspace(0.0, 1.0, 9).into_iter();
            let inked = along.map(|t| at(&margin, from.lerp(to, t))).sum::<f64>() / 9.0;
            let apart = ((to - from) / face_width / REACH).length_squared();
            (a, b, inked.max(0.01) / apart.max(1e-6), from.midpoint(to))
        };
        let own = |&p: &DVec2| (at(paint, p) / 255.0).max(0.001);
        Self {
            edges: sides.into_iter().map(tie).collect(),
            own: points.iter().map(own).collect(),
            face_width,
        }
    }

    /// Hold together what is near the `folds`.
    pub fn stiffen(&mut self, folds: &[DVec2]) {
        let reach = STIFF * self.face_width;
        for (_, _, tie, middle) in &mut self.edges {
            if folds.iter().any(|fold| fold.distance(*middle) < reach) {
                *tie = 8.0 * tie.max(4.0);
            }
        }
    }

    /// Solve for the shares that stay near the given ones and change least
    /// along the ties, by conjugate gradients.
    #[must_use]
    pub fn even(&self, shares: &Grid<f64>) -> Grid<f64> {
        let mut whole = self.own.clone();
        for &(a, b, tie, _) in &self.edges {
            whole[a] += tie;
            whole[b] += tie;
        }
        let pull = |x: &[f64]| {
            let mut out: Vec<f64> = whole.iter().zip(x).map(|(whole, x)| whole * x).collect();
            for &(a, b, tie, _) in &self.edges {
                out[a] -= tie * x[b];
                out[b] -= tie * x[a];
            }
            out
        };
        let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        let scaled = |rest: &[f64]| -> Vec<f64> {
            rest.iter()
                .zip(&whole)
                .map(|(rest, whole)| rest / whole)
                .collect()
        };
        let mut even = shares.clone();
        for column in 0..shares.w() {
            let mut x = shares.column(column);
            let mut rest = pull(&x);
            for ((rest, own), x) in rest.iter_mut().zip(&self.own).zip(&x) {
                *rest = own * x - *rest;
            }
            let mut step = scaled(&rest);
            let mut size = dot(&rest, &step);
            let enough = 1e-10 * size;
            for _ in 0..200 {
                if size <= enough {
                    break;
                }
                let pulled = pull(&step);
                let along = size / dot(&step, &pulled);
                for i in 0..x.len() {
                    x[i] += along * step[i];
                    rest[i] -= along * pulled[i];
                }
                let next = scaled(&rest);
                let turned = dot(&rest, &next) / size;
                size *= turned;
                for (step, next) in step.iter_mut().zip(next) {
                    *step = next + turned * *step;
                }
            }
            for (row, x) in x.into_iter().enumerate() {
                even[(row, column)] = x;
            }
        }
        even
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::layers::Rect;
    use crate::rig::parts::lattice;

    /// Two locks 100 long and 15 wide, with 45 between them, whose vertices
    /// two columns share by how far across they lie.
    fn locks() -> (Vec<DVec2>, Ties, Grid<f64>) {
        let (points, _, tris) = lattice(&Rect::new(0.0, 0.0, 100.0, 100.0), 20, 20, &[]);
        let paint = Grid::from_fn(101, 101, |_, x| match x {
            10..=25 | 70..=85 => 255_u8,
            _ => 0,
        });
        let ties = Ties::new(&points, &tris, &paint, (DVec2::ZERO, 1.0), 100.0);
        let shares = Grid::from_fn(points.len(), 2, |row, column| {
            let across = points[row].x / 100.0;
            if column == 0 { 1.0 - across } else { across }
        });
        (points, ties, shares)
    }

    fn range(points: &[DVec2], shares: &Grid<f64>, within: std::ops::RangeInclusive<f64>) -> DVec2 {
        let on = (0..points.len()).filter(|&row| within.contains(&points[row].x));
        on.fold(dvec2(f64::INFINITY, f64::NEG_INFINITY), |range, row| {
            let share = shares[(row, 1)];
            dvec2(range.x.min(share), range.y.max(share))
        })
    }

    #[test]
    fn each_lock_takes_one_share_and_the_gap_the_difference() {
        let (points, ties, shares) = locks();
        let even = ties.even(&shares);
        for row in 0..points.len() {
            assert!((even[(row, 0)] + even[(row, 1)] - 1.0).abs() < 1e-3);
        }
        // Each with the margin beside it.
        let left = range(&points, &even, 0.0..=35.0);
        let right = range(&points, &even, 60.0..=100.0);
        assert!(
            left.y - left.x < 0.04 && right.y - right.x < 0.04,
            "{left} {right}"
        );
        assert!(left.y < 0.3 && right.x > 0.65, "{left} {right}");
    }

    #[test]
    fn a_fold_is_held_together_and_the_rest_left_alone() {
        let (points, mut ties, shares) = locks();
        let across = |ties: &Ties, y: f64| {
            let even = ties.even(&shares);
            let at = |x: f64| {
                let row = points.iter().position(|&p| p == dvec2(x, y));
                even[(row.unwrap(), 1)]
            };
            at(50.0) - at(45.0)
        };
        let before = [0.0, 50.0].map(|y| across(&ties, y));
        for _ in 0..2 {
            ties.stiffen(&[dvec2(47.5, 50.0)]);
        }
        let after = [0.0, 50.0].map(|y| across(&ties, y));
        assert!(after[0] > 0.5 * before[0], "{before:?} {after:?}");
        assert!(after[1] < 0.2 * before[1], "{before:?} {after:?}");
    }
}
