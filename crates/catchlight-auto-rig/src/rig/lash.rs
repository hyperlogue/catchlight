//! How an eye shuts. The lash it is drawn with goes along, down to a line that
//! is made for it, so that no picture of a shut eye is needed. All of it is in
//! the frame in which the head is upright.

use std::ops::Range;

use glam::{DVec2, dvec2};

use super::expr;
use super::frame::{Eye, Roll, SIDES};
use super::layers::{Layer, Rect, Stack, opacity};
use crate::grid::Grid;
use crate::ops::filter::{Edge, gaussian_1d, grey_closing, grey_closing_1d};
use crate::ops::label::{label, runs};
use crate::ops::math::{argmax, gradient, interp, linspace, median};
use crate::ops::morph::{dilate, disk, open, square};
use crate::ops::sample::nearest;

/// How far down the opening the lids meet in its middle.
const TROUGH: f64 = 0.62;
/// How far the outer and the inner end of a lash go down as the eye shuts, in
/// heights of the opening.
const SINK: [f64; 2] = [0.12, 0.2];
/// The least and the most that the shut line hangs through, in widths of the
/// lash.
const SAG: [f64; 2] = [0.02, 0.12];
/// How much more it does so in its outer half than in its inner one, where it
/// runs out flat.
const FLAT: f64 = 1.2;
/// How thick the lash lies once shut, in its own widths, and how much of the
/// thickness it is drawn with is added to that. Heavy lashes get lighter.
const SHUT_WEIGHT: [f64; 2] = [0.048, 0.45];
/// That thickness from the outer end to the inner one, as shares of the most.
const TAPER: [[f64; 2]; 13] = [
    [0.0, 0.1],
    [0.04, 0.38],
    [0.1, 0.66],
    [0.2, 0.97],
    [0.3, 1.0],
    [0.4, 0.98],
    [0.5, 0.94],
    [0.6, 0.87],
    [0.7, 0.79],
    [0.8, 0.7],
    [0.9, 0.52],
    [0.96, 0.3],
    [1.0, 0.1],
];
/// How far its outer and its inner end go down instead as it shuts in a smile,
/// and how far its middle lies above them then.
const SMILE: [f64; 3] = [0.34, 0.24, 0.27];
/// The same in sadness, and how much farther it hangs through between them.
const DROOP: [f64; 3] = [0.22, 0.13, 0.15];
/// How far the eye is open where the hairs start to fold faster or slower. Shut,
/// nothing is left of them.
pub const FOLDS: [f64; 4] = [0.0, 0.3, 0.6, 1.0];
/// Spikes narrower than this share of the lash stand off its stroke.
const SPIKE: f64 = 0.09;
/// Over how much of the lash the upper edge of the stroke is evened out.
const EVEN: f64 = 0.015;
/// How long a hair is at least and at most, in widths of the lash.
const HAIR: [f64; 2] = [0.025, 0.25];

/// Puts the two halves of each lash back into one picture. They were cut apart
/// across the wing at the outer corner, and a cut there shows.
pub fn joined(mut stack: Stack) -> Stack {
    for side in SIDES {
        let find = |kind| stack.position(&format!("{kind}-{side}"));
        let (Some(lower), Some(upper)) = (find("eyelash-bottom"), find("eyelash")) else {
            continue;
        };
        let (under, over) = (lower.min(upper), lower.max(upper));
        let between = &stack.layers[under..=over];
        if !between.iter().all(|layer| layer.tag.starts_with("eye"))
            || ![under, over].iter().all(|&at| stack.layers[at].plain())
        {
            continue;
        }
        let halves = [&stack.layers[over], &stack.layers[under]];
        let whole = healed(halves[0].over(halves[1]), halves);
        let Layer { name, tag, .. } = stack.layers[upper].clone();
        stack.edit(|layers| {
            layers[upper] = Layer { name, tag, ..whole };
            layers.remove(lower);
        });
    }
    stack
}

