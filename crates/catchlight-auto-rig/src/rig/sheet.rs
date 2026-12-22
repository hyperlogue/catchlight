use std::f64::consts::PI;
use std::sync::{Arc, Mutex, PoisonError};

use glam::{DVec2, dvec2};

use super::layers::Rect;
use super::strand::link_count;
use crate::grid::Grid;
use crate::ops::filter::{self, Edge};
use crate::ops::label::label;
use crate::ops::math::{argmin, interp, linspace, smoothstep};
use crate::ops::mesh::KdTree;
use crate::ops::sample;

const CHORD_PX: f64 = 1.0;
pub const LIMIT: f64 = 20.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Strand {
    pub x: f64,
    pub joints: Vec<DVec2>,
}

impl Strand {
    #[must_use]
    pub const fn links(&self) -> usize {
        self.joints.len() - 1
    }

    #[must_use]
    pub fn end(&self) -> f64 {
        self.joints[self.links()].y
    }

    fn x_at(&self, y: f64) -> f64 {
        let (xs, ys): (Vec<f64>, Vec<f64>) = self.joints.iter().map(|p| (p.x, p.y)).unzip();
        interp(y, &ys, &xs)
    }
}

#[derive(Debug, Clone, Copy)]
struct Band {
    x: f64,
    end: f64,
}

#[must_use]
pub fn layout(
    paint: &[DVec2],
    top: f64,
    step: f64,
    chin: f64,
    unit: f64,
    front: bool,
) -> Vec<Strand> {
    let lower = |paint: &[DVec2], y: f64| -> Vec<DVec2> {
        paint.iter().copied().filter(|p| p.y > y).collect()
    };
    let below = lower(paint, top);
    let mut found = Vec::new();
    for lock in locks(&lower(&below, chin)) {
        if lock.len() as f64 >= step {
            found.extend(bands(&lock, top, step));
        }
    }
    let long = found.clone();
    found.extend(bands(&below, top, step).into_iter().filter(|band| {
        band.end <= chin && long.iter().all(|lock| (lock.x - band.x).abs() > step / 2.0)
    }));
    found.sort_by(|a, b| b.end.total_cmp(&a.end));
    let mut kept: Vec<Band> = Vec::new();
    for band in found {
        if kept.iter().all(|k| (band.x - k.x).abs() >= step / 2.0) {
            kept.push(band);
        }
    }
    kept.sort_by(|a, b| a.x.total_cmp(&b.x));
    let edge = |i: usize| f64::midpoint(kept[i].x, kept[i + 1].x);
    let strand = |(i, band): (usize, &Band)| {
        let paint: Vec<DVec2> = below
            .iter()
            .copied()
            .filter(|p| {
                (i == 0 || p.x >= edge(i - 1))
                    && (i + 1 == kept.len() || p.x < edge(i))
                    && p.y <= band.end
            })
            .collect();
        hang(&paint, band.x, unit, front)
    };
    kept.iter().enumerate().filter_map(strand).collect()
}

fn locks(paint: &[DVec2]) -> Vec<Vec<DVec2>> {
    if paint.is_empty() {
        return Vec::new();
    }
    let (cover, origin) = raster(paint, 0.0);
    let labels = label(&cover, true);
    let mut out = vec![Vec::new(); labels.count];
    for &p in paint {
        out[labels.map[cell(p, origin)] as usize - 1].push(p);
    }
    out
}

fn bands(paint: &[DVec2], top: f64, step: f64) -> Vec<Band> {
    if paint.is_empty() {
        return Vec::new();
    }
    let bounds = Rect::of(paint);
    let count = (bounds.w() / step).round_ties_even().max(1.0) as usize;
    let edges = linspace(bounds.x0, bounds.x1, count + 1);
    let band = |i: usize| {
        let within = |p: &&DVec2| p.x >= edges[i] && (p.x < edges[i + 1] || i + 1 == count);
        let paint = || paint.iter().filter(within);
        let end = paint().map(|p| p.y).reduce(f64::max)?;
        if end - top < 0.25 * step {
            return None;
        }
        let low = paint().filter(|p| p.y >= f64::midpoint(top, end));
        let (sum, count) = low.fold((0.0, 0.0), |(sum, count), p| (sum + p.x, count + 1.0));
        Some(Band {
            x: sum / count,
            end,
        })
    };
    (0..count).filter_map(band).collect()
}

