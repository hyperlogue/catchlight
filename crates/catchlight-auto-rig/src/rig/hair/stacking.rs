//! The line each lock hangs along, and which lock lies on which.

use std::collections::BTreeMap;

use glam::{DVec2, dvec2};

use super::draft::End;
use super::paths::{NONE, way};
use super::sheet::{FACE, Sheet, Strokes};
use super::split::{Split, commonest};
use super::zones::BEHIND;
use super::{far_from, line_lengths};
use crate::grid::{Grid, Mask};
use crate::ops::filter::{self, Edge};
use crate::ops::math::{interp, linspace};
use crate::ops::{par, sample};

/// What it says for a lock that its outline goes straight on where the border
/// to another one ends, that its tip ends on that one, and that it is cut off
/// there.
const STRAIGHT: f64 = 2.5;
const TIP: f64 = 2.2;
const CUT: f64 = 2.0;

/// The share of its width by which a lock has to run on from the hair on the
/// skull to be held there.
const RUNS_ON: f64 = 0.5;

/// How a lock hangs.
#[derive(Debug, Clone)]
pub struct Hang {
    /// From where it is held to its end, on the canvas.
    pub guide: Vec<DVec2>,
    /// How much of the guide lies hidden under other hair.
    pub hidden: f64,
    /// Whether it is held behind the head, and whether it ends there, clear
    /// of the clothes.
    pub behind: bool,
    pub ends_behind: bool,
    /// Whether it rests there.
    pub still: bool,
    /// Whether it goes on out of sight behind the clothes.
    pub tucked: bool,
    /// The lock it branches off from.
    pub trunk: Option<u32>,
    /// The lock that holds its end.
    pub caught: Option<u32>,
}

/// The lock that the way down to the upper end of `cells` came through. Close
/// to the skull it has to lie in the same zone.
fn trunk(name: u32, cells: &[usize], near: f64, split: &Split) -> Option<u32> {
    let (far, labels) = (split.far.data(), split.labels.data());
    let zones = split.zones.map.data();
    let start = cells.iter().filter(|&&at| far[at] < near + 0.06);
    let above = start.map(|&start| {
        let up = |&at: &usize| Some(split.from[at]).filter(|&at| at != NONE);
        let mut way = std::iter::successors(Some(start), up);
        let up = way.find(|&at| labels[at] != name);
        up.filter(|&up| labels[up] > 0 && (zones[up] == zones[start] || near > 0.4))
            .map_or(0, |up| labels[up])
    });
    let (most, _) = commonest(&above.collect::<Vec<_>>());
    (most > 0 && !split.still[most as usize - 1]).then_some(most)
}

/// How many pixels wide the hair that runs into `cells` from the skull is.
fn from_skull(cells: &[usize], split: &Split) -> f64 {
    let (h, w) = split.cap.shape();
    let onto = |at: usize| {
        let (y, x) = (at / w, at % w);
        let sides = [
            (y > 0, at.wrapping_sub(w), DVec2::Y),
            (y + 1 < h, at + w, -DVec2::Y),
            (x > 0, at.wrapping_sub(1), DVec2::X),
            (x + 1 < w, at + 1, -DVec2::X),
        ];
        let on = sides
            .into_iter()
            .filter(|side| side.0 && split.cap.data()[side.1]);
        let down = split.down.data()[at];
        on.map(|(.., way)| way.dot(down).max(0.0)).sum::<f64>()
    };
    cells.iter().map(|&at| onto(at)).sum()
}

