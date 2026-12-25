//! How far an eye is open. The stroke of its lash tells where the upper lid is,
//! and the lower lash where the lower one is. They meet in its two corners.

use std::collections::BTreeMap;
use std::ops::Range;

use glam::{DVec2, dvec2};

use super::{Cells, softened};
use crate::grid::{Gray, Grid, Mask};
use crate::ops::cv::{self, Border};
use crate::ops::filter::{self, Edge, gaussian_1d, grey_closing_1d, median_1d};
use crate::ops::label::{runs, touching};
use crate::ops::math::{interp, linspace, quantile};
use crate::ops::{morph, sample};
use crate::rig::ear_pieces::Paint;
use crate::rig::frame::mean;
use crate::rig::layers::{Layer, Stack};

/// The layers that tell how large an eye is.
const EYE: [&str; 4] = ["eyelash", "eyelash-bottom", "eye-aperture", "irides"];

// Lengths are in widths of the lash's stroke, or in cells where that is said.

/// How opaque ink is at least.
pub const INK: f32 = 0.35;

/// The shares of the lash's paint, from the left, between which its stroke is the
/// thickest, and the fewest columns that make one.
const AMID: [f64; 2] = [0.35, 0.65];
const COLUMNS: usize = 8;
/// The share of the lash's width that it goes along at least. Where hair or a gap
/// breaks it, it does not tell how far the eye goes.
const ALONG: f64 = 0.85;
/// How many cells it can go up or down from one column to the next, and how many
/// columns it can skip.
const STEP: usize = 2;
const SKIPS: usize = 3;
/// How wide the hairs are that stick out of its upper edge.
const HAIRS: f64 = 0.02;

/// How many times as thick as the other eye's a stroke is at most, how much
/// thicker than that, and at how many places along them both are compared.
const TIMES: f64 = 1.08;
const MORE: f64 = 0.006;
const PLACES: usize = 101;
/// How far from the iris, in widths of it, its outline hangs from the stroke.
const HANGS: f64 = 0.12;
/// Over how much the lower edge of a stroke is evened out, and then smoothed.
const EVEN: f64 = 0.05;
const SMOOTH: f64 = 0.012;

/// How far from the iris, in widths of it, its outline goes. In directions that
/// are steeper than this, in degrees, there is the lower lid below it.
const OUTLINE: f64 = 0.09;
const STEEP: f64 = 58.0;

/// How far the stroke rises again past a corner, and how far from its middle the
/// inner and the outer corner are at least.
const RISES: f64 = 0.02;
const CORNERS: [f64; 2] = [0.30, 0.22];
/// How far past the corners the lower lash can go.
const PAST: f64 = 0.04;
/// The fewest columns of it that tell where the lid is. In cells: over how many
/// its upper edge is evened out and then smoothed, and how far the opening goes on
/// under it.
const LOWER: usize = 5;
const LOWER_EVEN: usize = 9;
const LOWER_SMOOTH: f64 = 2.0;
const LOWER_UNDER: f64 = 1.5;
/// The part of the given opening's columns that tells it otherwise.
const GIVEN: [f64; 2] = [0.25, 0.75];
/// Over how much the lid is smoothed.
const LID: f64 = 0.008;

/// How much of the stroke's thickness the opening goes on under, and how thick
/// that is at most.
const UNDER: f64 = 0.35;
const THICKEST: f64 = 0.12;
/// In cells: half of the gaps that are closed and of the bits that are dropped, and
/// over how many the edge is blurred. Then it is made so many times as steep.
const GAPS: usize = 4;
const BITS: usize = 3;
const BLUR: f64 = 2.2;
const GAIN: f32 = 2.2;

/// How wide ink is at most that hangs from the stroke, and how far below the rest
/// of its edge it starts, over so many pixels of the drawing.
const HANGING: f64 = 0.05;
const STARTS: f64 = 0.006;
const OVER: f64 = 0.6;
/// How far from the iris it is of its outline, and over how much this ends, in
/// widths of the iris.
const NEAR: f64 = 0.14;
const NEAR_ENDS: f64 = 0.03;
/// How many cells around that outline go from the lower lash, too.
const AROUND: usize = 2;
/// How far inside the open eye a cell lies that the given opening lacks.
const INSIDE: f64 = 0.02;

