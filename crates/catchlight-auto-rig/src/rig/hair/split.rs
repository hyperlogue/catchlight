//! Parts a sheet of hair into locks: every free end seeds one, each pixel
//! goes to the seed it is reached from most cheaply, and borders the hair
//! runs straight across are taken out again.

use std::collections::{BTreeMap, HashMap};

use glam::{DVec2, dvec2};

use super::given::SEVERAL;
use super::paths::{Fares, Ground, NONE, distance, grow, tips};
use super::sheet::{Cover, FACE, Head, Sheet, Strokes};
use super::zones::{BEHIND, OVER, Zones};
use super::{ACROSS, INK, borders, grown, opened};
use crate::grid::{Grid, Mask, Window};
use crate::ops::label::{label, root};
use crate::ops::math::{linspace, quantile};
use crate::ops::{filter, morph, sample};

/// How far a tip stands clear before it is an end of its own.
const RISE: f64 = 0.085;
/// The width of a strand too slim to part.
const SLIM: f64 = 0.13;
/// Hair this dear to reach from any end has one of its own that lies hidden.
const FAR: f64 = 0.38;
/// Locks wider than this are parted, into locks about this wide.
const WIDE: f64 = 0.36;
const STEP: f64 = 0.28;
/// The least area and length worth moving.
const AREA: f64 = 0.006;
const LENGTH: f64 = 0.12;
/// What is this small and sticks out sideways into a neighbour is part of it.
const BUMP: f64 = 0.0012;
/// The share of the thinner lock that must run across a border to join two
/// locks, in one zone and between zones.
const THROUGH: f64 = 0.8;
const ACROSS_ZONES: f64 = 0.55;
/// The least length of a false border.
const SEAM: f64 = 0.03;
/// The lower part of a lock that is its end, the share of its width that runs
/// on past it where it only stops, and the share of that which the lock it goes
/// on in has to take.
const STUMP: f64 = 0.35;
const BLUNT: f64 = 0.5;
const ON: f64 = 0.55;
/// Hair ending this close below the cap stays with it.
const SCALP: f64 = 0.22;
/// Hair seen past the neck and a strand over the clothes are one lock if this
/// much of the border between them lies across the hair, or if so much of the
/// width of that hair falls over the clothes.
const RUNS_ON: f64 = 0.55;
const WHOLE: f64 = 0.9;
/// Hair behind the head with less of an outline than this swings unseen.
const OPEN: f64 = 0.12;
/// Working pixels to either side of the middle of a rim along the clothes.
const RIM: usize = 4;
/// The same for what joins two strands side by side.
const BRIDGE: usize = 2;
/// How far from its neighbours a lock is sure of its own.
const CORE: f64 = 0.05;

/// The locks of one sheet, at its working scale.
pub struct Split {
    /// The hair that rests on the skull.
    pub cap: Mask,
    /// The lock of each pixel, 0 for none.
    pub labels: Grid<u32>,
    pub count: usize,
    /// Which locks lie enclosed behind the head, from the first on.
    pub still: Vec<bool>,
    pub zones: Zones,
    /// Along the hair from the skull, in face widths. Infinite off it.
    pub far: Grid<f64>,
    /// The pixel each was reached from on the way down from the skull.
    pub from: Vec<usize>,
    /// The way the hair runs, away from the skull.
    pub down: Grid<DVec2>,
}

pub fn finite(far: &Grid<f64>) -> Mask {
    far.map(|far| far.is_finite())
}

fn cost(strokes: &Strokes) -> impl Fn(usize) -> f64 {
    |at| 1.0 + strokes.line.data()[at].clamp(0.0, 1.5)
}

/// How far each place lies along the hair from the cap. Loose hair counts
/// from its own upper end.
fn reach(sheet: &Sheet, strokes: &Strokes, cap: &Mask) -> (Grid<f64>, Vec<usize>) {
    let solid = sheet.solid();
    let pieces = label(&solid, true);
    let held = pieces.counts(cap);
    let rim = cap.and_not(&morph::erode(cap, &morph::cross(), 2));
    let mut start = rim;
    let mut lead = vec![0.0; pieces.count + 1];
    let to_cap = cap.any().then(|| sample::distance(&cap.not()));
    for (i, window) in pieces.windows().into_iter().enumerate() {
        if held[i] > 0 {
            continue;
        }
        let row = pieces.map.row(window.y0);
        let top: Vec<_> = (0..row.len())
            .filter(|&x| row[x] as usize == i + 1)
            .collect();
        let at = (window.y0, top[top.len() / 2]);
        start[at] = true;
        lead[i + 1] = to_cap.as_ref().map_or(0.0, |far| far[at] / FACE);
    }
    let from_start = |at: usize| start.data()[at].then_some(0.0);
    let (mut far, from) = distance(&solid, cost(strokes), from_start);
    for ((far, &cap), &piece) in far
        .data_mut()
        .iter_mut()
        .zip(cap.data())
        .zip(pieces.map.data())
    {
        *far = if cap { 0.0 } else { *far } / FACE + lead[piece as usize];
    }
    (far, from)
}

/// The same for hair that comes out from under the rest: from the upper end
/// of each piece.
fn rooted(free: &Mask, strokes: &Strokes, places: &Grid<DVec2>, far: &mut Grid<f64>) {
    let pieces = label(free, true);
    let mut top = vec![(f64::INFINITY, f64::INFINITY); pieces.count + 1];
    for (at, &piece) in pieces.map.data().iter().enumerate() {
        let (height, near) = &mut top[piece as usize];
        *height = height.min(places.data()[at].y);
        *near = near.min(far.data()[at]);
    }
    let start = |at: usize| {
        let (height, _) = top[pieces.map.data()[at] as usize];
        (places.data()[at].y < height + 0.12).then_some(0.0)
    };
    let (found, _) = distance(free, cost(strokes), start);
    for (at, far) in far.data_mut().iter_mut().enumerate() {
        if free.data()[at] {
            *far = found.data()[at] / FACE + top[pieces.map.data()[at] as usize].1;
        }
    }
}

/// `flow` pointing away from the skull. The distance starts anew where hair
/// comes out from behind the rest, so each zone is looked at by itself.
fn downward(flow: &Grid<DVec2>, far: &Grid<f64>, zones: &Grid<u8>) -> Grid<DVec2> {
    let mut out = flow.clone();
    let known = finite(far);
    let kernel = filter::gaussian_kernel(2.0, 0);
    let smooth = |grid| filter::separable(&grid, &kernel, &kernel);
    let (h, w) = flow.shape();
    for zone in [OVER, BEHIND] {
        let own = zones.zip(&known, |&held, &known| known && held == zone);
        if !own.any() {
            continue;
        }
        let share = smooth(own.to_gray());
        let sum = smooth(own.zip(far, |&own, &far| if own { far as f32 } else { 0.0 }));
        let mean = sum.zip(&share, |&sum, &share| f64::from(sum / share.max(1e-6)));
        let slope = |a: (usize, usize), b: (usize, usize), step: usize| {
            (mean[b] - mean[a]) / step.max(1) as f64
        };
        for (y, x) in own.points() {
            let (y0, y1) = (y.saturating_sub(1), (y + 1).min(h - 1));
            let (x0, x1) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let rise = dvec2(
                slope((y, x0), (y, x1), x1 - x0),
                slope((y0, x), (y1, x), y1 - y0),
            );
            if flow[(y, x)].dot(rise) < 0.0 {
                out[(y, x)] = -flow[(y, x)];
            }
        }
    }
    out
}