/// `whole` without the hairline along which its two `halves` meet.
fn healed(mut whole: Layer, halves: [&Layer; 2]) -> Layer {
    let gap = disk((0.004 * whole.image.w() as f64).round().max(2.0) as usize);
    let [a, b] = halves.map(|half| {
        let ink = opacity([half], whole.place, whole.image.shape());
        dilate(&ink.map(|&alpha| alpha >= 0.5), &gap, 1)
    });
    let filled = grey_closing(&whole.alpha, &gap);
    let (_, ink) = nearest(&whole.alpha.map(|&alpha| alpha < 0.9));
    let image = whole.image.like(|at| {
        let own = whole.image[at];
        let alpha = (255.0 * filled[at]).round() as u8;
        if !(a[at] && b[at]) || alpha <= own[3] {
            return own;
        }
        let [r, g, b, _] = whole.image[ink[at]];
        [r, g, b, alpha]
    });
    whole.repaint(image);
    whole
}

/// The line that the lids shut to, and how thick the lash lies on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Closure {
    ends: [DVec2; 2],
    sag: f64,
    /// At its thickest, across the line.
    weight: f64,
    height: f64,
    outer_left: bool,
}

impl Closure {
    /// For an eye with its outer corner on the viewer's left if `outer_left`.
    /// Its `stroke` ends where it does open.
    #[must_use]
    pub fn of(eye: &Eye, stroke: Option<&Stroke>, outer_left: bool) -> Self {
        let ends = stroke.map_or(eye.corners, |stroke| stroke.ends);
        let width = ends[1].x - ends[0].x;
        let trough = eye.opening.y0 + TROUGH * eye.opening.h();
        let sink = f64::midpoint(SINK[0], SINK[1]) * eye.opening.h();
        let sag = trough - sink - f64::midpoint(ends[0].y, ends[1].y);
        let [own, drawn] = SHUT_WEIGHT;
        Self {
            ends,
            sag: sag.clamp(SAG[0] * width, SAG[1] * width),
            weight: stroke.map_or(0.0, |stroke| own * width + drawn * stroke.thick),
            height: eye.opening.h(),
            outer_left,
        }
    }

    /// How far `x` is from the outer end to the inner one.
    #[must_use]
    pub fn inward(&self, x: f64) -> f64 {
        let [a, b] = self.ends.map(|end| end.x);
        let u = (x - a) / (b - a).max(1e-6);
        if self.outer_left { u } else { 1.0 - u }
    }

    /// One in the middle and none at the ends. Past these it goes on straight
    /// and eases out.
    fn arch(&self, x: f64) -> f64 {
        let n = (2.0 * self.inward(x) - 1.0).abs();
        if n <= 1.0 {
            1.0 - n * n
        } else {
            let d = (n - 1.0).min(1.0);
            -2.0 * d + d * d
        }
    }

    fn chord(&self, x: f64) -> f64 {
        let [a, b] = self.ends;
        a.y + (b.y - a.y) * (x - a.x) / (b.x - a.x).max(1e-6)
    }

    /// The straight line that its ends lie `below` those of the open lash on, in
    /// heights of the opening.
    fn level(&self, x: f64, below: [f64; 2]) -> f64 {
        let u = self.inward(x).clamp(0.0, 1.0);
        self.chord(x) + self.height * (below[0] + (below[1] - below[0]) * u)
    }

    #[must_use]
    pub fn y(&self, x: f64) -> f64 {
        let u = self.inward(x).clamp(0.0, 1.0);
        let outer = 1.0 + FLAT * (1.0 - 2.0 * u);
        self.level(x, SINK) + self.sag * self.arch(x) * outer
    }

    /// An arch over it, `rise` high in heights of the opening.
    #[must_use]
    pub fn over(&self, x: f64, rise: f64) -> f64 {
        self.level(x, SINK) - rise * self.height * self.arch(x)
    }