/// The lash of one eye, over the grid of that.
pub struct Lash<'a> {
    pub layer: &'a Layer,
    pub cells: Cells,
    paint: Paint,
    side: &'static str,
    /// The first and the last column of its stroke.
    ends: [f64; 2],
    /// The rows of its two edges in each column, the upper one without the hairs
    /// that stick out of it.
    upper: Vec<f64>,
    lower: Vec<f64>,
}

impl<'a> Lash<'a> {
    pub fn of(stack: &'a Stack, side: &'static str, roll: f64) -> Option<Self> {
        let eye = EYE.map(|kind| format!("{kind}-{side}"));
        let eye = eye.each_ref().map(String::as_str);
        let layer = stack.get(eye[0])?;
        let texels = layer.texels_per_unit().max_element();
        let cells = Cells::over(&stack.bbox(&eye)?, roll, texels);
        let paint = cells.read(Some(layer));
        let stroke = stroke(&paint)?;
        let columns: Vec<f64> = stroke.keys().map(|&x| x as f64).collect();
        let edge = |row: fn(&Range<usize>) -> usize| {
            let rows: Vec<f64> = stroke.values().map(|run| row(run) as f64).collect();
            throughout(paint.w(), &columns, &rows)
        };
        let ends = [columns[0], columns[columns.len() - 1]];
        let hairs = ((HAIRS * (ends[1] - ends[0])) as usize).max(1);
        let upper = filter::line(&edge(|run| run.start));
        let upper = filter::maximum(&upper, (1, 2 * hairs + 1));
        Some(Self {
            upper: gaussian_1d(upper.data(), hairs as f64, Edge::Nearest),
            lower: edge(|run| run.end),
            layer,
            cells,
            paint,
            side,
            ends,
        })
    }

    /// The tag of another layer of the same eye.
    pub fn tag(&self, kind: &str) -> String {
        format!("{kind}-{}", self.side)
    }

    fn width(&self) -> f64 {
        self.ends[1] - self.ends[0]
    }

    /// What is on the left and on the right, from what is at the inner and at the
    /// outer end of the eye, or the other way round.
    fn turned<T>(&self, [a, b]: [T; 2]) -> [T; 2] {
        if self.side == "l" { [a, b] } else { [b, a] }
    }

    /// How thick the stroke is from its inner to its outer end, in pixels of the
    /// drawing.
    fn thickness(&self) -> Vec<f64> {
        let edges = self.lower.iter().zip(&self.upper);
        let thick: Vec<f64> = edges
            .map(|(lower, upper)| (lower - upper).max(0.0) / self.cells.fine)
            .collect();
        let columns: Vec<f64> = (0..thick.len()).map(|x| x as f64).collect();
        let [inner, outer] = self.turned(self.ends);
        let places = linspace(inner, outer, PLACES).into_iter();
        places.map(|x| interp(x, &columns, &thick)).collect()
    }

    /// The lower edge of the stroke. Beside the `iris`, whose outline can hang from
    /// it, it is no thicker than that of the `other` eye.
    fn edge(&self, iris: &Iris, other: Option<&Self>) -> Vec<f64> {
        let Some(other) = other else {
            return self.lower.clone();
        };
        let thick = filter::maximum(&filter::line(&other.thickness()), (1, 3));
        let places = linspace(0.0, 1.0, PLACES);
        let [inner, outer] = self.turned(self.ends);
        let edges = self.upper.iter().zip(&self.lower).enumerate();
        let edge = edges.map(|(x, (&upper, &lower))| {
            let place = (x as f64 - inner) / (outer - inner);
            let thick = TIMES * interp(place, &places, thick.data()) * self.cells.fine;
            let most = upper + thick + MORE * self.width();
            let row = (f64::midpoint(most, lower) as usize).min(iris.away.h() - 1);
            let beside = iris.away[(row, x)] < HANGS * iris.width;
            if beside { lower.min(most) } else { lower }
        });
        edge.collect()
    }
}