/// A name for every free end of `free`, and how many there are.
fn ends(free: &Mask, far: &Grid<f64>) -> (Grid<u32>, u32) {
    let on = free.zip(far, |&free, far| free && far.is_finite());
    let kernel = filter::gaussian_kernel(0.7, 0);
    let smooth = |grid| filter::separable(&grid, &kernel, &kernel);
    let share = smooth(on.to_gray());
    let sum = smooth(on.zip(far, |&on, &far| if on { far as f32 } else { 0.0 }));
    let far = Grid::from_fn(on.h(), on.w(), |y, x| {
        let at = (y, x);
        if on[at] {
            f64::from(sum[at] / share[at].max(1e-6)) * FACE
        } else {
            -1.0
        }
    });
    tips(&far, RISE * FACE, SLIM)
}

struct Extent {
    /// Pixels.
    area: f64,
    /// The nearest and the farthest from the skull.
    near: f64,
    far: f64,
}

impl Extent {
    fn length(&self) -> f64 {
        self.far - self.near
    }

    /// Pixels across.
    fn width(&self) -> f64 {
        self.area / (self.length() * FACE).max(4.0)
    }
}

fn extents(labels: &Grid<u32>, far: &Grid<f64>, count: usize) -> Vec<Extent> {
    let blank = || Extent {
        area: 0.0,
        near: f64::INFINITY,
        far: f64::NEG_INFINITY,
    };
    let mut out: Vec<_> = (0..=count).map(|_| blank()).collect();
    for (&name, &far) in labels.data().iter().zip(far.data()) {
        if name > 0 {
            let held = &mut out[name as usize];
            held.area += 1.0;
            held.near = held.near.min(far);
            held.far = held.far.max(far);
        }
    }
    out
}

/// Neighbouring cells of two locks, and the step from the one to the other.
fn seams(labels: &Grid<u32>) -> impl Iterator<Item = ([(usize, usize); 2], DVec2)> {
    let (h, w) = labels.shape();
    let steps = [(0, 1), (1, 0)].into_iter();
    steps.flat_map(move |(dy, dx)| {
        let from = (0..h - dy).flat_map(move |y| (0..w - dx).map(move |x| (y, x)));
        let cells = from.map(move |(y, x)| [(y, x), (y + dy, x + dx)]);
        let apart = cells.filter(|cells| {
            let [a, b] = cells.map(|at| labels[at]);
            a != b && a > 0 && b > 0
        });
        apart.map(move |cells| (cells, dvec2(dx as f64, dy as f64)))
    })
}

/// The part of `map` that holds each name, from the first on.
fn windows(labels: &Grid<u32>, count: usize) -> Vec<Option<Window>> {
    let found = crate::ops::label::Labels {
        map: labels.clone(),
        count,
    };
    found.windows_within(&Mask::new(labels.h(), labels.w(), true))
}

/// Seeds the locks of one zone at their ends, and grows them.
struct Growth<'a> {
    ground: Ground<'a>,
    far: &'a Grid<f64>,
    seeds: Grid<u32>,
    count: u32,
}

impl Growth<'_> {
    fn grown(&self) -> (Grid<u32>, Grid<f64>) {
        let fares = Fares {
            length: 0.3,
            across: ACROSS,
            ink: INK,
            outward: 5.0,
            down: 1.5,
        };
        grow(&self.ground, &self.seeds, |_| 0.0, &fares)
    }

    fn seed(&mut self, at: (usize, usize)) {
        self.count += 1;
        self.seeds[at] = self.count;
    }

    /// Hair no end reaches without crossing lines is a lock whose end lies
    /// hidden.
    fn seed_hidden(&mut self, aside: &Grid<f64>) -> bool {
        let dear = self
            .ground
            .free
            .zip(aside, |&free, &aside| free && aside > FAR * FACE);
        let found = label(&dear, true);
        let sizes = extents(&found.map, self.far, found.count);
        let before = self.count;
        for (i, window) in found.windows().into_iter().enumerate() {
            let size = &sizes[i + 1];
            if size.area < AREA * FACE * FACE || size.length() < LENGTH {
                continue;
            }
            let inside = |at: (usize, usize)| found.map[at] as usize == i + 1;
            let deep = depth(window, inside);
            let end = |&(y, x): &(usize, usize)| self.far[(y, x)] > size.far - 0.08;
            if let Some(at) = deepest(window, &deep, |at| inside(at) && end(&at)) {
                self.seed(at);
            }
        }
        self.count > before
    }

    /// What stays wide is parted between its lines, or evenly where it has
    /// none.
    fn part_wide(&mut self, labels: &Grid<u32>) -> bool {
        let before = self.count;
        let sizes = extents(labels, self.far, before as usize);
        let windows = windows(labels, before as usize);
        for (i, window) in windows.into_iter().enumerate() {
            let (Some(window), size) = (window, &sizes[i + 1]) else {
                continue;
            };
            let length = size.length();
            let width = size.area / (FACE * FACE) / length.max(0.1);
            let parts = (width / STEP).round_ties_even() as usize;
            if width < WIDE || length < 0.2 || parts < 2 {
                continue;
            }
            let inside = |at: (usize, usize)| labels[at] as usize == i + 1;
            let cells = |low: f64, high: f64| {
                let (low, high) = (size.far - low * length, size.far - high * length);
                let rows = window.y0..window.y1;
                let all = rows.flat_map(|y| (window.x0..window.x1).map(move |x| (y, x)));
                let mut cells: Vec<_> = all.collect();
                cells.retain(|&at| inside(at) && self.far[at] > low && self.far[at] < high);
                cells
            };
            let cells = cells(0.45, 0.12);
            if cells.len() < 20 {
                continue;
            }
            let twice = |f: DVec2| dvec2(f.x * f.x - f.y * f.y, 2.0 * f.x * f.y);
            let way: DVec2 = cells.iter().map(|&at| twice(self.ground.flow[at])).sum();
            let across = DVec2::from_angle(0.5 * way.to_angle()).perp();
            let places: Vec<f64> = cells
                .iter()
                .map(|&(y, x)| across.dot(dvec2(x as f64, y as f64)))
                .collect();
            let cuts = self.cuts(&cells, &places, parts);
            for y in window.y0..window.y1 {
                for x in window.x0..window.x1 {
                    if inside((y, x)) {
                        self.seeds[(y, x)] = 0;
                    }
                }
            }
            for pair in cuts.windows(2) {
                let mut band = Mask::new(window.h(), window.w(), false);
                let chosen = cells.iter().zip(&places);
                let chosen = chosen.filter(|&(_, &at)| pair[0] <= at && at <= pair[1]);
                for (&(y, x), _) in chosen {
                    band[(y - window.y0, x - window.x0)] = true;
                }
                if band.count() < 8 {
                    continue;
                }
                let deep = sample::inset(&band);
                if let Some(at) = deepest(window, &deep, |_| true) {
                    self.seed(at);
                }
            }
        }
        self.count > before
    }

    /// Where to part a wide lock, along the darkest line near each even cut.
    fn cuts(&self, cells: &[(usize, usize)], places: &[f64], parts: usize) -> Vec<f64> {
        let mut cuts: Vec<f64> = linspace(0.0, 1.0, parts + 1)
            .into_iter()
            .map(|share| quantile(places, share))
            .collect();
        for c in 1..parts {
            let (left, right) = (cuts[c] - cuts[c - 1], cuts[c + 1] - cuts[c]);
            let mut best = (0.12, cuts[c]);
            for at in linspace(cuts[c] - 0.35 * left, cuts[c] + 0.35 * right, 25) {
                let near = cells.iter().zip(places);
                let near = near.filter(|&(_, &place)| (place - at).abs() < 1.5);
                let (sum, count) = near.fold((0.0, 0.0), |(sum, count), (&cell, _)| {
                    (sum + self.ground.ink[cell], count + 1.0)
                });
                if count > 0.0 && sum / count > best.0 {
                    best = (sum / count, at);
                }
            }
            cuts[c] = best.1;
        }
        cuts
    }
}