    /// `count` places along it.
    #[must_use]
    pub fn line(&self, count: usize) -> Vec<DVec2> {
        let [a, b] = self.ends.map(|end| end.x);
        let xs = linspace(a, b, count).into_iter();
        xs.map(|x| dvec2(x, self.y(x))).collect()
    }

    #[must_use]
    pub fn slope(&self, x: f64) -> f64 {
        let step = 0.01 * (self.ends[1].x - self.ends[0].x);
        (self.y(x + step) - self.y(x - step)) / (2.0 * step)
    }

    /// The upper and the lower edge of the shut lash at `x`.
    #[must_use]
    pub fn edges(&self, x: f64) -> [f64; 2] {
        let [at, share] = [0, 1].map(|i| TAPER.map(|point| point[i]));
        let thick = self.weight * interp(self.inward(x), &at, &share);
        let half = 0.5 * thick * self.slope(x).hypot(1.0);
        [self.y(x) - half, self.y(x) + half]
    }

    /// How far down the shut line goes at `x` as the eye smiles, from 0 to 1, or
    /// is sad, from 0 to -1.
    #[must_use]
    pub fn mood(&self, x: f64, mood: f64) -> f64 {
        let ([outer, inner, _], hangs) = if mood >= 0.0 {
            (SMILE, -SMILE[2] * self.height)
        } else {
            (DROOP, self.sag + DROOP[2] * self.height)
        };
        let to = self.level(x, [outer, inner]) + hangs * self.arch(x);
        mood.abs() * (to - self.y(x))
    }
}

/// A hair that stands off the stroke.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hair {
    pub root: DVec2,
    pub tip: DVec2,
    /// Where it is rooted.
    pub width: f64,
}

/// The stroke of the lashes as drawn, by columns.
#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    xs: Vec<f64>,
    /// Its upper edge without what stands off it.
    crest: Vec<f64>,
    /// The edges of the upper and the lower lid. Beside the opening both run to
    /// the end of the lash.
    lids: [Vec<f64>; 2],
    pub ends: [DVec2; 2],
    /// How thick it is across, in its middle.
    pub thick: f64,
    pub hairs: Vec<Hair>,
}