impl Hang {
    fn read(name: u32, split: &Split, sheet: &Sheet) -> Option<Self> {
        let w = split.labels.w();
        let far = split.far.data();
        let cells: Vec<usize> = (0..far.len())
            .filter(|&at| split.labels.data()[at] == name && far[at].is_finite())
            .collect();
        if cells.len() < 5 {
            return None;
        }
        let place = |at: usize| dvec2((at % w) as f64, (at / w) as f64);
        let near = cells
            .iter()
            .map(|&at| far[at])
            .fold(f64::INFINITY, f64::min);
        let tip = cells
            .iter()
            .copied()
            .reduce(|best, at| if far[at] > far[best] { at } else { best })?;
        let length = far[tip] - near;
        // An edge that runs out behind a cheek takes no lock there.
        let zones = &split.zones;
        let is_behind = |at: usize| zones.map.data()[at] == BEHIND && !zones.tapered.data()[at];
        let share = |cells: &mut dyn Iterator<Item = &usize>| {
            let (mut all, mut behind) = (0.0, 0.0);
            for &at in cells {
                all += 1.0;
                behind += f64::from(u8::from(is_behind(at)));
            }
            behind / f64::max(all, 1.0)
        };
        let below = share(&mut cells.iter()) > 0.5;
        let root = near + 0.3 * length;
        let behind = share(&mut cells.iter().filter(|&&at| far[at] <= root)) > 0.5;
        let width = cells.len() as f64 / (length * FACE).max(4.0);
        let behind = behind && from_skull(&cells, split) < RUNS_ON * width;

        // The middle of each band of equal distance from the skull.
        let bands = ((length / 0.045) as usize).max(4);
        let mut sums = vec![(DVec2::ZERO, 0.0); bands];
        for &at in &cells {
            let band = (far[at] - near) / length.max(1e-9) * bands as f64;
            let band = (band as usize).min(bands - 1);
            sums[band].0 += place(at);
            sums[band].1 += 1.0;
        }
        let shown = sums.into_iter().filter(|(_, count)| *count > 0.0);
        let mut line: Vec<_> = shown.map(|(sum, count)| sum / count).collect();
        line.push(place(tip));
        let top = line[0];
        let still = split.still[name as usize - 1];
        let trunk = trunk(name, &cells, near, split).filter(|_| !still);
        let upper = if trunk.is_some() {
            Vec::new()
        } else if below {
            // It goes on up, under what lies over it.
            let start = cells.iter().filter(|&&at| far[at] < near + 0.08);
            let down: DVec2 = start.map(|&at| split.down.data()[at]).sum();
            let down = down.normalize_or_zero() + dvec2(0.0, 0.6);
            let down = down.normalize_or(DVec2::Y);
            let steps = linspace(0.25, 0.02, 6).into_iter();
            steps.map(|up| top - down * up * FACE).collect()
        } else if near > 0.03 {
            let start = cells.iter().filter(|&&at| far[at] <= near + 0.03);
            let start = start.min_by(|&&a, &&b| {
                let gap = |at| place(at).distance_squared(top);
                gap(a).total_cmp(&gap(b))
            })?;
            let mut way: Vec<_> = way(&split.from, *start).into_iter().map(place).collect();
            way.pop();
            way
        } else {
            Vec::new()
        };
        let hidden = if upper.is_empty() {
            0.0
        } else {
            let covered: Vec<_> = upper.iter().copied().chain([top]).collect();
            line_lengths(&covered).last().copied().unwrap_or(0.0) / FACE
        };
        let guide = smoothed(upper.into_iter().chain(line).collect());
        Some(Self {
            guide: guide
                .into_iter()
                .map(|p| sheet.to_canvas(p + 0.5))
                .collect(),
            hidden,
            behind,
            ends_behind: behind,
            still,
            tucked: false,
            trunk,
            caught: None,
        })
    }
}

/// An even, smooth line through `points`, with their ends.
fn smoothed(mut points: Vec<DVec2>) -> Vec<DVec2> {
    points.dedup_by(|a, b| a.distance(*b) <= 1e-6);
    let along = line_lengths(&points);
    let length = along.last().copied().unwrap_or(0.0);
    let steps = ((length / 3.0) as usize).max(8);
    let at = linspace(0.0, length, steps + 1);
    let sigma = 0.10 * FACE / (length / steps as f64).max(1e-6);
    let pad = steps.min((4.0 * sigma) as usize + 1);
    let axis = |k: usize| {
        let values: Vec<f64> = points.iter().map(|p| p[k]).collect();
        let even: Vec<f64> = at.iter().map(|&s| interp(s, &along, &values)).collect();
        // Mirrored through each end, so that the ends stay where they are.
        let (first, last) = (even[0], even[steps]);
        let before = (1..=pad).rev().map(|i| 2.0 * first - even[i]);
        let after = (1..=pad).map(|i| 2.0 * last - even[steps - i]);
        let wide: Vec<f64> = before.chain(even.iter().copied()).chain(after).collect();
        filter::gaussian_1d(&wide, sigma, Edge::Reflect)[pad..=pad + steps].to_vec()
    };
    let [x, y] = [axis(0), axis(1)];
    x.into_iter().zip(y).map(|(x, y)| dvec2(x, y)).collect()
}