/// How deep inside its own region each cell of a window lies.
fn depth(window: Window, inside: impl Fn((usize, usize)) -> bool) -> Grid<f64> {
    sample::inset(&Mask::from_fn(window.h(), window.w(), |y, x| {
        inside((window.y0 + y, window.x0 + x))
    }))
}

fn deepest(
    window: Window,
    deep: &Grid<f64>,
    fits: impl Fn((usize, usize)) -> bool,
) -> Option<(usize, usize)> {
    let mut best = None;
    for (y, x, &deep) in deep.cells() {
        let at = (window.y0 + y, window.x0 + x);
        if deep > 0.0 && best.is_none_or(|(most, _)| deep > most) && fits(at) {
            best = Some((deep, at));
        }
    }
    best.map(|(_, at)| at)
}

fn locks_of_zone(free: &Mask, far: &Grid<f64>, down: &Grid<DVec2>, strokes: &Strokes) -> Grid<u32> {
    let pixels = far.map(|&far| if far.is_finite() { far * FACE } else { 0.0 });
    let (seeds, count) = ends(free, far);
    let mut growth = Growth {
        ground: Ground {
            free,
            flow: &strokes.flow,
            sure: &strokes.sure,
            ink: &strokes.ink,
            line: None,
            skull: Some((&pixels, down)),
        },
        far,
        seeds,
        count,
    };
    let (mut labels, mut aside) = growth.grown();
    for _ in 0..3 {
        if !growth.seed_hidden(&aside) {
            break;
        }
        (labels, aside) = growth.grown();
    }
    if growth.part_wide(&labels) {
        (labels, _) = growth.grown();
    }
    labels
}

/// The locks while they are being joined and tidied.
struct Locks<'a> {
    labels: Grid<u32>,
    /// The zone of each lock, from the first on.
    zones: Vec<u8>,
    far: &'a Grid<f64>,
    ink: &'a Grid<f64>,
    down: &'a Grid<DVec2>,
    votes: &'a Grid<f64>,
}

/// A stretch of border between two locks, with the hair that runs over it
/// off the ink, from the first to the second.
struct Contact {
    from: usize,
    to: usize,
    flow: f64,
    cells: Vec<[(usize, usize); 2]>,
}