impl Stroke {
    /// Of a `lash` around an `opening`. Missing if only a scrap of it is left.
    #[must_use]
    pub fn of(lash: &Layer, opening: &Layer, roll: &Roll) -> Option<Self> {
        let most = f64::from(lash.alpha.data().iter().copied().fold(0.0, f32::max));
        let drawn = roll.box_to_aligned(&lash.bbox((0.5 * most).max(0.01))?);
        let white = opening.bbox(0.5).map(|b| roll.box_to_aligned(&b));
        if white.is_some_and(|white| 2.0 * drawn.w() < white.w()) {
            return None;
        }
        let bounds = Rect::union_all([Some(drawn), white])?;
        let step = drawn.w() / 320.0;
        let (xs, ys, ink) = expr::grid(lash, roll, &bounds, step);
        let white = expr::grid(opening, roll, &bounds, step).2;
        let slit = slit(&white, &white.zip(&ink, |open, ink| open.min(1.0 - ink)));
        let beside = |x| slit.as_ref().filter(|(open, _)| open.contains(&x));
        // The hairs of the lower lid do not belong to the stroke.
        let solid = ink.like(|(row, x)| {
            let upper = beside(x).is_none_or(|(open, [top, bottom])| {
                let at = x - open.start;
                (row as f64) < f64::midpoint(top[at], bottom[at])
            });
            upper && ink[(row, x)] >= 0.5 * most
        });
        let marks = label(&solid, true);
        if marks.count == 0 {
            return None;
        }
        // Its middle belongs to the stroke, whatever else lies on the layer.
        let inner = solid.like(|at| {
            let across = (xs[at.1] - drawn.x0) / drawn.w();
            solid[at] && (0.35..0.65).contains(&across)
        });
        let stroke = marks.mask(1 + argmax(&marks.counts(&inner)));
        let window = stroke.bounds()?;
        let width = step * window.w() as f64;

        let edge = |row: f64| ys[0] + step * (row - 0.5);
        let end = |columns: Range<usize>| {
            let cells = columns.flat_map(|x| (window.y0..window.y1).map(move |row| (row, x)));
            let rows: Vec<f64> = cells
                .filter(|&cell| stroke[cell])
                .map(|(row, _)| ys[row])
                .collect();
            rows.iter().sum::<f64>() / rows.len() as f64
        };
        let few = (0.03 * window.w() as f64).ceil() as usize;
        let ends = [
            dvec2(xs[window.x0], end(window.x0..window.x0 + few)),
            dvec2(xs[window.x1 - 1], end(window.x1 - few..window.x1)),
        ];

        let columns = window.x0..window.x1;
        let mut found = Vec::new();
        for x in columns.clone() {
            let runs = runs(&stroke.column(x)).into_iter();
            let runs: Vec<[f64; 2]> = runs
                .map(|run| [run.start, run.end].map(|row| edge(row as f64)))
                .collect();
            let [top, lid, under] = if let Some((open, slit)) = beside(x) {
                let [top, bottom] = [0, 1].map(|i| edge(slit[i][x - open.start]));
                // Strands that lie on the lid are part of the stroke.
                let on = runs
                    .iter()
                    .filter(|[from, to]| *from < top + step && *to > top - 0.035 * width);
                let on = on.copied().reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])]);
                let Some([from, to]) = on else {
                    continue;
                };
                [from, to, bottom.max(to)]
            } else {
                let long: Vec<f64> = runs.iter().map(|[from, to]| to - from).collect();
                let [from, to] = runs[argmax(&long)];
                let [lid, under] = slit.as_ref().map_or([to; 2], |(open, slit)| {
                    let (at, end) = if x < open.start {
                        (0, 0)
                    } else {
                        (open.len() - 1, 1)
                    };
                    let corner = xs[open.start + at];
                    let away = (xs[x] - corner) / (ends[end].x - corner);
                    [0, 1].map(|i| {
                        let lid = edge(slit[i][at]);
                        lid + away * (ends[end].y - lid)
                    })
                });
                // The wing narrows to its tip between the two lids.
                let lid = lid.clamp(from + 0.35 * (to - from), to);
                [from, lid, under.max(lid)]
            };
            found.push((xs[x], [top, lid, under]));
        }
        if found.len() < 8 {
            return None;
        }
        let (at, rows): (Vec<f64>, Vec<[f64; 3]>) = found.into_iter().unzip();
        let along = &xs[columns];
        let [top, lid, under] = [0, 1, 2].map(|i| {
            let drawn: Vec<f64> = rows.iter().map(|row| row[i]).collect();
            along
                .iter()
                .map(|&x| interp(x, &at, &drawn))
                .collect::<Vec<_>>()
        });
        let even =
            |edge: &[f64], share| gaussian_1d(edge, share * along.len() as f64, Edge::Nearest);
        let spike = (SPIKE * along.len() as f64) as usize | 1;
        let mut crest = even(&grey_closing_1d(&top, spike), EVEN);
        for (crest, lid) in crest.iter_mut().zip(&lid) {
            *crest = crest.min(lid - 0.5 * step);
        }
        let slope = gradient(&even(&crest, 0.02), step);
        let middle = (3 * along.len() / 10)..(7 * along.len() / 10);
        let across: Vec<f64> = middle
            .map(|x| (lid[x] - crest[x]) / slope[x].hypot(1.0))
            .collect();
        let thick = median(&across);
        let place = |(row, x): (usize, usize)| dvec2(xs[x], ys[row]);
        // What a disk as wide as half the stroke cannot reach is a hair or an end.
        let core = open(
            &stroke,
            &disk((0.25 * thick / step).round().max(1.0) as usize),
            1,
        );
        let reached = dilate(&core, &disk(1), 1);
        let thin = ink.map(|&alpha| alpha >= 0.35).and_not(&reached);
        let marks = label(&thin, true);
        let rooted = dilate(&reached, &square(3), 1);
        let mut cells = vec![Vec::new(); marks.count];
        for (row, x, &mark) in marks.map.cells().filter(|cell| *cell.2 > 0) {
            cells[mark as usize - 1].push((row, x));
        }
        let hairs = cells.into_iter().filter_map(|cells| {
            let near: Vec<DVec2> = cells
                .iter()
                .filter(|&&at| rooted[at])
                .map(|&at| place(at))
                .collect();
            if near.is_empty() {
                return None;
            }
            let root = near.iter().sum::<DVec2>() / near.len() as f64;
            let far = |p: &DVec2| p.distance(root);
            let tip = cells.iter().map(|&at| place(at));
            let tip = tip.max_by(|a, b| far(a).total_cmp(&far(b)))?;
            let long = far(&tip);
            let [least, most] = HAIR.map(|share| share * width);
            let end = ends.iter().any(|end| end.distance(tip) < 0.5 * long);
            let i = ((root.x - along[0]) / step).round().max(0.0) as usize;
            let i = i.min(along.len() - 1);
            let above = root.y < f64::midpoint(crest[i], lid[i]);
            let area = step * step * cells.len() as f64;
            let hair = Hair {
                root,
                tip,
                width: 2.0 * area / long.max(step),
            };
            (above && !end && (least..most).contains(&long) && hair.width < long).then_some(hair)
        });
        Some(Self {
            hairs: hairs.collect(),
            xs: along.to_vec(),
            crest,
            lids: [lid, under],
            ends,
            thick,
        })
    }

    /// The upper edge of the stroke at `x`, that of the upper lid and that of
    /// the lower lid. Past an end it is as there.
    #[must_use]
    pub fn at(&self, x: f64) -> [f64; 3] {
        [&self.crest, &self.lids[0], &self.lids[1]].map(|edge| interp(x, &self.xs, edge))
    }

    /// How steep its upper edge is at `x`.
    #[must_use]
    pub fn slope(&self, x: f64) -> f64 {
        let by = 0.03 * (self.ends[1].x - self.ends[0].x);
        (self.at(x + by)[0] - self.at(x - by)[0]) / (2.0 * by)
    }

    /// Columns and rows of a mesh that bends where the stroke does.
    #[must_use]
    pub fn rows(&self, bounds: &Rect) -> (Vec<f64>, Vec<Vec<f64>>) {
        let xs = linspace(bounds.x0, bounds.x1, 129);
        let rows = |x| {
            let [crest, lid, under] = self.at(x);
            [bounds.y0, crest, lid, under, bounds.y1].map(|y| y.clamp(bounds.y0, bounds.y1))
        };
        let ys = (0..5).map(|row| xs.iter().map(|&x| rows(x)[row]).collect());
        (xs.clone(), ys.collect())
    }

    /// Where a point of the lash goes as the eye shuts to `closure`, `open` from
    /// 1 to 0.
    #[must_use]
    pub fn shuts(&self, p: DVec2, closure: &Closure, open: f64) -> DVec2 {
        let toward = |drawn: f64, shut: f64| shut + (drawn - shut) * open;
        let [crest, lid, under] = self.at(p.x);
        let [top, bottom] = closure.edges(p.x);
        let [top, bottom] = [toward(crest, top), toward(lid, bottom)];
        let floor = toward(under, closure.y(p.x));
        let y = if p.y < crest {
            top + (p.y - crest) * interp(open, &FOLDS, &[0.0, 0.18, 0.58, 1.0])
        } else if p.y < lid {
            top + (bottom - top) * (p.y - crest) / (lid - crest).max(1e-6)
        } else if p.y < under {
            bottom + (floor - bottom) * (p.y - lid) / (under - lid).max(1e-6)
        } else {
            floor + (p.y - under) * interp(open, &FOLDS, &[0.0, 0.5, 1.0, 1.0])
        };
        dvec2(p.x, y)
    }
}