/// The rows of a lash's main stroke in each of its columns.
fn stroke(lash: &Paint) -> Option<BTreeMap<usize, Range<usize>>> {
    let solid = lash.map(|paint| paint[3] > 0.5);
    let columns = (0..solid.w()).map(|x| runs(&solid.column(x)));
    let columns: Vec<Vec<Range<usize>>> = columns.collect();
    let cells: Vec<f64> = solid.points().iter().map(|&(_, x)| x as f64).collect();
    let [from, to] = AMID.map(|share| quantile(&cells, share) as usize);
    let amid = (from..=to).flat_map(|x| columns[x].iter().map(move |run| (x, run)));
    let (start, first) = amid.max_by_key(|(x, run)| (run.len(), *x))?;
    let mut found = BTreeMap::from([(start, first.clone())]);
    let mut follow = |ahead: &mut dyn Iterator<Item = usize>| {
        let (mut last, mut skipped) = (first.clone(), 0);
        for x in ahead {
            let reach = last.start.saturating_sub(STEP)..last.end + STEP;
            let shared = |run: &&Range<usize>| {
                let end = run.end.min(reach.end);
                end.saturating_sub(run.start.max(reach.start))
            };
            let next = columns[x].iter().max_by_key(shared);
            if let Some(run) = next.filter(|run| shared(run) > 0) {
                last = run.clone();
                skipped = 0;
                found.insert(x, run.clone());
            } else if skipped == SKIPS {
                break;
            } else {
                skipped += 1;
            }
        }
    };
    follow(&mut (start + 1..columns.len()));
    follow(&mut (0..start).rev());
    let long = 1 + found.last_key_value()?.0 - found.first_key_value()?.0;
    let whole = long as f64 >= ALONG * solid.bounds()?.w() as f64;
    (whole && found.len() >= COLUMNS).then_some(found)
}

/// Values for the first `count` columns, from those for some.
fn throughout(count: usize, columns: &[f64], values: &[f64]) -> Vec<f64> {
    let all = 0..count;
    all.map(|x| interp(x as f64, columns, values)).collect()
}

/// The iris that is given.
pub struct Iris {
    pub paint: Paint,
    pub middle: DVec2,
    pub width: f64,
    /// How far each cell is from it.
    pub away: Grid<f64>,
}

impl Iris {
    fn of(paint: Paint) -> Option<Self> {
        let solid = paint.map(|paint| paint[3] > 0.5);
        let width = solid.bounds()?.w() as f64;
        let points = solid.points().into_iter();
        Some(Self {
            middle: mean(points.map(|(y, x)| dvec2(x as f64, y as f64))),
            width,
            away: sample::distance(&solid.not()),
            paint,
        })
    }

    /// Whether its outline can be in a cell.
    fn outlined(&self, (y, x): (usize, usize)) -> bool {
        let from = dvec2(x as f64, y as f64) - self.middle;
        let below = from.y.atan2(from.x.abs()).to_degrees();
        self.away[(y, x)] < OUTLINE * self.width && below < STEEP
    }
}

/// An eye as it is given, over the grid of its lash.
pub struct Eye<'a> {
    pub lash: &'a Lash<'a>,
    /// The paint of its lower lash.
    pub lower: Paint,
    pub iris: Iris,
    /// How opaque its opening is.
    pub open: Gray,
    /// The lower edge of its lash, and a smooth line along that.
    edge: Vec<f64>,
    line: Vec<f64>,
}

/// A row for each column that has one.
type Rows = Vec<Option<f64>>;

/// The columns that have a row, and those rows.
fn known(rows: &Rows) -> (Vec<f64>, Vec<f64>) {
    let rows = rows.iter().enumerate();
    rows.filter_map(|(x, row)| Some((x as f64, (*row)?)))
        .unzip()
}

impl<'a> Eye<'a> {
    pub fn of(stack: &Stack, lash: &'a Lash, other: Option<&Lash>) -> Option<Self> {
        let layer = |kind| stack.get(&lash.tag(kind));
        let (opening, white) = (layer("eye-aperture")?, layer("eyewhite")?);
        // New white goes on behind the lids, so the opening has to hide it there.
        if !white.masks.contains(&opening.name) {
            return None;
        }
        let read = |layer| lash.cells.read(layer);
        let iris = Iris::of(read(Some(layer("irides")?)))?;
        let edge = lash.edge(&iris, other);
        let line = median_1d(&edge, (EVEN * lash.width()) as usize | 1, Edge::Reflect);
        Some(Self {
            lash,
            lower: read(layer("eyelash-bottom")),
            iris,
            open: read(Some(opening)).map(|paint| paint[3]),
            line: gaussian_1d(&line, SMOOTH * lash.width(), Edge::Nearest),
            edge,
        })
    }