impl Locks<'_> {
    /// Drops the names nothing goes by.
    fn renumber(&mut self) {
        let mut used = vec![0; self.zones.len() + 1];
        for &name in self.labels.data() {
            used[name as usize] = 1;
        }
        let mut next = 0;
        let mut zones = Vec::new();
        for (name, slot) in used.iter_mut().enumerate().skip(1) {
            if *slot > 0 {
                next += 1;
                *slot = next;
                zones.push(self.zones[name - 1]);
            }
        }
        used[0] = 0;
        for name in self.labels.data_mut() {
            *name = used[*name as usize];
        }
        self.zones = zones;
    }

    fn extents(&self) -> Vec<Extent> {
        extents(&self.labels, self.far, self.zones.len())
    }

    fn windows(&self) -> Vec<Option<Window>> {
        windows(&self.labels, self.zones.len())
    }

    fn contacts(&self) -> Vec<Contact> {
        struct Pair {
            names: (u32, u32),
            flow: f64,
            cells: [(usize, usize); 2],
        }
        let mut pairs = Vec::new();
        let mut at_cell = HashMap::<(usize, usize), Vec<usize>>::new();
        for (cells, step) in seams(&self.labels) {
            let [a, b] = cells.map(|at| self.labels[at]);
            let way = cells.map(|at| self.down[at].dot(step));
            let ink = cells.map(|at| self.ink[at]).into_iter().fold(0.0, f64::max);
            let flow = 0.5 * (way[0] + way[1]) * (1.0 - (1.6 * ink).clamp(0.0, 1.0));
            at_cell.entry(cells[0]).or_default().push(pairs.len());
            pairs.push(Pair {
                names: (a.min(b), a.max(b)),
                flow: if a < b { flow } else { -flow },
                cells,
            });
        }
        let mut group: Vec<usize> = (0..pairs.len()).collect();

        for (i, pair) in pairs.iter().enumerate() {
            let (y, x) = pair.cells[0];
            for j in y.saturating_sub(2)..y + 3 {
                for k in x.saturating_sub(2)..x + 3 {
                    for &other in at_cell.get(&(j, k)).into_iter().flatten() {
                        if pairs[other].names == pair.names {
                            let (a, b) = (root(&mut group, i), root(&mut group, other));
                            group[a.max(b)] = a.min(b);
                        }
                    }
                }
            }
        }
        let mut found = BTreeMap::<usize, Contact>::new();
        for (i, pair) in pairs.iter().enumerate() {
            let contact = found.entry(root(&mut group, i)).or_insert_with(|| Contact {
                from: pair.names.0 as usize,
                to: pair.names.1 as usize,
                flow: 0.0,
                cells: Vec::new(),
            });
            contact.flow += pair.flow;
            contact.cells.push(pair.cells);
        }
        let mut found: Vec<_> = found.into_values().collect();
        for contact in &mut found {
            if contact.flow < 0.0 {
                std::mem::swap(&mut contact.from, &mut contact.to);
                contact.flow = -contact.flow;
            }
        }
        found
    }

    /// Joins locks the hair runs straight between, or with `cut_across` only
    /// the strands a border cuts across. `zones` follows where a lock goes on
    /// that tells nothing of its own.
    fn fuse(&mut self, zones: &mut Grid<u8>, cut_across: bool) {
        loop {
            let sizes = self.extents();
            let mut best = (1.0, 0, 0);
            for contact in self.contacts() {
                if contact.flow <= 0.025 * FACE {
                    continue;
                }
                let (i, j) = (contact.from, contact.to);
                let same = self.zones[i - 1] == self.zones[j - 1];
                let width = sizes[i].width().min(sizes[j].width()).max(4.0);
                let share = contact.flow / width / if same { THROUGH } else { ACROSS_ZONES };
                if share <= 0.6 * best.0 {
                    continue;
                }
                let mean = |name: usize| {
                    let side = |cells: &[(usize, usize); 2]| {
                        let first = self.labels[cells[0]] as usize == name;
                        self.far[cells[usize::from(!first)]]
                    };
                    contact.cells.iter().map(side).sum::<f64>() / contact.cells.len() as f64
                };
                let ends = mean(i) > sizes[i].far - (0.5 * sizes[i].length()).max(0.12);
                let begins = mean(j) < sizes[j].near + (0.15 * sizes[j].length()).max(0.06);
                // A lock goes on behind the head only where it would end
                // otherwise.
                if cut_across && !(ends && begins) || !same && !ends {
                    continue;
                }
                let share = if ends && begins { share / 0.6 } else { share };
                if share > best.0 {
                    best = (share, i, j);
                }
            }
            let (share, i, j) = best;
            if share <= 1.0 {
                return;
            }
            self.join(i, j, zones);
        }
    }

    /// Joins each lock that stops in the middle of the hair with the one it
    /// goes on in, whatever is drawn between them.
    fn carry_on(&mut self, zones: &mut Grid<u8>) {
        while let Some((i, j)) = self.stops_short() {
            self.join(i, j, zones);
        }
    }

    /// A lock that stops in the middle of the hair, and the one it goes on in.
    fn stops_short(&self) -> Option<(usize, usize)> {
        let sizes = self.extents();
        let end = |size: &Extent| size.far - (STUMP * size.length()).max(0.08);
        let ends: Vec<_> = sizes.iter().map(end).collect();
        // How much hair runs on from the end of each lock into each other one.
        let mut runs = vec![BTreeMap::<usize, f64>::new(); sizes.len()];
        for (cells, step) in seams(&self.labels) {
            let ways = cells.map(|at| self.down[at].dot(step));
            // What lies over the end of a lock runs along it.
            if ways[0] * ways[1] <= 0.0 {
                continue;
            }
            let [a, b] = cells.map(|at| self.labels[at] as usize);
            let (from, to, at) = if ways[0] > 0.0 {
                (a, b, cells[0])
            } else {
                (b, a, cells[1])
            };
            if self.far[at] > ends[from] {
                *runs[from].entry(to).or_default() += ways[0].abs().min(ways[1].abs());
            }
        }
        let windows = self.windows();
        let mut best = (ON, None);
        for (name, runs) in runs.iter().enumerate() {
            let most = runs.iter().max_by(|a, b| a.1.total_cmp(b.1));
            let Some((&to, &most)) = most else { continue };
            let Some(window) = windows[name - 1] else {
                continue;
            };
            let deep = depth(window, |at| self.labels[at] as usize == name);
            let far = self.far.crop(window);
            let deep = deep.data().iter().zip(far.data());
            let deep = deep
                .filter(|(_, far)| **far > ends[name])
                .map(|(deep, _)| *deep);
            let width = 2.0 * deep.fold(0.0, f64::max);
            let share = most / width.min(sizes[to].width()).max(4.0);
            if runs.values().sum::<f64>() > BLUNT * width.max(4.0) && share > best.0 {
                best = (share, Some((name, to)));
            }
        }
        best.1
    }

    /// Joins locks that were parted within one that a picture has whole.
    /// `given` has the lock of the picture that lies all around each place.
    fn mend(&mut self, given: &Grid<u32>, zones: &mut Grid<u8>) {
        while let Some((i, j)) = self.torn(given) {
            self.join(i, j, zones);
        }
    }

    /// Two locks that are both mainly the same one in the picture, where most
    /// of their border lies within that.
    fn torn(&self, given: &Grid<u32>) -> Option<(usize, usize)> {
        let mut areas = vec![BTreeMap::<u32, u32>::new(); self.zones.len() + 1];
        for (&name, &on) in self.labels.data().iter().zip(given.data()) {
            if on > 0 && on != SEVERAL {
                *areas[name as usize].entry(on).or_default() += 1;
            }
        }
        let mainly = |name: u32| {
            let most = areas[name as usize].iter().max_by_key(|(_, area)| **area);
            most.map(|(&on, _)| on)
        };
        // How long each border is, and how much of it lies within one lock.
        let mut borders = BTreeMap::<(u32, u32), [u32; 2]>::new();
        for (cells, _) in seams(&self.labels) {
            let [a, b] = cells.map(|at| self.labels[at]);
            let [on, to] = cells.map(|at| given[at]);
            if on > 0 && to > 0 {
                let [all, within] = borders.entry((a.min(b), a.max(b))).or_default();
                *all += 1;
                *within += u32::from(on == to && on != SEVERAL);
            }
        }
        let torn = borders.into_iter().filter(|((i, j), [all, within])| {
            2 * within > *all && f64::from(*within) > SEAM * FACE && mainly(*i) == mainly(*j)
        });
        let ((i, j), _) = torn.max_by_key(|(_, [_, within])| *within)?;
        Some((i as usize, j as usize))
    }

    fn join(&mut self, i: usize, j: usize, zones: &mut Grid<u8>) {
        let [own, other] = [i, j].map(|name| self.zones[name - 1]);
        if own != other {
            let (mut sum, mut weight) = (0.0, 0.0);
            for (&name, &vote) in self.labels.data().iter().zip(self.votes.data()) {
                let (first, second) = (name as usize == i, name as usize == j);
                sum += if first || second { vote } else { 0.0 };
                weight += if second { vote.abs() } else { 0.0 };
            }
            let mut zone = if sum >= 0.0 { OVER } else { BEHIND };
            if weight < 0.1 * FACE {
                zone = own;
                zones.zip_apply(&self.labels, |held, &name| {
                    if name as usize == j {
                        *held = zone;
                    }
                });
            }
            self.zones[i - 1] = zone;
        }
        for name in self.labels.data_mut() {
            if *name as usize == j {
                *name = i as u32;
            }
        }
        self.renumber();
    }

    /// A thin strand goes with the lock it grows from, not with the one its
    /// end touches, and with the side it has no line to.
    /// `bare` is what shows of skin and clothes.
    fn move_stubs(&mut self, bare: Option<&Mask>) {
        let shape = self.labels.shape();
        let mut out = self.labels.clone();
        for (i, window) in self.windows().into_iter().enumerate() {
            let Some(window) = window else { continue };
            let name = i as u32 + 1;
            let window = window.grown(2, shape);
            let (labels, far, ink) = (
                self.labels.crop(window),
                self.far.crop(window),
                self.ink.crop(window),
            );
            let own = labels.map(|&held| held == name);
            let body = opened(&own, (0.025 * FACE).round() as usize);
            if !body.any() {
                continue;
            }
            let most = far.select(&own).into_iter().fold(0.0, f64::max);
            let thin = label(&own.and_not(&body), true);
            let bodies = label(&body, true).map;
            for (k, bit) in thin.windows().into_iter().enumerate() {
                let bit = bit.grown(1, labels.shape());
                let (labels, far, ink) = (labels.crop(bit), far.crop(bit), ink.crop(bit));
                let strand = thin.map.crop(bit).map(|&held| held as usize == k + 1);
                let ring = grown(&strand, 1).and_not(&strand);
                let held = ring.zip(&labels, |&ring, &held| ring && held == name);
                let others = ring.zip(&labels, |&ring, &held| ring && held > 0 && held != name);
                if strand.count() < 6 || others.count() < 2 || !held.any() {
                    continue;
                }
                let (to, touching) = commonest(&labels.select(&others));
                // The inked rim of an ear or a sleeve belongs to the hair
                // along it.
                let along = bare.is_some_and(|bare| {
                    let bare = bare.crop(window).crop(bit).and(&ring).count();
                    let least = 0.3 * ring.count() as f64;
                    let beside = bare.min(touching) as f64;
                    beside >= least && 2 * held.count() < touching
                });
                let beside = others.zip(&labels, |&other, &held| other && held == to);
                let within = strand.zip(&ink, |&on, &ink| if on { ink } else { 0.0 });
                let within = filter::maximum(&within, (3, 3));
                let line = |side: &Mask| {
                    mean(ink.zip(&within, |&a, &b| a.max(b)).select(side).into_iter())
                };
                let own_far = far.select(&strand);
                let (low, high) = range(&own_far);
                let (first, last) = bodies
                    .crop(bit)
                    .select(&held)
                    .into_iter()
                    .filter(|&body| body > 0)
                    .fold((u32::MAX, 0), |(low, high), body| {
                        (low.min(body), high.max(body))
                    });
                // What joins two parts of a lock is no stub.
                let hangs = first >= last;
                let grows_from = hangs
                    && self.zones[to as usize - 1] == self.zones[i]
                    && mean(far.select(&beside).into_iter())
                        < mean(far.select(&held).into_iter()) - 0.05
                    && high - low > 0.05
                    && line(&beside) < 0.35;
                let parted = hangs
                    && line(&held) > line(&beside) + 0.12
                    && touching as f64 >= 0.25 * held.count() as f64
                    && high < most - 0.03;
                let bump = (strand.count() as f64) < BUMP * FACE * FACE
                    && others.count() as f64 > 1.2 * held.count() as f64
                    && high < most - 0.04;
                if grows_from || parted || along || bump {
                    for (y, x) in strand.points() {
                        out[(window.y0 + bit.y0 + y, window.x0 + bit.x0 + x)] = to;
                    }
                }
            }
        }
        self.labels = out;
    }

    /// A strand that touches the end of a lock but comes down from another
    /// goes with the one it comes from.
    fn rehome(&mut self, from: &[usize]) {
        let (h, w) = self.labels.shape();
        let labels = self.labels.data();
        let mut order: Vec<usize> = (0..labels.len()).collect();
        let far = self.far.data();
        order.retain(|&at| labels[at] > 0 && far[at].is_finite());
        order.sort_by(|&a, &b| far[a].total_cmp(&far[b]));
        // The other lock each pixel's way down from the skull ran through
        // before it crossed over along the hair.
        let mut upper = Grid::new(h, w, 0_u32);
        for at in order {
            let before = from[at];
            if before == NONE || labels[before] == 0 {
                continue;
            }
            upper.data_mut()[at] = if labels[before] == labels[at] {
                upper.data()[before]
            } else {
                let mut back = before;
                for _ in 0..6 {
                    match from[back] {
                        next if next != NONE && labels[next] == labels[before] => back = next,
                        _ => break,
                    }
                }
                let place = |at: usize| dvec2((at % w) as f64, (at / w) as f64);
                let step = place(at) - place(back);
                if step.dot(self.down.data()[at]) > 0.85 * step.length() {
                    labels[before]
                } else {
                    0
                }
            };
        }
        let sizes = self.extents();
        let mut out = self.labels.clone();
        for name in 1..=self.zones.len() {
            let strands = label(&upper.map(|&held| held as usize == name), true);
            for (k, window) in strands.windows().into_iter().enumerate() {
                let strand = strands.map.crop(window).map(|&held| held as usize == k + 1);
                let (own, _) = commonest(&self.labels.crop(window).select(&strand));
                let (low, high) = range(&self.far.crop(window).select(&strand));
                let area = strand.count() as f64;
                if self.zones[own as usize - 1] == self.zones[name - 1]
                    && area > 12.0
                    && area < 0.3 * sizes[own as usize].area
                    && high - low > 0.04
                {
                    for (y, x) in strand.points() {
                        out[(window.y0 + y, window.x0 + x)] = name as u32;
                    }
                }
            }
        }
        self.labels = out;
    }

    /// The neighbour of `region` with the weakest line towards it.
    fn mildest(
        &self,
        labels: &Grid<u32>,
        ink: &Grid<f64>,
        ring: &Mask,
        dear: impl Fn(u32) -> f64,
    ) -> Option<u32> {
        let mut sides = BTreeMap::<u32, (f64, f64)>::new();
        for (at, _) in ring.data().iter().enumerate().filter(|(_, on)| **on) {
            let side = sides.entry(labels.data()[at]).or_default();
            side.0 += ink.data()[at];
            side.1 += 1.0;
        }
        let around = ring.count() as f64;
        let price = |(&name, &(ink, count)): (&u32, &(f64, f64))| {
            let price = ink / count + 0.05 + dear(name);
            (
                price / (0.3 + count / (0.5 * around).max(6.0)).min(1.0),
                name,
            )
        };
        let best = sides.iter().map(price);
        best.min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, name)| name)
    }

    /// Strands that lie side by side with no more than a thin bridge between
    /// them are locks of their own.
    fn part_beside(&mut self) {
        for (i, window) in self.windows().into_iter().enumerate() {
            let Some(window) = window else { continue };
            let own = self.labels.crop(window).map(|&held| held as usize == i + 1);
            let bits = label(&opened(&own, BRIDGE), true);
            if bits.count < 2 {
                continue;
            }
            let areas = bits.areas();
            let main = crate::ops::math::argmax(&areas);
            let sizes = extents(&bits.map, &self.far.crop(window), bits.count);
            let rest = &sizes[main + 1];
            let mut names = vec![0; bits.count + 1];
            names[main + 1] = i as u32 + 1;
            for (k, &area) in areas.iter().enumerate() {
                let size = &sizes[k + 1];
                let beside = rest.far.min(size.far) - rest.near.max(size.near);
                if k != main
                    && area as f64 > 2.0 * AREA * FACE * FACE
                    && size.length() > 1.5 * LENGTH
                    && beside > 0.5 * rest.length().min(size.length())
                {
                    self.zones.push(self.zones[i]);
                    names[k + 1] = self.zones.len() as u32;
                }
            }
            // What is left goes with the strand it hangs together with.
            let mut held = bits.map.map(|&bit| names[bit as usize]);
            flood(&own, &mut held);
            for (y, x) in own.points() {
                if held[(y, x)] > 0 {
                    self.labels[(window.y0 + y, window.x0 + x)] = held[(y, x)];
                }
            }
        }
    }

    /// A lock comes down from one place. What hangs on to it by no more than
    /// a thin bridge and comes down out of another one belongs to that.
    fn give_back(&mut self, zones: &mut Grid<u8>) {
        let shape = self.labels.shape();
        let mut out = self.labels.clone();
        for (i, window) in self.windows().into_iter().enumerate() {
            let Some(window) = window else { continue };
            let window = window.grown(1, shape);
            let here = |(y, x): (usize, usize)| (window.y0 + y, window.x0 + x);
            let labels = self.labels.crop(window);
            let own = labels.map(|&held| held as usize == i + 1);
            let bits = label(&opened(&own, BRIDGE), true);
            if bits.count < 2 {
                continue;
            }
            let (areas, all) = (bits.areas(), own.count() as f64);
            let main = crate::ops::math::argmax(&areas);
            let sizes = extents(&bits.map, &self.far.crop(window), bits.count);
            let mut parts = bits.map;
            flood(&own, &mut parts);
            let windows = windows(&parts, bits.count);
            for (k, part) in windows.into_iter().enumerate() {
                let size = &sizes[k + 1];
                let Some(part) = part.filter(|_| k != main && size.area < 0.3 * all) else {
                    continue;
                };
                let begins = size.near + (0.15 * size.length()).max(0.06);
                let mut flows = BTreeMap::<u32, f64>::new();
                // What runs into it from the side too, and from its own lock.
                let mut inflows = BTreeMap::<u32, f64>::new();
                let mut own_inflow = 0.0;
                let mut behind = false;
                let within = |at: (usize, usize)| parts[at] as usize == k + 1;
                let rows = part.y0..part.y1;
                let cells = rows.flat_map(|y| (part.x0..part.x1).map(move |x| (y, x)));
                let cells: Vec<_> = cells.filter(|&at| within(at)).collect();
                for &(y, x) in &cells {
                    let at = here((y, x));
                    behind |= self.votes[at] < 0.0;
                    let sides = [
                        ((y.wrapping_sub(1), x), DVec2::Y),
                        ((y + 1, x), -DVec2::Y),
                        ((y, x.wrapping_sub(1)), DVec2::X),
                        ((y, x + 1), -DVec2::X),
                    ];
                    for (side, way) in sides {
                        if side.0 >= own.h() || side.1 >= own.w() {
                            continue;
                        }
                        let (from, name) = (here(side), labels[side]);
                        let flow = 0.5 * way.dot(self.down[at] + self.down[from]);
                        if name as usize == i + 1 {
                            if !within(side) {
                                own_inflow += flow.max(0.0);
                            }
                        } else if name > 0 {
                            *inflows.entry(name).or_default() += flow.max(0.0);
                            if self.far[at] <= begins {
                                *flows.entry(name).or_default() += flow;
                            }
                        }
                    }
                }
                let most = flows.into_iter().max_by(|a, b| a.1.total_cmp(&b.1));
                let Some((to, flow)) = most else { continue };
                let zone = self.zones[to as usize - 1];
                let enough = THROUGH * size.width();
                let beside = flow > 0.0 && inflows[&to] > own_inflow.max(enough);
                if flow < enough && !beside || behind && zone == OVER {
                    continue;
                }
                for at in cells {
                    out[here(at)] = to;
                    zones[here(at)] = zone;
                }
            }
        }
        self.labels = out;
    }

    /// A lock is one piece. Bits cut off from the rest of it go to a
    /// neighbour.
    fn make_whole(&mut self) {
        let shape = self.labels.shape();
        let mut out = self.labels.clone();
        for (i, window) in self.windows().into_iter().enumerate() {
            let Some(window) = window else { continue };
            let window = window.grown(1, shape);
            let labels = self.labels.crop(window);
            let bits = label(&labels.map(|&held| held as usize == i + 1), true);
            if bits.count < 2 {
                continue;
            }
            let ink = self.ink.crop(window);
            let areas = bits.areas();
            let all: usize = areas.iter().sum();
            let main = crate::ops::math::argmax(&areas);
            for (k, &area) in areas.iter().enumerate() {
                if k == main || area as f64 > 0.3 * all as f64 {
                    continue;
                }
                let bit = bits.mask(k + 1);
                let ring = grown(&bit, 1).and_not(&bit);
                let ring = ring.zip(&labels, |&ring, &held| ring && held > 0);
                let dear = |name: u32| {
                    let other = self.zones[name as usize - 1] != self.zones[i];
                    if other { 0.3 } else { 0.0 }
                };
                if let Some(to) = self.mildest(&labels, &ink, &ring, dear) {
                    for (y, x) in bit.points() {
                        out[(window.y0 + y, window.x0 + x)] = to;
                    }
                }
            }
        }
        self.labels = out;
    }

    /// Moves the borders onto the lines drawn near them. Hair cut off along a
    /// jaw stays with what hangs behind it.
    fn onto_lines(&mut self, zones: &mut Grid<u8>) {
        let held = |at| self.votes[at] < 0.0;
        let (names, windows) = (self.labels.clone(), self.windows());
        let taken = borders::onto_lines(&names, &windows, self.ink, CORE * FACE, held);
        let of = zones.clone();
        self.labels = taken.map(|&from| names.data()[from]);
        *zones = taken.map(|&from| of.data()[from]);
    }

    /// Hair seen past the neck and a strand that lies before it are two locks,
    /// unless the one runs on into the other.
    fn part_behind(&mut self, zones: &Grid<u8>, body: &Mask) {
        let least = 0.5 * AREA * FACE * FACE;
        let past = |at: (usize, usize)| zones[at] == BEHIND && !body[at];
        for (i, window) in self.windows().into_iter().enumerate() {
            let Some(window) = window else { continue };
            let here = |(y, x): (usize, usize)| (window.y0 + y, window.x0 + x);
            let own = |at| self.labels[at] as usize == i + 1;
            let of = |back: bool| {
                Mask::from_fn(window.h(), window.w(), |y, x| {
                    let at = here((y, x));
                    own(at) && past(at) == back
                })
            };
            let (mut back, mut front) = (of(true), of(false));
            // Where the hair laps over the outline of the clothes it is no
            // strand on them.
            let thin = front.and_not(&grown(&opened(&front, RIM), 1));
            let rims = label(&thin, true);
            let beside = rims.counts(&grown(&back, 1));
            let areas = rims.areas();
            let rim = rims.mask_where(|i| 3 * beside[i - 1] > areas[i - 1]);
            back = back.or(&rim);
            front = front.and_not(&rim);
            if (back.count() as f64) < least || front.count() < 12 {
                continue;
            }
            let (mut through, mut onto, mut border) = (0.0, 0.0, 0_u32);
            for (dy, dx) in [(0, 1), (1, 0)] {
                for y in 0..window.h() - dy {
                    for x in 0..window.w() - dx {
                        let (a, b) = ((y, x), (y + dy, x + dx));
                        if back[a] && front[b] || front[a] && back[b] {
                            let way = self.down[here(a)] + self.down[here(b)];
                            let way = 0.5 * way.dot(dvec2(dx as f64, dy as f64));
                            through += way.abs();
                            onto += if back[a] { way } else { -way }.max(0.0);
                            border += 1;
                        }
                    }
                }
            }
            let (low, high) = range(&self.far.crop(window).select(&back));
            let width = back.count() as f64 / ((high - low) * FACE).max(4.0);
            if through >= RUNS_ON * f64::from(border) || onto >= WHOLE * width {
                continue;
            }
            self.zones.push(BEHIND);
            let name = self.zones.len() as u32;
            for at in back.points() {
                self.labels[here(at)] = name;
            }
        }
        self.renumber();
    }

    /// Which locks behind the head lie between other hair, the head and the
    /// clothes, with next to nothing of an outline. Hair that lies on the
    /// clothes hangs clear of all three.
    fn still(&self, solid: &Mask, head: &Mask, body: &Mask) -> Vec<bool> {
        let bare = grown(&solid.or(head).or(body).not(), 1);
        let count = self.zones.len() + 1;
        let (mut open, mut on, mut all) = (vec![0; count], vec![0; count], vec![0; count]);
        for (at, &name) in self.labels.data().iter().enumerate() {
            open[name as usize] += usize::from(bare.data()[at]);
            on[name as usize] += usize::from(body.data()[at]);
            all[name as usize] += 1;
        }
        let still = |(i, &zone): (usize, &u8)| {
            let name = i + 1;
            zone == BEHIND && (open[name] as f64) < OPEN * FACE && 2 * on[name] < all[name]
        };
        self.zones.iter().enumerate().map(still).collect()
    }

    /// What is too small or short to be worth moving joins a neighbour.
    fn tidy(&mut self) {
        let least = AREA * FACE * FACE;
        'again: loop {
            let sizes = self.extents();
            let mut small: Vec<usize> = (1..sizes.len())
                .filter(|&i| {
                    let size = &sizes[i];
                    let short = size.length() < 0.75 * LENGTH;
                    size.area > 0.0 && (size.area < 0.6 * least || short)
                })
                .collect();
            small.sort_by(|&a, &b| sizes[a].area.total_cmp(&sizes[b].area));
            let windows = self.windows();
            for i in small {
                let Some(window) = windows[i - 1] else {
                    continue;
                };
                let window = window.grown(2, self.labels.shape());
                let labels = self.labels.crop(window);
                let own = labels.map(|&held| held as usize == i);
                let ring = grown(&own, 1).and_not(&own);
                let ring = ring.zip(&labels, |&ring, &held| ring && held > 0);
                let zone = self.zones[i - 1];
                let same = |name: u32| self.zones[name as usize - 1] == zone;
                let kin = ring.zip(&labels, |&ring, &held| ring && same(held));
                let price = |name: u32| {
                    if kin.any() && !same(name) {
                        f64::INFINITY
                    } else {
                        0.0
                    }
                };
                let to = self.mildest(&labels, &self.ink.crop(window), &ring, price);
                if to.is_none() && sizes[i].area >= 0.25 * least {
                    continue;
                }
                for name in self.labels.data_mut() {
                    if *name as usize == i {
                        *name = to.unwrap_or(0);
                    }
                }
                self.renumber();
                continue 'again;
            }
            return;
        }
    }

    /// Hair by the hairline: bare skin comes right below it, and it is on no
    /// strand's way down from the cap.
    fn scalp(&self, cap: &Mask, strokes: &Strokes, roll: f64) -> Mask {
        let sizes = self.extents();
        let front = |name: u32| name > 0 && self.zones[name as usize - 1] == OVER;
        let on = self.labels.map(|&name| front(name));
        let tip = |at: usize| {
            let (name, far) = (self.labels.data()[at], self.far.data()[at]);
            let end = sizes[name as usize].far;
            (end > SCALP + 0.04 && far > end - 0.02).then_some(-far * FACE)
        };
        let (to_tip, _) = distance(&on, cost(strokes), tip);
        let down = dvec2(-roll.sin(), roll.cos());
        let near = Mask::from_fn(on.h(), on.w(), |y, x| {
            let at = (y, x);
            on[at]
                && self.far[at] < 0.3
                && self.far[at] + to_tip[at] / FACE > 0.05
                && drop(&on, cap, at, down).is_some_and(|most| (most as f64) < SCALP * FACE)
        });
        let found = label(&morph::open(&near, &morph::square(3), 2), true);
        let (areas, held) = (found.areas(), found.counts(&grown(cap, 1)));
        found.mask_where(|i| held[i - 1] > 0 && areas[i - 1] as f64 > 0.004 * FACE * FACE)
    }
}

