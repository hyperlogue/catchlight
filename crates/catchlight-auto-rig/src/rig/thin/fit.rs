//! Fits the motion of a thinned mesh to that of all the paint it carries.
//!
//! A vertex that moves just as the paint under it does leaves the paint
//! between vertices to one side of its path. Sharing that out leaves less of
//! it everywhere.

use glam::DVec2;

use super::collapse::{Held, Thinned};
use super::mix;
use crate::ops::mesh::Triangle;

/// How firmly a vertex keeps to the motion of the paint under it, against the
/// pull of the paint around a common vertex.
const KEEP: f64 = 0.1;
const STEPS: usize = 12;

pub struct Fit<'a> {
    done: &'a Thinned,
    /// What pulls on each vertex, or none on one that may not give way.
    load: Vec<f64>,
    keep: f64,
}

fn at((corners, shares): &(Triangle, [f64; 3]), values: &[DVec2]) -> DVec2 {
    let pairs = corners.iter().zip(shares);
    pairs.map(|(&i, share)| values[i] * *share).sum()
}

fn dot(a: &[DVec2], b: &[DVec2]) -> DVec2 {
    a.iter().zip(b).map(|(&p, &q)| p * q).sum()
}

fn ratio(a: DVec2, b: DVec2) -> DVec2 {
    DVec2::select(b.cmpgt(DVec2::ZERO), a / b, DVec2::ZERO)
}

impl<'a> Fit<'a> {
    /// `firm` tells which vertices of the full mesh must move as they did.
    pub fn new(done: &'a Thinned, firm: impl Fn(usize) -> bool) -> Self {
        let mut load = vec![0.0; done.sources.len()];
        for Held { now, .. } in &done.probes {
            for (&i, share) in now.0.iter().zip(now.1) {
                load[i] += share * share;
            }
        }
        let keep = KEEP * load.iter().sum::<f64>() / load.len().max(1) as f64;
        for (load, source) in load.iter_mut().zip(&done.sources) {
            let firm = matches!(source[..], [(old, _)] if firm(old));
            *load = if firm { 0.0 } else { *load + keep };
        }
        Self { done, load, keep }
    }

    /// The sum of what each probe pulls on the vertices around it.
    fn pull(&self, gap: impl Fn(&Held) -> DVec2) -> Vec<DVec2> {
        let mut out = vec![DVec2::ZERO; self.load.len()];
        for probe in &self.done.probes {
            let gap = gap(probe);
            for (&i, share) in probe.now.0.iter().zip(probe.now.1) {
                out[i] += gap * share;
            }
        }
        out
    }

    fn eased(&self, pull: &[DVec2]) -> Vec<DVec2> {
        let each = pull.iter().zip(&self.load);
        each.map(|(&pull, &load)| ratio(pull, DVec2::splat(load)))
            .collect()
    }

    /// Offsets of the vertices for those of the full mesh.
    pub fn offsets(&self, full: &[DVec2]) -> Vec<DVec2> {
        let sources = self.done.sources.iter();
        let mut out: Vec<DVec2> = sources.map(|source| mix(source, full)).collect();
        // Conjugate gradients for the least squares, each axis on its own.
        let mut left = self.pull(|probe| at(&probe.was, full) - at(&probe.now, &out));
        let mut way = self.eased(&left);
        let first = dot(&left, &way);
        let mut size = first;
        for _ in 0..STEPS {
            if size.cmple(first * 1e-6).all() {
                break;
            }
            let pulled = self.pull(|probe| at(&probe.now, &way));
            let turned = pulled.iter().zip(&way).map(|(&p, &w)| p + w * self.keep);
            let turned: Vec<DVec2> = turned.collect();
            let step = ratio(size, dot(&way, &turned));
            for (i, &way) in way.iter().enumerate() {
                out[i] += way * step;
                left[i] -= turned[i] * step;
            }
            let eased = self.eased(&left);
            let next = dot(&left, &eased);
            let keep = ratio(next, size);
            for (way, eased) in way.iter_mut().zip(eased) {
                *way = eased + *way * keep;
            }
            size = next;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use glam::dvec2;

    use super::*;

    /// A strip of nine columns of vertices thinned to three.
    fn strip() -> Thinned {
        let full = |column: usize, row: usize| 2 * column + row;
        let now = |column: usize, row: usize| 2 * (column / 4) + row;
        let probes = (0..8).flat_map(|column| {
            let share = (column % 4) as f64 / 4.0;
            [0, 1].map(|row| {
                let corners = [now(column, row), now(column, row) + 2, now(column, 1 - row)];
                let was = [full(column, 0), full(column, 1), full(column + 1, 0)];
                let on = f64::from(u8::from(row == 0));
                Held {
                    now: (corners, [1.0 - share, share, 0.0]),
                    was: (was, [on, 1.0 - on, 0.0]),
                }
            })
        });
        let kept = [0, 4, 8].into_iter();
        Thinned {
            tris: Vec::new(),
            sources: kept
                .flat_map(|column| [0, 1].map(|row| vec![(full(column, row), 1.0)]))
                .collect(),
            probes: probes.collect(),
        }
    }

    #[test]
    fn a_fitted_strip_strays_less_than_one_read_at_its_vertices() {
        let done = strip();
        let bent: Vec<DVec2> = (0..18)
            .map(|i| dvec2(0.0, f64::from(i / 2).powi(2)))
            .collect();
        let miss = |values: &[DVec2]| {
            let gap = |probe: &Held| at(&probe.now, values).distance(at(&probe.was, &bent));
            done.probes.iter().map(gap).sum::<f64>()
        };
        let read: Vec<DVec2> = done.sources.iter().map(|s| mix(s, &bent)).collect();
        let fitted = Fit::new(&done, |_| false).offsets(&bent);
        assert!(miss(&fitted) < 0.6 * miss(&read));

        // A welded vertex moves as it did, and rest stays rest.
        let firm = Fit::new(&done, |vertex| vertex == 8).offsets(&bent);
        assert_eq!(firm[2], read[2]);
        assert!(firm[3].distance(read[3]) > 0.1);
        let still = Fit::new(&done, |_| false).offsets(&[DVec2::ZERO; 18]);
        assert!(still.iter().all(|&p| p == DVec2::ZERO));
    }
}