fn hang(paint: &[DVec2], x: f64, unit: f64, front: bool) -> Option<Strand> {
    if paint.is_empty() {
        return None;
    }
    let tree = KdTree::new(paint);
    let nearest = |p: DVec2| paint[tree.nearest(p).1];
    let bounds = Rect::of(paint);
    let mut path: Vec<DVec2> = linspace(bounds.y0, bounds.y1, 17)
        .into_iter()
        .map(|y| nearest(dvec2(x, y)))
        .collect();
    for (at, y) in [(0, bounds.y0), (16, bounds.y1)] {
        let row: Vec<f64> = paint.iter().filter(|p| p.y == y).map(|p| p.x).collect();
        let gaps: Vec<f64> = row.iter().map(|near| (near - x).abs()).collect();
        path[at] = dvec2(row[argmin(&gaps)], y);
    }
    let mut run = vec![0.0];
    for pair in path.windows(2) {
        run.push(run[run.len() - 1] + pair[0].distance(pair[1]));
    }
    let (xs, ys): (Vec<f64>, Vec<f64>) = path.iter().map(|p| (p.x, p.y)).unzip();
    let links = link_count(run[16], unit, front);
    let joints: Vec<DVec2> = linspace(0.0, run[16], links + 1)
        .into_iter()
        .map(|at| nearest(dvec2(interp(at, &run, &xs), interp(at, &run, &ys))))
        .collect();
    let hangs = joints.windows(2).all(|pair| pair[1].y - pair[0].y >= 2.0);
    hangs.then_some(Strand { x, joints })
}

fn cell(p: DVec2, origin: DVec2) -> (usize, usize) {
    let at = (p - origin).floor();
    (at.y as usize, at.x as usize)
}

fn raster(paint: &[DVec2], margin: f64) -> (Grid<bool>, DVec2) {
    let bounds = Rect::of(paint);
    let origin = dvec2(bounds.x0, bounds.y0).floor() - margin;
    let size = dvec2(bounds.x1, bounds.y1).ceil() + margin - origin;
    let mut cover = Grid::new(size.y as usize + 1, size.x as usize + 1, false);
    for &p in paint {
        cover[cell(p, origin)] = true;
    }
    (cover, origin)
}

const GAP: f64 = 50.0;
const BLUR: f64 = 3.0;

#[derive(Debug)]
pub struct Blend {
    strands: Vec<Strand>,
    fade: f64,
    origin: DVec2,
    across: Grid<f64>,
    last: Mutex<(Vec<DVec2>, Arc<Grid<f64>>)>,
}

impl Blend {
    #[must_use]
    pub fn new(paint: &[DVec2], strands: &[Strand], fade: f64) -> Self {
        assert!(!strands.is_empty());
        let (cover, origin) = raster(paint, 4.0 * BLUR);
        let cover = filter::gaussian(&cover.map(|&set| f64::from(u8::from(set))), BLUR);
        let mut across = cover.map(|v| 1.0 + GAP * (1.0 - v.clamp(0.0, 1.0)));
        for y in 0..across.h() {
            let mut sum = 0.0;
            for value in across.row_mut(y) {
                sum += *value;
                *value = sum;
            }
        }
        Self {
            strands: strands.to_vec(),
            fade,
            origin,
            across,
            last: Mutex::new((Vec::new(), Arc::new(Grid::new(0, strands.len(), 0.0)))),
        }
    }

