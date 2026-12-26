//! Carries the outline of a piece on beneath what lies over it, the way it was
//! going where it went out of sight.

use std::collections::BTreeSet;

use glam::{DVec2, dvec2};

use crate::grid::{Gray, Grid, Mask};
use crate::ops::label::label;
use crate::ops::math::smoothstep;
use crate::ops::{filter, morph, par, resample, sample};

/// Cells to a face height.
const CELLS: f64 = 90.0;
/// How much of an outline tells how it goes on, from where it goes out of
/// sight, and how much of its very end does not. These and those below are in
/// face heights.
const TOLD: f64 = 0.35;
const END: f64 = 0.03;
/// How far apart that is looked at, and how far to either side of it.
const APART: f64 = 0.03;
const BESIDE: f64 = 0.05;
/// How far a piece goes on at least: this share of the way that a place is
/// from the end of an outline, up to the second.
const LEAST: f64 = 0.3;
const MOST: f64 = 0.13;
/// From where to where the end of an outline tells less and less.
const FAR: [f64; 2] = [0.4, 0.8];
/// How little the plate has to pass through the points that it is laid over.
const LOOSE: f64 = 1e-4;

/// Where a piece ends beneath what lies over it.
pub struct Hidden {
    /// How deep inside the piece each cell is, in face heights, and how sure
    /// that is.
    cells: Grid<[f64; 2]>,
    step: f64,
}

impl Hidden {
    /// Looks at the piece `own` beneath `over`, up to `reach` face heights in.
    /// Nothing is known where no part of its outline goes out of sight.
    pub fn new(own: &Mask, over: &Mask, unit: f64, reach: f64) -> Option<Self> {
        let step = (unit / CELLS).round().max(1.0);
        let [own, over] = coarse(own, over, step as usize);
        let step = step / unit;
        let place = |y: usize, x: usize| dvec2(x as f64, y as f64) * step;

        let figure = own.or(&over);
        let beside = |mask: &Mask| own.and(&morph::dilate(mask, &morph::square(3), 1));
        let [edge, rim] = [beside(&figure.not()), beside(&over)];
        let ends = middles(&edge.and(&rim));
        let from_end = |p: DVec2| {
            let away = ends.iter().map(|&end| p.distance(end * step));
            away.fold(f64::INFINITY, f64::min)
        };

        let away = sample::distance(&figure.not());
        let level = sample::distance(&figure).zip(&away, |inside, away| (inside - away) as f32);
        let level = resample::gaussian(&level, 0.02 / step);
        let mut told: Vec<(f64, DVec2, DVec2)> = Vec::new();
        for (y, x) in edge.points() {
            let p = place(y, x);
            let away = from_end(p);
            if (END..TOLD).contains(&away) {
                told.push((away, p, inward(&level, y, x)));
            }
        }
        told.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut points: Vec<(DVec2, f64)> = Vec::new();
        for (_, p, inward) in told {
            // The outline passes on the outer side of the last cell.
            let p = p - inward * 0.5 * step;
            if points.iter().all(|(other, _)| p.distance(*other) >= APART) {
                points.push((p, 0.0));
                points.push((p + inward * BESIDE, BESIDE));
                points.push((p - inward * BESIDE, -BESIDE));
            }
        }
        if points.len() < 9 {
            return None;
        }

        let mut taken = BTreeSet::new();
        let least = rim.points().into_iter().map(|(y, x)| place(y, x));
        let least = least.filter(|&p| {
            let at = (p / (2.0 * APART)).as_i64vec2();
            from_end(p) > 2.0 * APART && taken.insert((at.y, at.x))
        });
        let mut least: Vec<(DVec2, f64)> = least
            .map(|p| (p, (LEAST * from_end(p)).min(MOST)))
            .collect();
        let mut plate = Plate::over(&points)?;
        for _ in 0..3 {
            let (short, enough): (Vec<_>, Vec<_>) = least
                .into_iter()
                .partition(|&(p, depth)| plate.at(p) < depth - 1e-3);
            if short.is_empty() {
                break;
            }
            points.extend(short);
            least = enough;
            plate = Plate::over(&points)?;
        }

        let near = morph::dilate(&over, &morph::square(3), 2);
        let away = sample::distance(&own.not());
        let cells = own.par_like(|(y, x)| {
            if !near[(y, x)] || away[(y, x)] * step > reach {
                return [0.0; 2];
            }
            let p = place(y, x);
            let far = (from_end(p) - FAR[0]) / (FAR[1] - FAR[0]);
            [plate.at(p), 1.0 - smoothstep(far)]
        });
        Some(Self {
            cells,
            step: step * unit,
        })
    }

    /// How deep inside the piece a texel is, in face heights, and how sure
    /// that is.
    pub fn at(&self, y: usize, x: usize) -> [f64; 2] {
        let [y, x] = [y, x].map(|at| (at as f64 + 0.5) / self.step - 0.5);
        sample::at_rgb(&self.cells, y, x, filter::Edge::Nearest)
    }
}