/// How much hair there is straight down through `at` between the cap and the
/// bare skin below, in pixels, if both are there.
fn drop(on: &Mask, cap: &Mask, at: (usize, usize), down: DVec2) -> Option<usize> {
    let most = (0.4 * FACE) as usize;
    let mut total = 0;
    for sign in [1.0, -1.0] {
        let mut count = 0;
        while count < most {
            count += 1;
            let p = dvec2(at.1 as f64, at.0 as f64) + sign * count as f64 * down + 0.5;
            let inside = p.x >= 0.0 && p.y >= 0.0 && p.x < on.w() as f64 && p.y < on.h() as f64;
            if !inside {
                break;
            }
            let cell = (p.y as usize, p.x as usize);
            if sign < 0.0 && cap[cell] {
                break;
            }
            if !on[cell] {
                if sign < 0.0 {
                    return None;
                }
                break;
            }
        }
        total += count;
    }
    Some(total)
}

/// Hands the names in `held` on through the rest of `own`.
fn flood(own: &Mask, held: &mut Grid<u32>) {
    let mut open: Vec<_> = held.map(|&name| name > 0).points();
    let mut next = 0;
    while let Some(&(y, x)) = open.get(next) {
        next += 1;
        for at in [
            (y.wrapping_sub(1), x),
            (y + 1, x),
            (y, x.wrapping_sub(1)),
            (y, x + 1),
        ] {
            if at.0 < own.h() && at.1 < own.w() && own[at] && held[at] == 0 {
                held[at] = held[(y, x)];
                open.push(at);
            }
        }
    }
}