    fn coordinate(&self, p: DVec2) -> f64 {
        let (h, w) = self.across.shape();
        let at = p - self.origin;
        let held = at.clamp(DVec2::ZERO, dvec2((w - 1) as f64, (h - 1) as f64));
        let inside = sample::at(&self.across, held.y, held.x, Edge::Nearest);
        inside + (at.x - held.x) * (1.0 + GAP)
    }

    #[must_use]
    pub fn weights(&self, points: &[DVec2]) -> Arc<Grid<f64>> {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if last.0 != points {
            let mut out = Grid::new(points.len(), self.strands.len(), 0.0);
            for (i, &p) in points.iter().enumerate() {
                self.weigh(p, out.row_mut(i));
            }
            *last = (points.to_vec(), Arc::new(out));
        }
        Arc::clone(&last.1)
    }

    fn weigh(&self, p: DVec2, out: &mut [f64]) {
        let u = self.coordinate(p);
        let at: Vec<f64> = self
            .strands
            .iter()
            .map(|strand| self.coordinate(dvec2(strand.x_at(p.y), p.y)))
            .collect();
        let present: Vec<f64> = self
            .strands
            .iter()
            .map(|strand| 1.0 - smoothstep((p.y - strand.end()) / self.fade))
            .collect();
        let fading: Vec<usize> = (0..present.len())
            .filter(|&k| present[k] > 0.0 && present[k] < 1.0)
            .collect();
        for chosen in 0..1_usize << fading.len() {
            let taken = |k: usize| {
                let bit = fading.iter().position(|&fading| fading == k);
                bit.map_or(present[k] >= 1.0, |bit| chosen >> bit & 1 == 1)
            };
            let mass: f64 = fading
                .iter()
                .map(|&k| {
                    if taken(k) {
                        present[k]
                    } else {
                        1.0 - present[k]
                    }
                })
                .product();
            let mut nodes: Vec<usize> = (0..present.len()).filter(|&k| taken(k)).collect();
            if nodes.is_empty() {
                nodes.extend(0..present.len());
            }
            split(u, &at, &nodes, mass, out);
        }
    }
}

fn split(u: f64, at: &[f64], nodes: &[usize], mass: f64, out: &mut [f64]) {
    if let [node] = nodes {
        out[*node] += mass;
        return;
    }
    let before = nodes.iter().filter(|&&k| at[k] < u).count();
    let i = before.clamp(1, nodes.len() - 1);
    let (a, b) = (nodes[i - 1], nodes[i]);
    let s = smoothstep((u - at[a]) / (at[b] - at[a]));
    out[a] += mass * (1.0 - s);
    out[b] += mass * s;
}

#[must_use]
pub fn turn(p: DVec2, strand: &Strand, link: usize, theta: f64) -> DVec2 {
    if theta == 0.0 {
        return DVec2::ZERO;
    }
    let hinge = strand.joints[link];
    let run = 0.5 * (strand.joints[link + 1].y - hinge.y);
    let (u, s) = (p - hinge).into();
    let phi = theta * s.clamp(0.0, run) / run;
    let beyond = (s - run).max(0.0);
    let (sin, cos) = phi.sin_cos();
    let x = run / theta * (1.0 - cos) + beyond * sin + u * cos;
    let y = run / theta * sin + beyond * cos - u * sin + s.min(0.0);
    dvec2(x - u, y - s)
}

#[must_use]
pub fn keys(limit: f64, radius: f64) -> Vec<f64> {
    let full = PI * limit;
    let spacing = if radius > 0.0 {
        2.0 * (1.0 - CHORD_PX / radius).max(-1.0).acos()
    } else {
        full
    };
    let per_side = (full / spacing).ceil().max(1.0) as usize;
    linspace(-limit, limit, 2 * per_side + 1)
}