/// Which of two locks goes straight on where the border between them meets
/// open ground: 1 for the first, -1 for the second. The other one has a corner
/// there, for it goes on behind. Of each lock and of the ground this takes the
/// share around each place.
fn goes_straight(borders: [&Mask; 2], [own, other, open]: [&Grid<f64>; 3]) -> f64 {
    let (mut sum, mut count) = (0.0, 0.0);
    let cells = borders
        .into_iter()
        .flat_map(|border| border.data().iter().enumerate());
    for (at, _) in cells.filter(|(_, on)| **on) {
        let (own, other, open) = (own.data()[at], other.data()[at], open.data()[at]);
        if open > 0.12 && own + other + open > 0.9 {
            sum += ((own - other) / open).clamp(-1.0, 1.0);
            count += 1.0;
        }
    }
    sum / f64::max(count, 0.04 * FACE)
}

/// What speaks for the first of two touching locks lying on the second, and
/// how long the border between them is.
fn evidence(split: &Split, light: &Grid<f64>) -> BTreeMap<(u32, u32), (f64, f64)> {
    let windows = split.windows();
    let names: Vec<usize> = (0..windows.len()).collect();
    let found = par::map(&names, |&i| {
        let Some(window) = windows[i] else {
            return Vec::new();
        };
        let name = i as u32 + 1;
        let window = window.grown(7, split.labels.shape());
        let labels = split.labels.crop(window);
        let far = split.far.crop(window);
        let light = light.crop(window);
        let own = labels.map(|&held| held == name);
        let (out, deep) = (far_from(&own), sample::distance(&own));
        let blurred = |of: &Mask| {
            let of = of.map(|&on| f64::from(u8::from(on)));
            filter::gaussian(&of, 4.0)
        };
        let soft = blurred(&own);
        let open = blurred(&labels.map(|&held| held == 0));
        let mut others: Vec<u32> = labels
            .data()
            .iter()
            .zip(out.data())
            .filter(|&(&held, &gap)| held > name && gap > 0.0 && gap < 1.6)
            .map(|(&held, _)| held)
            .collect();
        others.sort_unstable();
        others.dedup();
        let weigh = |other: u32| {
            let theirs = labels.map(|&held| held == other);
            let (gap, inner) = (far_from(&theirs), sample::distance(&theirs));
            let mean = |of: &Mask, near: &Grid<f64>, deep: &Grid<f64>| {
                let (mut sum, mut count) = (0.0, 0.0);
                for (at, _) in of.data().iter().enumerate().filter(|(_, on)| **on) {
                    if near.data()[at] < 6.0 && deep.data()[at] > 1.8 {
                        sum += light.data()[at];
                        count += 1.0;
                    }
                }
                (count >= 8.0).then(|| sum / count)
            };
            let (a, b) = (mean(&own, &gap, &deep)?, mean(&theirs, &out, &inner)?);
            let low = |of: &Mask| far.select(of).into_iter().fold(f64::INFINITY, f64::min);
            let (low, their_low) = (low(&own), low(&theirs));
            let beside = |of: &Mask, gap: &Grid<f64>| {
                Grid::from_fn(of.h(), of.w(), |y, x| of[(y, x)] && gap[(y, x)] < 1.6)
            };
            let (mine, yours) = (beside(&own, &gap), beside(&theirs, &out));
            let border = far.select(&mine);
            let share = |fits: &dyn Fn(f64) -> bool| {
                let count = border.iter().filter(|&&far| fits(far)).count();
                count as f64 / border.len().max(1) as f64
            };
            // Hair that another lock cuts off goes on behind it, and a tip
            // that ends on another lock lies on it.
            let ends = |of: &Mask, touching: &Mask| {
                let end = End::of(of, &far);
                let cells = far.select(touching);
                let last = cells.iter().filter(|&&far| far > end.tip - 0.06).count() as f64;
                if end.blunt && last > 0.5 * end.width {
                    -CUT
                } else {
                    TIP * last / cells.len().max(1) as f64
                }
            };
            // Brighter hair lies in front, and hair that starts beneath
            // another lock comes out from under it.
            let mut for_own = ((a - b) / 6.0).tanh();
            for_own += ends(&own, &mine) - ends(&theirs, &yours);
            for_own += STRAIGHT * goes_straight([&mine, &yours], [&soft, &blurred(&theirs), &open]);
            if their_low > 0.05 {
                for_own += 1.6 * share(&|far| far < their_low + 0.07);
            }
            if low > 0.05 {
                for_own -= 1.6 * share(&|far| far < low + 0.07);
            }
            Some(((name, other), (for_own, border.len() as f64)))
        };
        others.into_iter().filter_map(weigh).collect::<Vec<_>>()
    });
    found.into_iter().flatten().collect()
}

