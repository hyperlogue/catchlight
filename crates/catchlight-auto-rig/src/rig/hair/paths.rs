//! Shortest paths through hair.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use glam::DVec2;

use super::sheet::FACE;
use crate::grid::{Grid, Mask};
use crate::ops::label::root;

/// No cell.
pub const NONE: usize = usize::MAX;

#[derive(Clone, Copy)]
struct Visit {
    cost: f64,
    at: usize,
}

impl Ord for Visit {
    fn cmp(&self, other: &Self) -> Ordering {
        let cheaper = other.cost.total_cmp(&self.cost);
        cheaper.then(other.at.cmp(&self.at))
    }
}

impl PartialOrd for Visit {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Visit {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Visit {}

fn around(at: usize, (h, w): (usize, usize)) -> impl Iterator<Item = (usize, bool)> {
    let (y, x) = (at / w, at % w);
    let near = |v: usize, n: usize| v.saturating_sub(1)..(v + 2).min(n);
    near(y, h).flat_map(move |j| {
        near(x, w)
            .map(move |i| (j * w + i, j != y && i != x))
            .filter(move |&(to, _)| to != at)
    })
}

/// How far each cell of `within` is from the cells `start` gives a distance,
/// where a pixel of the way costs `cost`, and the cell it was reached from.
pub fn distance(
    within: &Mask,
    cost: impl Fn(usize) -> f64,
    start: impl Fn(usize) -> Option<f64>,
) -> (Grid<f64>, Vec<usize>) {
    distance_up_to(f64::INFINITY, within, cost, start)
}

/// The same, with cells farther than `most` left out of reach.
pub fn distance_up_to(
    most: f64,
    within: &Mask,
    cost: impl Fn(usize) -> f64,
    start: impl Fn(usize) -> Option<f64>,
) -> (Grid<f64>, Vec<usize>) {
    let (shape, count) = (within.shape(), within.data().len());
    let mut far = vec![f64::INFINITY; count];
    let mut from = vec![NONE; count];
    let mut open = BinaryHeap::new();
    for (at, _) in within.data().iter().enumerate().filter(|(_, on)| **on) {
        if let Some(cost) = start(at) {
            far[at] = cost;
            open.push(Visit { cost, at });
        }
    }
    while let Some(Visit { cost: here, at }) = open.pop() {
        if here > far[at] {
            continue;
        }
        let own = cost(at);
        for (to, slant) in around(at, shape) {
            if !within.data()[to] {
                continue;
            }
            let length = if slant { std::f64::consts::SQRT_2 } else { 1.0 };
            let there = here + 0.5 * length * (own + cost(to));
            if there < far[to] && there <= most {
                far[to] = there;
                from[to] = at;
                open.push(Visit {
                    cost: there,
                    at: to,
                });
            }
        }
    }
    let far = Grid::from_vec(shape.0, shape.1, far).unwrap_or_default();
    (far, from)
}

/// The way from where `distance` started to `at`.
pub fn way(from: &[usize], at: usize) -> Vec<usize> {
    let back = std::iter::successors(Some(at), |&at| Some(from[at]).filter(|&at| at != NONE));
    let mut way: Vec<_> = back.collect();
    way.reverse();
    way
}

/// What a lock pays to grow over a pixel, in pixels.
#[derive(Clone, Copy)]
pub struct Fares {
    pub length: f64,
    /// Sideways, where the hair's direction is sure.
    pub across: f64,
    /// Over ink, at an angle to it.
    pub ink: f64,
    /// Away from the skull.
    pub outward: f64,
    /// Along the hair towards its tips. Every end below has a lock of its own.
    pub down: f64,
}

/// The hair locks grow through.
pub struct Ground<'a> {
    pub free: &'a Mask,
    pub flow: &'a Grid<DVec2>,
    pub sure: &'a Grid<f64>,
    pub ink: &'a Grid<f64>,
    /// What a pixel along a line costs on top, or locks would slip over it bit
    /// by bit.
    pub line: Option<&'a Grid<f64>>,
    /// The distance from the skull in pixels and the way away from it.
    pub skull: Option<(&'a Grid<f64>, &'a Grid<DVec2>)>,
}

const STEPS: [(isize, isize); 16] = [
    (0, 1),
    (1, 0),
    (1, 1),
    (1, -1),
    (1, 2),
    (2, 1),
    (1, -2),
    (2, -1),
    (1, 3),
    (3, 1),
    (1, -3),
    (3, -1),
    (2, 3),
    (3, 2),
    (2, -3),
    (3, -2),
];

struct Step {
    to: isize,
    /// The cells a long step passes over. It must not jump a gap or a line.
    over: Option<[isize; 2]>,
    unit: DVec2,
    length: f64,
}

/// Gives each cell to the seed that reaches it at the least cost: along the
/// hair is cheap, sideways dear and over ink dearer. Also what of that cost
/// was spent on moving across. `free` must keep three cells off the edges.
pub fn grow(
    ground: &Ground<'_>,
    seeds: &Grid<u32>,
    start: impl Fn(usize) -> f64,
    fares: &Fares,
) -> (Grid<u32>, Grid<f64>) {
    let (h, w) = seeds.shape();
    let steps: Vec<Step> = STEPS
        .iter()
        .flat_map(|&(dy, dx)| [(dy, dx), (-dy, -dx)])
        .map(|(dy, dx)| {
            let index = |dy: isize, dx: isize| dy * w as isize + dx;
            let half = (dy.div_euclid(2), dx.div_euclid(2));
            let length = ((dx * dx + dy * dy) as f64).sqrt();
            Step {
                to: index(dy, dx),
                over: (length > 1.5)
                    .then(|| [index(half.0, half.1), index(dy - half.0, dx - half.1)]),
                unit: DVec2::new(dx as f64, dy as f64) / length,
                length,
            }
        })
        .collect();
    let (free, ink) = (ground.free.data(), ground.ink.data());
    let mut labels = vec![0_u32; free.len()];
    let mut cost = vec![f64::INFINITY; free.len()];
    let mut aside = vec![0.0; free.len()];
    let mut open = BinaryHeap::new();
    for (at, &seed) in seeds.data().iter().enumerate() {
        if seed > 0 && free[at] {
            (cost[at], labels[at]) = (start(at), seed);
            open.push(Visit { cost: cost[at], at });
        }
    }
    while let Some(Visit { cost: here, at }) = open.pop() {
        if here > cost[at] {
            continue;
        }
        let (flow, sure) = (ground.flow.data()[at], ground.sure.data()[at]);
        for step in &steps {
            let to = at.wrapping_add_signed(step.to);
            if !free[to] || cost[to] <= here {
                continue;
            }
            let mut line = ink[to];
            if let Some(over) = step.over {
                let [a, b] = over.map(|by| at.wrapping_add_signed(by));
                if !free[a] || !free[b] {
                    continue;
                }
                line = line.max(ink[a]).max(ink[b]);
            }
            let along = step.unit.dot(flow);
            let off = (1.0 - along * along).max(0.0);
            let turn = (off - 0.02).max(0.0) * sure + 0.12 * (1.0 - sure);
            let crossing = step.length * (off.sqrt() - 0.22).max(0.0) * line * fares.ink;
            let length = fares.length + ground.line.map_or(0.0, |line| line.data()[to]);
            let mut there = here + step.length * (length + turn * fares.across) + crossing;
            if let Some((far, down)) = ground.skull {
                let (far, down) = (far.data(), down.data()[at]);
                there += fares.outward * (far[to] - far[at]).max(0.0);
                there += fares.down * (step.length * step.unit.dot(down)).max(0.0) * sure;
            }
            if there < cost[to] {
                cost[to] = there;
                aside[to] = aside[at] + crossing + 0.15 * fares.across * step.length * turn;
                labels[to] = labels[at];
                open.push(Visit {
                    cost: there,
                    at: to,
                });
            }
        }
    }
    (
        Grid::from_vec(h, w, labels).unwrap_or_default(),
        Grid::from_vec(h, w, aside).unwrap_or_default(),
    )
}

/// The free ends of the hair: cells farther from the skull than all around
/// them, by at least `rise` before they join something longer. Ends on a
/// strand too `slim` to part share a name. `far` is in pixels, negative off
/// the hair.
pub fn tips(far: &Grid<f64>, rise: f64, slim: f64) -> (Grid<u32>, u32) {
    let (shape, count) = (far.shape(), far.data().len());
    let far = far.data();
    let mut order: Vec<usize> = (0..count).filter(|&at| far[at] >= 0.0).collect();
    order.sort_by(|&a, &b| far[b].total_cmp(&far[a]));
    let mut group = vec![NONE; count];
    let mut tip = vec![NONE; count];
    let mut free = vec![false; count];
    let mut same: Vec<usize> = (0..count).collect();
    let mut seen = vec![0_u32; count];
    let (mut stamp, mut stack) = (0, Vec::new());
    for &at in &order {
        let mut held = NONE;
        for (to, _) in around(at, shape) {
            if group[to] == NONE {
                continue;
            }
            let found = root(&mut group, to);
            if held == NONE {
                held = found;
            } else if found != held {
                let (a, b) = if far[tip[held]] >= far[tip[found]] {
                    (held, found)
                } else {
                    (found, held)
                };
                if far[tip[b]] - far[at] >= rise {
                    free[tip[b]] = true;
                    // Room for two strands where they part, just above.
                    let (need, mut wide) = (slim * 0.09 * FACE * FACE, 0.0);
                    stamp += 1;
                    stack.clear();
                    stack.push(at);
                    seen[at] = stamp;
                    while let Some(k) = stack.pop() {
                        if wide >= need {
                            break;
                        }
                        wide += f64::from(u8::from(far[k] <= far[at] - 0.02 * FACE));
                        for (j, _) in around(k, shape) {
                            let near = far[j] >= 0.0
                                && far[j] <= far[at] + 0.005 * FACE
                                && far[j] >= far[at] - 0.11 * FACE;
                            if near && seen[j] != stamp {
                                seen[j] = stamp;
                                stack.push(j);
                            }
                        }
                    }
                    if wide < need && far[at] >= 0.13 * FACE {
                        same[tip[b]] = tip[a];
                    }
                }
                group[b] = a;
                held = a;
            }
        }
        if held == NONE {
            (held, tip[at]) = (at, at);
        }
        group[at] = held;
    }
    for &at in &order {
        if root(&mut group, at) == at {
            free[tip[at]] = true;
        }
    }
    let mut names = std::collections::HashMap::new();
    let mut out = Grid::new(shape.0, shape.1, 0);
    for at in (0..count).filter(|&at| free[at]) {
        let first = std::iter::successors(Some(at), |&at| Some(same[at]).filter(|&to| to != at));
        let next = names.len() as u32 + 1;
        let first = first.last().unwrap_or(at);
        out.data_mut()[at] = *names.entry(first).or_insert(next);
    }
    (out, names.len() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_point_of_a_fringe_is_an_end_but_a_bump_on_one_is_not() {
        // Three points 40, 60 and 50 rows long, the middle one with a notch
        // two rows deep in its tip.
        let far = Grid::from_fn(70, 90, |y, x| {
            let (column, across) = (x / 30, x % 30);
            let length = 20 + [20, 40, 30][column];
            let notch = if column == 1 && across == 15 { 2 } else { 0 };
            let on = y < 20 || (6..24).contains(&across) && y < length - notch;
            if on { y as f64 } else { -1.0 }
        });
        let (names, count) = tips(&far, 8.0, 3.0);
        let ends = names.cells().filter(|(_, _, name)| **name > 0);
        let mut ends: Vec<_> = ends.map(|(y, x, _)| (x / 30, y)).collect();
        ends.sort_unstable();
        assert_eq!((count, ends), (3, vec![(0, 39), (1, 59), (2, 49)]));
    }
}