#[must_use]
pub fn reach(
    paint: &[DVec2],
    weights: &Grid<f64>,
    strands: &[Strand],
    strand: usize,
    link: usize,
) -> f64 {
    let joints = &strands[strand].joints;
    let hinge = joints[link];
    paint
        .iter()
        .enumerate()
        .filter(|&(i, p)| weights[(i, strand)] > 0.0 && p.y > hinge.y)
        .map(|(_, p)| p.distance(hinge))
        .reduce(f64::max)
        .unwrap_or_else(|| joints[link + 1].distance(hinge))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(x: std::ops::Range<i32>, y: std::ops::Range<i32>) -> Vec<DVec2> {
        let row = |y: i32| x.clone().map(move |x| dvec2(x.into(), y.into()) + 0.5);
        y.flat_map(row).collect()
    }

    fn two_locks() -> Vec<DVec2> {
        let mut paint = block(0..140, 0..40);
        paint.extend(block(0..30, 40..140));
        paint.extend(block(110..140, 40..90));
        paint
    }

    fn strands() -> Vec<Strand> {
        layout(&two_locks(), 10.0, 40.0, 60.0, 80.0, false)
    }

    #[test]
    fn each_lock_and_each_gap_between_them_gets_a_strand() {
        let found: Vec<(f64, f64, usize)> = strands()
            .iter()
            .map(|s| (s.x, s.end(), s.links()))
            .collect();
        assert_eq!(found, [(15.0, 139.5, 4), (70.0, 39.5, 2), (125.0, 89.5, 3)]);
        assert!(layout(&two_locks(), 150.0, 40.0, 60.0, 80.0, false).is_empty());
    }

    #[test]
    fn weights_share_every_point_and_do_not_cross_a_gap() {
        let strands = strands();
        let paint = two_locks();
        let blend = Blend::new(&paint, &strands, 40.0);
        let weights = blend.weights(&paint);
        assert!(Arc::ptr_eq(&weights, &blend.weights(&paint)));
        for i in 0..paint.len() {
            assert!((weights.row(i).iter().sum::<f64>() - 1.0).abs() < 1e-9);
        }
        let tips = blend.weights(&[dvec2(29.0, 130.0), dvec2(15.0, 135.0), dvec2(70.0, 39.0)]);
        assert!(tips[(0, 0)] > 0.99 && tips[(1, 0)] > 0.99);
        assert!((tips[(2, 1)] - 0.999_539_375_728_9).abs() < 1e-9);
        let straight = reach(&paint, &weights, &strands, 0, 0);
        assert!(straight > strands[0].joints[0].distance(strands[0].joints[4]) - 1e-9);
        let last = reach(&[], &weights, &strands, 1, 1);
        assert_eq!(last, strands[1].joints[1].distance(strands[1].joints[2]));
    }

    #[test]
    fn a_turn_bends_then_swings_the_rest() {
        let strand = Strand {
            x: 0.0,
            joints: vec![DVec2::ZERO, dvec2(0.0, 20.0), dvec2(0.0, 40.0)],
        };
        let theta = 0.5;
        let moved = |x, y| dvec2(x, y) + turn(dvec2(x, y), &strand, 0, theta);
        assert_eq!(moved(3.0, -5.0), dvec2(3.0, -5.0));
        assert_eq!(turn(dvec2(3.0, 9.0), &strand, 0, 0.0), DVec2::ZERO);
        let swung = moved(0.0, 40.0) - moved(0.0, 30.0);
        assert!((swung - 10.0 * dvec2(theta.sin(), theta.cos())).length() < 1e-9);
        assert_eq!(turn(dvec2(3.0, 19.0), &strand, 1, theta), DVec2::ZERO);
    }

    #[test]
    fn wider_swings_need_more_keys() {
        assert_eq!(keys(0.1, 0.0), [-0.1, 0.0, 0.1]);
        assert_eq!(keys(0.1, 10.0).len(), 3);
        assert_eq!(keys(0.1, 200.0).len(), 5);
    }
}