/// The locks from back to front, honouring the strongest evidence first.
fn order(split: &Split, light: &Grid<f64>) -> Vec<u32> {
    let found = evidence(split, light);
    let mut found: Vec<_> = found.into_iter().collect();
    let weight = |&(_, (score, border)): &(_, (f64, f64))| score.abs() * border.sqrt();
    found.sort_by(|a, b| weight(b).total_cmp(&weight(a)));
    let count = split.count;
    let mut over = vec![Vec::new(); count + 1];
    let reaches = |over: &[Vec<usize>], from: usize, to: usize| {
        let (mut seen, mut open) = (vec![false; count + 1], vec![from]);
        while let Some(at) = open.pop() {
            if at == to {
                return true;
            }
            if !std::mem::replace(&mut seen[at], true) {
                open.extend(&over[at]);
            }
        }
        false
    };
    for ((a, b), (score, _)) in found {
        let (low, high) = if score > 0.0 { (b, a) } else { (a, b) };
        let (low, high) = (low as usize, high as usize);
        if !reaches(&over, high, low) {
            over[low].push(high);
        }
    }
    // Without evidence, darker hair and hair that starts lower lies behind.
    let mut prior = vec![(0.0, 0.0, f64::INFINITY); count + 1];
    for (at, &name) in split.labels.data().iter().enumerate() {
        let held = &mut prior[name as usize];
        held.0 += light.data()[at];
        held.1 += 1.0;
        held.2 = held.2.min(split.far.data()[at]);
    }
    let prior = |i: usize| {
        let (light, area, near) = prior[i];
        light / f64::max(area, 1.0) - 30.0 * near
    };
    let mut below = vec![0; count + 1];
    for &high in over.iter().flatten() {
        below[high] += 1;
    }
    let mut out = Vec::with_capacity(count);
    let mut ready: Vec<usize> = (1..=count).filter(|&i| below[i] == 0).collect();
    while !ready.is_empty() {
        let next = (0..ready.len()).min_by(|&a, &b| {
            let key = |k: usize| (prior(ready[k]), ready[k]);
            let ((a, i), (b, j)) = (key(a), key(b));
            a.total_cmp(&b).then(i.cmp(&j))
        });
        let name = ready.swap_remove(next.unwrap_or(0));
        out.push(name as u32);
        for &high in &over[name] {
            below[high] -= 1;
            if below[high] == 0 {
                ready.push(high);
            }
        }
    }
    out
}

/// How each lock hangs, by name, and all of them from back to front.
pub fn read(split: &Split, sheet: &Sheet, strokes: &Strokes) -> (BTreeMap<u32, Hang>, Vec<u32>) {
    let names: Vec<u32> = (1..=split.count as u32).collect();
    let light = strokes.light.map(|&v| f64::from(v));
    let soft = filter::gaussian(&light, 1.0);
    let (hangs, order) = par::join(
        || par::map(&names, |&name| Hang::read(name, split, sheet)),
        || order(split, &soft),
    );
    let hangs = names.into_iter().zip(hangs);
    let mut hangs: BTreeMap<u32, Hang> = hangs
        .filter_map(|(name, hang)| Some((name, hang?)))
        .collect();
    unloop(&mut hangs);
    (hangs, order)
}

/// Ties the end of a lock to the one that covers it, unless that one hangs
/// from it.
pub fn catch(hangs: &mut BTreeMap<u32, Hang>, found: BTreeMap<u32, u32>) {
    for (name, by) in found {
        let mut open = vec![by];
        let mut seen = Vec::new();
        while let Some(at) = open.pop() {
            if !seen.contains(&at) {
                seen.push(at);
                let held = hangs.get(&at).map(|hang| [hang.trunk, hang.caught]);
                open.extend(held.into_iter().flatten().flatten());
            }
        }
        if !seen.contains(&name)
            && hangs.contains_key(&by)
            && let Some(hang) = hangs.get_mut(&name)
        {
            hang.caught = Some(by);
        }
    }
}

/// Lets go of a trunk that hangs from its own branch.
fn unloop(hangs: &mut BTreeMap<u32, Hang>) {
    let names: Vec<_> = hangs.keys().copied().collect();
    for name in names {
        let above = |name: u32| hangs.get(&name).and_then(|hang| hang.trunk);
        let mut way = std::iter::successors(above(name), |&at| above(at));
        let looped = way.by_ref().take(hangs.len()).any(|at| at == name);
        let lost = above(name).is_some_and(|trunk| !hangs.contains_key(&trunk));
        if (looped || lost)
            && let Some(hang) = hangs.get_mut(&name)
        {
            hang.trunk = None;
        }
    }
}