    /// The columns of its left and its right corner. In each half that is where the
    /// lash comes down the furthest.
    fn corners(&self) -> [usize; 2] {
        let (line, width) = (&self.line, self.lash.width());
        let [first, last] = self.lash.ends.map(|x| x as usize);
        let middle = (self.lash.ends[0] + 0.5 * width) as usize;
        let lowest = |columns: &mut dyn Iterator<Item = usize>, least: f64| {
            let mut lowest = middle;
            for x in columns {
                let rises = line[lowest] - line[x];
                let far = lowest.abs_diff(middle) as f64;
                if rises <= 0.0 {
                    lowest = x;
                } else if rises > RISES * width && far > least * width {
                    break;
                }
            }
            lowest
        };
        let [left, right] = self.lash.turned(CORNERS);
        [
            lowest(&mut (first..=middle).rev(), left),
            lowest(&mut (middle..=last), right),
        ]
    }

    /// Whether a column lies between the corners, or not far past them.
    fn holds(&self, [left, right]: [usize; 2], x: usize) -> bool {
        let past = PAST * self.lash.width();
        (left as f64 - past..=right as f64 + past).contains(&(x as f64))
    }

    /// The rows in which the lower lash starts.
    fn lower_edge(&self, corners: [usize; 2]) -> Rows {
        let (h, w) = self.lower.shape();
        let inked = |y: usize, x: usize| {
            let own = self.lower[(y, x)][3] > INK && !self.iris.outlined((y, x));
            own && y as f64 > self.line[x]
        };
        let edge = (0..w).map(|x| {
            let start = (0..h).find(|&y| inked(y, x));
            start.filter(|_| self.holds(corners, x)).map(|y| y as f64)
        });
        edge.collect()
    }

    /// The rows of the lower lid. It is where the lower lash starts, and rises from
    /// the ends of that to the `corners`. Where the opening that is given has its
    /// `ends` further down, the lid is there.
    fn lower_lid(&self, ends: &Rows, corners: [usize; 2]) -> Option<Rows> {
        let (open, bottoms) = known(ends);
        let (first, last) = (*open.first()?, *open.last()?);
        let (columns, tops) = known(&self.lower_edge(corners));
        let (columns, rows, [from, to]) = if columns.len() < LOWER {
            let middle = GIVEN.map(|share| quantile(&open, share).floor());
            (open, bottoms, middle)
        } else {
            let tops = median_1d(&tops, LOWER_EVEN, Edge::Reflect);
            let tops = gaussian_1d(&tops, LOWER_SMOOTH, Edge::Nearest);
            let rows = tops.iter().map(|top| top + LOWER_UNDER).collect();
            let ends = [columns[0], columns[columns.len() - 1]];
            (columns, rows, ends)
        };
        let lid = |x: f64| {
            let (end, corner) = if x < from {
                (from, corners[0])
            } else if x > to {
                (to, corners[1])
            } else {
                return Some(interp(x, &columns, &rows));
            };
            let (row, top) = (interp(end, &columns, &rows), self.line[corner]);
            let share = (x - end) / (corner as f64 - end);
            let between = (0.0..=1.0).contains(&share);
            between.then_some(top + (row - top) * (1.0 - share * share))
        };
        let [left, right] = corners.map(|x| x as f64);
        let widest = first.min(left)..=last.max(right);
        let rows = ends.iter().enumerate().map(|(x, &end)| {
            let lowest = end.into_iter().chain(lid(x as f64)).reduce(f64::max);
            let fits = end.is_some() || self.holds(corners, x);
            lowest.filter(|_| fits && widest.contains(&(x as f64)))
        });
        let rows: Rows = rows.collect();
        let (columns, lowest) = known(&rows);
        let smooth = throughout(rows.len(), &columns, &lowest);
        let smooth = gaussian_1d(&smooth, LID * self.lash.width(), Edge::Nearest);
        let rows = rows.iter().zip(smooth);
        Some(rows.map(|(row, smooth)| row.map(|_| smooth)).collect())
    }
}