fn mean(values: impl ExactSizeIterator<Item = f64>) -> f64 {
    let count = values.len().max(1) as f64;
    values.sum::<f64>() / count
}

fn range(values: &[f64]) -> (f64, f64) {
    values
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), &v| {
            (low.min(v), high.max(v))
        })
}

/// The value found most often, the smallest of equals, and how often.
pub fn commonest<T: Ord + Copy + Default>(values: &[T]) -> (T, usize) {
    let mut counts = BTreeMap::new();
    for &value in values {
        *counts.entry(value).or_insert(0) += 1;
    }
    let most = counts.values().copied().max().unwrap_or(0);
    let found = counts.into_iter().find(|&(_, count)| count == most);
    found.unwrap_or_default()
}

impl Split {
    /// Where each lock is, from the first on.
    pub fn windows(&self) -> Vec<Option<Window>> {
        windows(&self.labels, self.count)
    }

    /// `cover` is what a layer that may lie over the head has under it.
    pub fn of(
        sheet: &Sheet,
        strokes: &Strokes,
        head: &Head,
        front: bool,
        cover: Option<&Cover>,
        given: Option<&Grid<u32>>,
    ) -> Self {
        let places = head.places(sheet);
        let solid = sheet.solid();
        let cap = places.zip(&solid, |&place, &on| on && head.holds(place, front));
        let (mut far, from) = reach(sheet, strokes, &cap);
        let mut zones = cover.map_or_else(
            || Zones::all_over(&solid),
            |cover| Zones::read(sheet, strokes, &places, cover),
        );
        zones.map.zip_apply(&cap, |zone, &cap| {
            if cap {
                *zone = OVER;
            }
        });
        let (h, w) = solid.shape();
        let mut labels = Grid::new(h, w, 0_u32);
        let mut of_zone = Vec::new();
        for zone in [OVER, BEHIND] {
            let free = Mask::from_fn(h, w, |y, x| {
                let at = (y, x);
                solid[at] && !cap[at] && zones.map[at] == zone && far[at].is_finite()
            });
            if !free.any() {
                continue;
            }
            if zone == BEHIND {
                rooted(&free, strokes, &places, &mut far);
            }
            let own = far.zip(&free, |&far, &free| if free { far } else { f64::INFINITY });
            let down = downward(&strokes.flow, &own, &zones.map);
            let found = locks_of_zone(&free, &far, &down, strokes);
            let base = of_zone.len() as u32;
            let count = found.data().iter().copied().max().unwrap_or(0);
            of_zone.resize((base + count) as usize, zone);
            labels.zip_apply(&found, |name, &found| {
                if found > 0 {
                    *name = base + found;
                }
            });
        }
        let down = downward(&strokes.flow, &far, &zones.map);
        let votes = std::mem::take(&mut zones.votes);
        let mut locks = Locks {
            labels,
            zones: of_zone,
            far: &far,
            ink: &strokes.ink,
            down: &down,
            votes: &votes,
        };
        locks.renumber();
        locks.fuse(&mut zones.map, false);
        let bare = cover.map(|cover| {
            let skin = cover.skin.zip(&cover.neck, |&a, &b| a.max(b));
            let any = skin.zip(&cover.body, |&a, &b| a.max(b) > 0.5);
            any.and_not(&solid)
        });
        locks.move_stubs(bare.as_ref());
        locks.rehome(&from);
        locks.part_beside();
        locks.make_whole();
        locks.fuse(&mut zones.map, true);
        if let Some(cover) = cover {
            locks.part_behind(&zones.map, &cover.body.map(|&a| a > 0.5));
        }
        locks.tidy();
        locks.move_stubs(bare.as_ref());
        locks.make_whole();
        locks.onto_lines(&mut zones.map);
        locks.make_whole();
        locks.give_back(&mut zones.map);
        if let Some(given) = given {
            locks.mend(given, &mut zones.map);
        }
        locks.carry_on(&mut zones.map);
        let mut cap = cap;
        if front {
            locks.settle(&mut cap, strokes, head.roll.angle);
        }
        zones.under = zones.under.and_not(&cap);
        zones.taper(&places, &strokes.ink);
        let still = cover.map_or_else(
            || vec![false; locks.zones.len()],
            |cover| {
                let any = cover.skin.zip(&cover.neck, |&a, &b| a.max(b) > 0.5);
                locks.still(&solid, &any, &cover.body.map(|&a| a > 0.5))
            },
        );
        let (labels, count) = (locks.labels, locks.zones.len());
        zones.votes = votes;
        Self {
            cap,
            labels,
            count,
            still,
            zones,
            far,
            from,
            down,
        }
    }
}