/// The columns in which an `opening` shows, and the rows between which it does.
fn slit(opening: &Grid<f64>, shows: &Grid<f64>) -> Option<(Range<usize>, [Vec<f64>; 2])> {
    let longest = |grid: &Grid<f64>, x| {
        let column: Vec<bool> = grid.column(x).into_iter().map(|a| a >= 0.5).collect();
        runs(&column).into_iter().max_by_key(ExactSizeIterator::len)
    };
    let mut found = Vec::new();
    for x in 0..opening.w() {
        let runs = longest(shows, x).zip(longest(opening, x));
        // Less than that is a chink in the lash.
        if let Some((shows, whole)) = runs
            && shows.len() * 5 > whole.len()
        {
            found.push((x, [shows.start as f64, shows.end as f64]));
        }
    }
    let (first, last) = (found.first()?.0, found.last()?.0);
    let at: Vec<f64> = found.iter().map(|(x, _)| *x as f64).collect();
    let edges = [0, 1].map(|edge| {
        let drawn: Vec<f64> = found.iter().map(|(_, rows)| rows[edge]).collect();
        let filled: Vec<f64> = (first..=last)
            .map(|x| interp(x as f64, &at, &drawn))
            .collect();
        // The round corners of the white must not bend the lash.
        gaussian_1d(&filled, 0.03 * filled.len() as f64, Edge::Nearest)
    });
    Some((first..last + 1, edges))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::grid::Rgba8;

    pub const LEVEL: Roll = Roll {
        angle: 0.0,
        pivot: DVec2::ZERO,
    };
    /// Where the hair of [`eye`] is rooted and where it ends.
    pub const HAIR_AT: [DVec2; 2] = [dvec2(112.0, 88.0), dvec2(107.5, 83.5)];

    fn drawn(name: &str, ink: impl Fn(DVec2) -> bool) -> Layer {
        let image = Rgba8::from_fn(200, 280, |y, x| {
            let p = dvec2(95.0 + (x as f64 + 0.5) / 4.0, 75.0 + (y as f64 + 0.5) / 4.0);
            [60, 40, 30, if ink(p) { 255 } else { 0 }]
        });
        Layer::new(name, [95.0, 75.0, 70.0, 50.0], image)
    }

    /// Its lid is an arch from 103 to 147 with one hair, over an opening from 107 to
    /// 143, and there is a thin line along the lower lid.
    pub fn eye() -> ([Layer; 2], Eye) {
        let crest = |x: f64| 85.0 + 10.0 * ((x - 125.0) / 22.0).powi(2);
        let floor = |x: f64| 107.0 - 8.0 * ((x - 125.0) / 18.0).powi(2);
        let lash = drawn("eyelash-r", |p| {
            let stroke = (103.0..147.0).contains(&p.x) && (0.0..3.0).contains(&(p.y - crest(p.x)));
            let lower = (109.0..141.0).contains(&p.x) && (p.y - floor(p.x)).abs() < 0.5;
            let [root, tip] = HAIR_AT;
            let t = ((p - root).dot(tip - root) / (tip - root).length_squared()).clamp(0.0, 1.0);
            stroke || lower || p.distance(root.lerp(tip, t)) < 0.7 * (1.0 - 0.8 * t)
        });
        let opening = drawn("eye-aperture-r", |p| {
            (107.0..143.0).contains(&p.x) && p.y > crest(p.x) + 2.0 && p.y < floor(p.x)
        });
        let eye = Eye {
            opening: Rect::new(107.0, 87.0, 143.0, 107.0),
            corners: [dvec2(107.0, 95.0), dvec2(143.0, 95.0)],
            lash: [dvec2(103.0, 96.0), dvec2(147.0, 96.0)],
            region: Rect::new(103.0, 83.0, 147.0, 108.0),
            iris: None,
        };
        ([lash, opening], eye)
    }

    fn near(a: f64, b: f64, by: f64) {
        assert!((a - b).abs() <= by, "{a} for {b}");
    }

    #[test]
    fn a_lash_that_was_cut_across_its_wing_is_whole_again() {
        let ink = |x: usize, y: usize| (20..32).contains(&y) && (10..90).contains(&x);
        // Each half is soft where the two meet, so that the skin would show there.
        let half = |name: &str, alpha: fn(usize) -> u8| {
            let image = Rgba8::from_fn(50, 100, |y, x| {
                [60, 40, 30, if ink(x, y) { alpha(x) } else { 0 }]
            });
            Layer::new(name, [110.0, 80.0, 50.0, 25.0], image)
        };
        let lower = half("eyelash-bottom-r", |x| {
            [255, 120, 0][(x + 1).saturating_sub(70).min(2)]
        });
        let upper = half("eyelash-r", |x| {
            [0, 120, 255][(x + 1).saturating_sub(70).min(2)]
        });
        let light = (0..100)
            .map(|x| upper.over(&lower).image[(26, x)][3])
            .skip(12)
            .take(70);
        assert!(light.min() < Some(200));
        let world = dvec2(200.0, 200.0);
        let white = Layer {
            name: "eyewhite-r".into(),
            tag: "eyewhite-r".into(),
            ..half("", |_| 255)
        };
        let whole = joined(Stack::new(world, vec![lower.clone(), white, upper.clone()]));
        let names: Vec<&str> = whole.layers.iter().map(|l| &*l.name).collect();
        assert_eq!(names, ["eyewhite-r", "eyelash-r"]);
        let image = &whole.layers[1].image;
        for (y, x, pixel) in image.cells().filter(|(y, ..)| ![20, 31].contains(y)) {
            let alpha = if ink(x, y) { 250..=255 } else { 0..=0 };
            assert!(alpha.contains(&pixel[3]), "{y} {x}: {pixel:?}");
        }
        // Not over what is drawn between them.
        let hair = Layer {
            tag: "front hair".into(),
            ..half("front hair", |_| 255)
        };
        assert_eq!(
            joined(Stack::new(world, vec![lower, hair, upper]))
                .layers
                .len(),
            3
        );
    }

    #[test]
    fn a_stroke_is_told_from_its_hairs_and_from_the_lower_lid() {
        let ([lash, opening], _) = eye();
        let stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
        for (end, x) in stroke.ends.into_iter().zip([103.0, 147.0]) {
            near(end.x, x, 0.4);
            near(end.y, 96.0, 0.7);
        }
        near(stroke.thick, 3.0, 0.5);
        for x in [108.0, 112.0, 125.0, 140.0] {
            let [crest, lid, under] = stroke.at(x);
            let top = 85.0 + 10.0 * ((x - 125.0) / 22.0_f64).powi(2);
            near(crest, top, 0.5);
            near(lid, top + 2.5, 0.8);
            near(under, 107.0 - 8.0 * ((x - 125.0) / 18.0_f64).powi(2), 1.2);
        }
        let [hair] = stroke.hairs[..] else {
            panic!("{:?}", stroke.hairs);
        };
        assert!(hair.tip.distance(HAIR_AT[1]) < 0.7, "{hair:?}");
        assert!(hair.root.distance(HAIR_AT[0]) < 2.5, "{hair:?}");
        assert!(hair.width < 2.0, "{hair:?}");
        for width in [0.0, 0.3, 12.0] {
            let scrap = drawn("eyelash-r", |p| {
                (112.0..112.0 + width).contains(&p.x) && (88.0..91.0).contains(&p.y)
            });
            assert_eq!(Stroke::of(&scrap, &opening, &LEVEL), None, "{width}");
        }
    }

    #[test]
    fn an_eye_shuts_from_end_to_end_of_its_lash() {
        let ([lash, opening], eye) = eye();
        let stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
        let closure = Closure::of(&eye, Some(&stroke), true);
        for (end, sink) in stroke.ends.into_iter().zip(SINK) {
            near(closure.y(end.x), end.y + 20.0 * sink, 1e-9);
        }
        near(closure.y(125.0), 87.0 + TROUGH * 20.0, 0.7);
        // It hangs beside the outer corner and runs out flat toward the nose.
        let hangs = |x: f64| {
            let [a, b] = stroke.ends;
            let share = (x - a.x) / (b.x - a.x);
            closure.y(x) - closure.y(a.x) * (1.0 - share) - closure.y(b.x) * share
        };
        assert!(hangs(114.0) > 0.8 && hangs(136.0).abs() < 0.5);
        let thick = |x| {
            let [top, bottom] = closure.edges(x);
            near(f64::midpoint(top, bottom), closure.y(x), 1e-9);
            bottom - top
        };
        let [own, drawn] = SHUT_WEIGHT;
        near(thick(115.0), own * 44.0 + drawn * stroke.thick, 0.2);
        // Thick beside the outer corner, and it comes to a point at both ends.
        assert!(thick(135.0) < 0.9 * thick(115.0));
        assert!(
            stroke
                .ends
                .iter()
                .all(|end| thick(end.x) < 0.15 * thick(115.0))
        );
        let bare = Closure::of(&eye, None, true);
        assert_eq!(bare.y(107.0), 95.0 + 20.0 * SINK[0]);
        assert_eq!(bare.edges(120.0)[0], bare.y(120.0));
    }

    #[test]
    fn a_lash_shuts_onto_its_line_and_lays_its_hairs_flat() {
        let ([lash, opening], eye) = eye();
        let stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
        let closure = Closure::of(&eye, Some(&stroke), true);
        for x in [104.0, 108.0, 125.0, 141.0, 146.0] {
            let [crest, lid, under] = stroke.at(x);
            let rows = [crest - 4.0, crest - 1.0, crest, lid, under, under + 1.0];
            let at = |open: f64| rows.map(|y| stroke.shuts(dvec2(x, y), &closure, open).y);
            for (a, b) in at(1.0).into_iter().zip(rows) {
                near(a, b, 1e-9);
            }
            let [top, bottom] = closure.edges(x);
            // The lower lid ends behind the middle of the upper one.
            let behind = 0.5 * (bottom - top) + 1e-6;
            for open in [0.8, 0.6, 0.4, 0.2, 0.0] {
                let rows = at(open);
                assert!(
                    rows.is_sorted_by(|a, b| *a <= b + behind),
                    "{x} {open}: {rows:?}"
                );
            }
            let [tip, hair, crest, lid, under, line] = at(0.0);
            for (a, b) in [(tip, top), (hair, top), (crest, top), (lid, bottom)] {
                near(a, b, 1e-9);
            }
            near(under, closure.y(x), 1e-9);
            near(line, closure.y(x), 1e-9);
        }
    }

    #[test]
    fn a_smile_arches_a_shut_eye_and_sadness_lets_its_outer_end_hang() {
        let (_, eye) = eye();
        for outer_left in [true, false] {
            let closure = Closure::of(&eye, None, outer_left);
            let ends = if outer_left {
                [107.0, 143.0]
            } else {
                [143.0, 107.0]
            };
            let [outer, inner] = ends;
            let at = |x: f64, mood: f64| closure.y(x) + closure.mood(x, mood);
            let h = eye.opening.h();
            for end in ends {
                assert!(at(125.0, 1.0) < at(end, 1.0) - 0.2 * h);
                assert!(at(125.0, -1.0) > at(end, -1.0) + 0.1 * h);
            }
            assert!(at(125.0, -1.0) > at(125.0, 0.0) + 0.05 * h);
            assert!(at(outer, -1.0) > at(outer, 0.0) + 0.08 * h);
            assert!(at(inner, -1.0) < at(inner, 0.0) - 0.05 * h);
            for x in [107.0, 125.0, 143.0] {
                near(closure.mood(x, 0.0), 0.0, 1e-9);
                near(closure.mood(x, 0.5), 0.5 * closure.mood(x, 1.0), 1e-9);
            }
        }
    }
}