/// Both masks in cells `step` texels wide, each cell in at most one of them.
fn coarse(own: &Mask, over: &Mask, step: usize) -> [Mask; 2] {
    let (h, w) = own.shape();
    let mut sums = Grid::new(h.div_ceil(step), w.div_ceil(step), [0_usize; 2]);
    for (y, x, &own) in own.cells() {
        let sum = &mut sums[(y / step, x / step)];
        sum[0] += usize::from(own);
        sum[1] += usize::from(over[(y, x)]);
    }
    let bare = |[own, over]: [usize; 2]| (step * step).saturating_sub(own + over);
    [
        sums.map(|&sum| sum[0] >= sum[1] && sum[0] >= bare(sum)),
        sums.map(|&sum| sum[1] > sum[0] && sum[1] >= bare(sum)),
    ]
}

/// The middle of each patch.
fn middles(mask: &Mask) -> Vec<DVec2> {
    let patches = label(mask, true);
    let mut sums = vec![(DVec2::ZERO, 0.0); patches.count];
    for (y, x, &patch) in patches.map.cells() {
        if patch > 0 {
            let sum = &mut sums[patch as usize - 1];
            *sum = (sum.0 + dvec2(x as f64, y as f64), sum.1 + 1.0);
        }
    }
    sums.into_iter().map(|(sum, count)| sum / count).collect()
}

/// The way up at a cell.
fn inward(level: &Gray, y: usize, x: usize) -> DVec2 {
    let (h, w) = level.shape();
    let across = level[(y, (x + 1).min(w - 1))] - level[(y, x.saturating_sub(1))];
    let down = level[((y + 1).min(h - 1), x)] - level[(y.saturating_sub(1), x)];
    dvec2(across.into(), down.into()).normalize_or_zero()
}

/// A thin plate bent as little as it can be to pass through some points.
struct Plate {
    pins: Vec<(DVec2, f64)>,
    slope: DVec2,
    level: f64,
}

impl Plate {
    fn over(points: &[(DVec2, f64)]) -> Option<Self> {
        let count = points.len();
        let rows: Vec<usize> = (0..count + 3).collect();
        let rows = par::map(&rows, |&row| {
            let mut line = vec![0.0; count + 4];
            if let Some(&(p, value)) = points.get(row) {
                for (at, (other, _)) in points.iter().enumerate() {
                    line[at] = bend(p.distance_squared(*other));
                }
                line[row] += LOOSE;
                line[count..].copy_from_slice(&[p.x, p.y, 1.0, value]);
            } else {
                for (at, (p, _)) in points.iter().enumerate() {
                    line[at] = [p.x, p.y, 1.0][row - count];
                }
            }
            line
        });
        let found = solved(rows)?;
        let pins = points.iter().zip(&found);
        Some(Self {
            pins: pins.map(|((p, _), &by)| (*p, by)).collect(),
            slope: dvec2(found[count], found[count + 1]),
            level: found[count + 2],
        })
    }

    fn at(&self, p: DVec2) -> f64 {
        let pins = self.pins.iter();
        let bent: f64 = pins
            .map(|(pin, by)| by * bend(p.distance_squared(*pin)))
            .sum();
        bent + self.slope.dot(p) + self.level
    }
}

fn bend(squared: f64) -> f64 {
    0.5 * squared * squared.max(1e-12).ln()
}

/// Solves equations given as rows, each with its right side at the end.
fn solved(mut rows: Vec<Vec<f64>>) -> Option<Vec<f64>> {
    let count = rows.len();
    for at in 0..count {
        let largest =
            (at..count).max_by(|&a, &b| rows[a][at].abs().total_cmp(&rows[b][at].abs()))?;
        rows.swap(at, largest);
        let (done, rest) = rows.split_at_mut(at + 1);
        let pivot = &done[at];
        if pivot[at].abs() < 1e-12 {
            return None;
        }
        for row in rest {
            let by = row[at] / pivot[at];
            for (value, pivot) in row[at..].iter_mut().zip(&pivot[at..]) {
                *value -= by * pivot;
            }
        }
    }
    let mut found = vec![0.0; count];
    for at in (0..count).rev() {
        let known: f64 = (at + 1..count).map(|i| rows[at][i] * found[i]).sum();
        found[at] = (rows[at][count] - known) / rows[at][at];
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNIT: f64 = 200.0;

    /// A body whose left side is at column 120, an arm across it from row 100
    /// on.
    fn covered() -> [Mask; 2] {
        let over = Mask::from_fn(300, 400, |y, x| y >= 100 && (60..180).contains(&x));
        let own = Mask::from_fn(300, 400, |y, x| x >= 120 && !over[(y, x)]);
        [own, over]
    }

    #[test]
    fn a_side_goes_on_beneath_the_arm_across_it() {
        let [own, over] = covered();
        let hidden = Hidden::new(&own, &over, UNIT, 0.5).unwrap();
        for y in [110, 130, 150] {
            let side = (60..180).find(|&x| hidden.at(y, x)[0] > 0.0).unwrap();
            assert!(side.abs_diff(120) <= 6, "row {y}: {side}");
            assert!(hidden.at(y, side)[1] > 0.99);
        }
        // Far from where the side went out of sight, nothing is sure.
        assert!(hidden.at(290, 175)[1] < 0.01);
    }

    #[test]
    fn a_whole_outline_tells_nothing() {
        let over = Mask::from_fn(300, 400, |y, x| {
            (100..200).contains(&y) && (150..250).contains(&x)
        });
        let own = Mask::from_fn(300, 400, |y, x| {
            (20..280).contains(&y) && (20..380).contains(&x) && !over[(y, x)]
        });
        assert!(Hidden::new(&own, &over, UNIT, 0.5).is_none());
    }
}