impl Locks<'_> {
    /// Leaves with the cap what hardly comes out from under it.
    fn settle(&mut self, cap: &mut Mask, strokes: &Strokes, roll: f64) {
        let hairline = self.scalp(cap, strokes, roll);
        *cap = cap.or(&hairline);
        self.labels.fill_where(&hairline, 0);
        // What the hairline cut off from a lock is a lock of its own, or a
        // scrap.
        for (i, window) in self.windows().into_iter().enumerate() {
            let Some(window) = window else { continue };
            let bits = label(
                &self.labels.crop(window).map(|&n| n as usize == i + 1),
                true,
            );
            if bits.count < 2 {
                continue;
            }
            let areas = bits.areas();
            let all: usize = areas.iter().sum();
            let main = crate::ops::math::argmax(&areas);
            let touched = bits.counts(&grown(&cap.crop(window), 1));
            let sizes = extents(&bits.map, &self.far.crop(window), bits.count);
            for (k, &area) in areas.iter().enumerate() {
                let (area, size) = (area as f64, &sizes[k + 1]);
                if k == main {
                    continue;
                }
                let own = area >= 0.4 * AREA * FACE * FACE && size.length() >= LENGTH;
                if !own && area >= 0.3 * all as f64 {
                    continue;
                }
                if own {
                    self.zones.push(self.zones[i]);
                }
                let name = if own { self.zones.len() as u32 } else { 0 };
                for (y, x) in bits.mask(k + 1).points() {
                    let at = (window.y0 + y, window.x0 + x);
                    self.labels[at] = name;
                    cap[at] |= !own && touched[k] > 0;
                }
            }
        }
        let sizes = self.extents();
        let tiny = |i: usize| {
            let size = &sizes[i];
            let length = size.far - size.near.min(0.05);
            let width = size.area / (FACE * FACE) / size.length().max(0.05);
            size.area > 0.0
                && self.zones[i - 1] == OVER
                && size.near < 0.06
                && (size.area < 0.5 * AREA * FACE * FACE
                    || length < 0.17
                    || length < 0.34 && width > 1.1 * length)
        };
        let tiny: Vec<bool> = (0..sizes.len()).map(|i| i > 0 && tiny(i)).collect();
        for (name, cap) in self.labels.data_mut().iter_mut().zip(cap.data_mut()) {
            if tiny[*name as usize] {
                *name = 0;
                *cap = true;
            }
        }
        self.renumber();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many locks are left of those in `labels`, on hair that runs `down`,
    /// once they are joined by the picture `given`, or else where they stop.
    fn left(
        labels: Grid<u32>,
        down: impl Fn(usize, usize) -> DVec2,
        given: Option<&Grid<u32>>,
    ) -> usize {
        let (h, w) = labels.shape();
        let count = labels.data().iter().copied().max().unwrap() as usize;
        let mut zones = Grid::new(h, w, OVER);
        let mut locks = Locks {
            labels,
            zones: vec![OVER; count],
            far: &Grid::from_fn(h, w, |y, _| y as f64 / FACE),
            ink: &Grid::new(h, w, 0.0),
            down: &Grid::from_fn(h, w, down),
            votes: &Grid::new(h, w, 1.0),
        };
        match given {
            Some(given) => locks.mend(given, &mut zones),
            None => locks.carry_on(&mut zones),
        }
        locks.zones.len()
    }

    #[test]
    fn a_lock_that_stops_in_the_middle_of_the_hair_goes_on_in_the_next() {
        let strand = |y: usize, x: usize| match x {
            40..60 => 1 + u32::from(y >= 90),
            _ => 0,
        };
        let labels = Grid::from_fn(180, 100, strand);
        assert_eq!(left(labels, |_, _| DVec2::Y, None), 1);
        // Two that end where they meet do not go on in each other.
        let down = |y, _| if y < 90 { DVec2::Y } else { DVec2::NEG_Y };
        assert_eq!(left(Grid::from_fn(180, 100, strand), down, None), 2);
        // One that goes under another does not end there.
        let over = |y: usize| (90..110).contains(&y);
        let labels = Grid::from_fn(180, 100, |y, x| if over(y) { 2 } else { strand(y, x) });
        let down = |y, _| if over(y) { DVec2::X } else { DVec2::Y };
        assert_eq!(left(labels, down, None), 2);
        // Nor does one that runs out into a tip beside another.
        let labels = Grid::from_fn(180, 100, |y, x| match x {
            60..80 => 2,
            40..60 if y < 90 && 60 - x <= (90 - y) / 2 => 1,
            _ => 0,
        });
        assert_eq!(left(labels, |_, _| DVec2::Y, None), 2);
    }

    #[test]
    fn a_picture_joins_only_what_was_parted_within_one_lock() {
        let mended = |given: &dyn Fn(usize, usize) -> u32| {
            let labels = Grid::from_fn(100, 120, |_, x| x as u32 / 40 + 1);
            let given = Grid::from_fn(100, 120, given);
            left(labels, |_, _| DVec2::Y, Some(&given))
        };
        assert_eq!(mended(&|_, _| 0), 3);
        assert_eq!(mended(&|_, _| 7), 1);
        assert_eq!(mended(&|_, x| if x < 75 { 7 } else { 8 }), 2);
        // The middle one reaches into the lock on its left, but is mainly the
        // one on its right.
        assert_eq!(mended(&|_, x| if x < 50 { 7 } else { 8 }), 2);
        // Another one runs down between them, that far.
        let down = |far: usize| {
            mended(&|y, x| {
                let near = x % 40 < 5 || x % 40 > 34;
                if near && y < far { SEVERAL } else { 7 }
            })
        };
        assert_eq!([down(40), down(60)], [1, 3]);
    }
}