/// How far an eye is open.
pub struct Opening {
    pub whole: Mask,
    /// The same with a soft edge.
    pub open: Gray,
    /// The outline of the iris that lies in the lashes.
    outline: Mask,
}

impl Opening {
    pub fn of(eye: &Eye) -> Option<Self> {
        let given = eye.open.map(|&open| open > 0.5);
        let (h, w) = given.shape();
        let ends = (0..w).map(|x| (0..h).rfind(|&y| given[(y, x)]).map(|y| y as f64));
        let corners = eye.corners();
        let lid = eye.lower_lid(&ends.collect(), corners)?;
        let (line, lash) = (&eye.line, eye.lash);
        let outline = given.like(|(y, x)| {
            let upper = lash.paint[(y, x)][3] > INK && y as f64 > line[x];
            (upper || eye.lower[(y, x)][3] > INK) && eye.iris.outlined((y, x))
        });
        let top = |x: usize| {
            let thick = (line[x] - lash.upper[x]).clamp(0.0, THICKEST * lash.width());
            line[x] - UNDER * thick
        };
        let between = given.like(|(y, x)| {
            let lid = lid[x].filter(|_| (corners[0]..=corners[1]).contains(&x));
            lid.is_some_and(|lid| (top(x)..=lid).contains(&(y as f64)))
        });
        let cross = morph::cross();
        let whole = given.or(&between).or(&outline);
        let whole = morph::open(&morph::close(&whole, &cross, GAPS), &cross, BITS);
        // Hair can part what is given.
        let whole = touching(&whole, &given);
        let joined = outline.and(&morph::dilate(&whole, &cross, GAPS));
        let whole = morph::fill_holes(&whole.or(&joined));
        Some(Self {
            open: softened(&whole, BLUR, GAIN),
            whole,
            outline,
        })
    }
}

/// The ink of both lashes without the outline of the iris.
pub struct Ink {
    pub lash: Paint,
    pub lower: Paint,
}

impl Ink {
    pub fn of(eye: &Eye, opening: &Opening) -> Self {
        let (lash, iris) = (eye.lash, &eye.iris);
        // What hangs from the stroke is narrow. Rows count down, so that the edge
        // without it is a closing of the edge's height.
        let height: Vec<f64> = eye.edge.iter().map(|row| -row).collect();
        let height = grey_closing_1d(&height, (HANGING * lash.width()) as usize | 1);
        let hangs = |(y, x)| {
            let below = y as f64 + height[x] - STARTS * lash.width();
            let near = NEAR * iris.width - iris.away[(y, x)];
            let below = (below / (OVER * lash.cells.fine)).clamp(0.0, 1.0);
            let near = (near / (NEAR_ENDS * iris.width)).clamp(0.0, 1.0);
            opening.open[(y, x)] * (below * near) as f32
        };
        Self {
            lash: lash.paint.par_like(|at| {
                let stays = 1.0 - hangs(at);
                lash.paint[at].map(|v| v * stays)
            }),
            lower: without(&eye.lower, &opening.outline, AROUND),
        }
    }

    /// How opaque both are together.
    pub fn over(&self, at: (usize, usize)) -> f32 {
        1.0 - (1.0 - self.lash[at][3]) * (1.0 - self.lower[at][3])
    }

    /// The share of the open eye in view that the given opening lacks.
    pub fn lacking(&self, eye: &Eye, opening: &Opening) -> f64 {
        let whole = &opening.whole;
        let inside = (INSIDE * eye.lash.width()) as usize;
        let inside = morph::erode(whole, &morph::cross(), inside);
        let shown = whole.like(|at| whole[at] && self.over(at) < 0.5);
        let lacks = shown.like(|at| shown[at] && inside[at] && eye.open[at] < 0.5);
        lacks.count() as f64 / shown.count().max(1) as f64
    }
}

/// `paint` without what lies within so many cells of `mask`.
pub fn without(paint: &Paint, mask: &Mask, cells: usize) -> Paint {
    let mask = morph::dilate(mask, &morph::cross(), cells).to_gray();
    let mask = cv::gaussian_blur(&mask, 1.0, Border::Reflect101);
    paint.zip(&mask, |paint, mask| paint.map(|v| v * (1.0 - mask)))
}
