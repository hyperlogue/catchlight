//! How an eye shuts. The lash it is drawn with goes along, down to a line that
//! is made for it, so that no picture of a shut eye is needed. All of it is in
//! the frame in which the head is upright.

use std::ops::{Add, Mul, Range};

use glam::{DVec2, dvec2};

use super::expr;
use super::frame::{Eye, Roll, SIDES};
use super::layers::{Layer, Rect, Stack, opacity};
use crate::grid::Grid;
use crate::ops::filter::{Edge, gaussian_1d, grey_closing, grey_closing_1d};
use crate::ops::label::{label, runs};
use crate::ops::math::{
    argmax, argmin, gradient, interp, interp_smooth, linspace, median, pad_odd, percentile,
};
use crate::ops::morph::{dilate, disk};
use crate::ops::sample::nearest;

/// How far the outer and the inner end of a lash go down as the eye shuts, in
/// heights of the opening.
const SINK: [f64; 2] = [0.1, 0.24];
/// How far down the opening its lids meet, in the middle. The lower one hardly
/// moves.
const MEET: f64 = 0.86;
/// How far the shut line hangs through there, at least and at most, in widths of
/// the lash.
const SAG: [f64; 2] = [0.07, 0.16];
/// How much more it does so in its outer half than in its inner one, where it
/// runs out flat.
const FLAT: f64 = 0.35;
/// A shut eye smiles in an arch. How far down the opening its top lies, how high it
/// is, in heights of the opening, so that a narrow eye bends less, and how much more
/// of that is in its outer half.
const TOP: f64 = 0.33;
const RISE: f64 = 0.28;
const SKEW: f64 = -0.1;
/// How far its outer end hangs below its inner one, in widths of the lash, and how
/// much of the slant that the lash is drawn with is added to that.
const SLANT: [f64; 2] = [0.045, 0.35];
/// How many times as thick the lash lies in it as on the shut line.
const SWELL: f64 = 1.1;
/// It is thick up to the wing that it runs out in. Which share of the lash that is,
/// how far its tip lies below the upper edge where it starts, in those widths, and how
/// round it starts, as a share of it.
const WING: [f64; 3] = [0.12, 0.03, 0.1];
/// How far the outer and the inner end of the shut line go down in sadness, in
/// heights of the opening.
const DROOP: [f64; 2] = [0.19, 0.05];
/// How thick the lash lies once shut, in its own widths, and how much of the
/// thickness it is drawn with is added to that. Heavy lashes get lighter.
const SHUT_WEIGHT: [f64; 2] = [0.04, 0.45];
/// That thickness from the outer end to the inner one, as shares of the most, and
/// how much less and more than those it may be if it is drawn that way.
const TAPER: [[f64; 2]; 14] = [
    [0.0, 0.0],
    [0.05, 0.36],
    [0.1, 0.7],
    [0.15, 0.88],
    [0.2, 0.95],
    [0.3, 1.0],
    [0.45, 1.0],
    [0.6, 0.9],
    [0.7, 0.83],
    [0.8, 0.72],
    [0.87, 0.58],
    [0.93, 0.39],
    [0.97, 0.2],
    [1.0, 0.0],
];
const DRAWN: [f64; 2] = [0.85, 1.25];
/// How far around the lash the room for it goes, for a soft edge, in halves of the
/// most.
const SOFT: f64 = 0.1;
/// How far the eye is open where the hairs start to fold faster or slower. Shut,
/// nothing is left of them.
pub const FOLDS: [f64; 4] = [0.0, 0.3, 0.6, 1.0];
/// Spikes narrower than this share of the lash stand off its stroke.
const SPIKE: f64 = 0.09;
/// Over how much of the lash the upper edge of the stroke is evened out, its middle,
/// how thick it is, and how thick it is once shut.
const EVEN: [f64; 4] = [0.015, 0.035, 0.02, 0.08];
/// At how many places a stroke is measured along its middle.
const PLACES: usize = 161;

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

/// A line from end to end of a lash.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// On the left and on the right.
    ends: [DVec2; 2],
    /// How far it hangs through between them, and how much more of that is in its
    /// outer half.
    sag: f64,
    flat: f64,
    /// How far its outer end bends up in a wing: in step with how near one is to the
    /// end, and with the square of that.
    wing: [f64; 2],
    outer_left: bool,
}

impl Line {
    #[must_use]
    pub fn width(&self) -> f64 {
        self.ends[1].x - self.ends[0].x
    }

    /// How far `x` is from the outer end to the inner one.
    #[must_use]
    pub fn inward(&self, x: f64) -> f64 {
        let u = (x - self.ends[0].x) / self.width().max(1e-6);
        if self.outer_left { u } else { 1.0 - u }
    }

    /// What is `inward` of its outer end.
    #[must_use]
    pub fn at(&self, inward: f64) -> f64 {
        let u = if self.outer_left {
            inward
        } else {
            1.0 - inward
        };
        self.ends[0].x + self.width() * u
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
        a.y + (b.y - a.y) * (x - a.x) / self.width().max(1e-6)
    }

    #[must_use]
    pub fn y(&self, x: f64) -> f64 {
        let u = self.inward(x);
        let hangs = self.arch(x) * (1.0 + self.flat * (1.0 - 2.0 * u.clamp(0.0, 1.0)));
        let near = Self::near(u);
        self.chord(x) + self.sag * hangs - (self.wing[0] + self.wing[1] * near) * near
    }

    /// How near to the outer end it is in a wing there, from 0 to 1.
    fn near(inward: f64) -> f64 {
        let near = 1.0 - inward.max(0.0) / WING[0];
        0.5 * (near + near.hypot(WING[2]))
    }

    #[must_use]
    pub fn slope(&self, x: f64) -> f64 {
        let step = 0.01 * self.width();
        (self.y(x + step) - self.y(x - step)) / (2.0 * step)
    }

    /// Where on it the nearest place to `p` is, and how far below that it lies.
    #[must_use]
    pub fn foot(&self, p: DVec2) -> (f64, f64) {
        let mut x = p.x;
        for _ in 0..6 {
            let slope = self.slope(x);
            x += (p.x - x + slope * (p.y - self.y(x))) / (1.0 + slope * slope);
        }
        let down = dvec2(-self.slope(x), 1.0).normalize();
        (x, (p - dvec2(x, self.y(x))).dot(down))
    }

    /// Goes down by `ends` at its outer and at its inner end.
    fn lowered(&self, [outer, inner]: [f64; 2]) -> Self {
        let mut line = self.clone();
        let by = if self.outer_left {
            [outer, inner]
        } else {
            [inner, outer]
        };
        for (end, by) in line.ends.iter_mut().zip(by) {
            end.y += by;
        }
        line
    }
}

/// The line that the lids shut to, and how thick the lash lies on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Closure {
    /// As it is, as the eye smiles and as it is sad.
    lines: [Line; 3],
    /// Half of how thick the lash is across the first two, from its outer to its
    /// inner end.
    halves: [Vec<f64>; 2],
    height: f64,
}

impl Closure {
    /// For an eye with its outer corner on the viewer's left if `outer_left`.
    #[must_use]
    pub fn of(eye: &Eye, stroke: Option<&Stroke>, outer_left: bool) -> Self {
        let mut ends = stroke.map_or(eye.corners, |stroke| stroke.ends);
        let (width, height) = (ends[1].x - ends[0].x, eye.opening.h());
        let mut lids = [eye.opening.y0, eye.opening.y1];
        if let Some(stroke) = stroke {
            let [_, upper, lower] = stroke.at(f64::midpoint(ends[0].x, ends[1].x));
            lids = [upper, lower];
            // Of the strands it runs out in, the lowest is its end.
            let inner = &mut ends[usize::from(outer_left)];
            inner.y = inner.y.max(stroke.at(inner.x)[1]);
        }
        let line = Line {
            ends,
            sag: 0.0,
            flat: 0.0,
            wing: [0.0; 2],
            outer_left,
        };
        let line = line.lowered(SINK.map(|by| by * height));
        let level = f64::midpoint(line.ends[0].y, line.ends[1].y);
        let meet = lids[0] + MEET * (lids[1] - lids[0]);
        let sag = (meet - level).clamp(SAG[0] * width, SAG[1] * width);
        let shut = Line {
            sag,
            flat: FLAT,
            ..line.lowered([meet - sag - level; 2])
        };
        let rise = RISE * height;
        let level = lids[0] + TOP * (lids[1] - lids[0]) + rise;
        let outer = usize::from(!outer_left);
        let hangs = SLANT[0] * width + SLANT[1] * (ends[outer].y - ends[1 - outer].y);
        let arch = Line {
            ends: ends.map(|end| dvec2(end.x, level)),
            sag: -rise,
            flat: SKEW,
            wing: [0.0; 2],
            outer_left,
        };
        let arch = arch.lowered([0.5 * hangs, -0.5 * hangs]);
        let [own, drawn] = SHUT_WEIGHT;
        let most = stroke.map_or(0.0, |stroke| 0.5 * (own * width + drawn * stroke.thick));
        // The upper edge bends up to the tip, and the lower one goes straight there.
        let [tip, start] = [0.0, WING[0]].map(|inward| arch.at(inward));
        let half = SWELL * most * arch.slope(tip).hypot(1.0);
        let bends = (arch.y(tip) - arch.y(start) - WING[1] * width).max(0.0);
        let wing = [0.5 * bends + half, 0.5 * bends];
        let smile = Line { wing, ..arch };
        let sad = shut.lowered(DROOP.map(|by| by * height));

        let inward = linspace(0.0, 1.0, PLACES);
        let drawn: Vec<f64> = stroke.map_or_else(
            || vec![1.0; PLACES],
            |stroke| {
                let spine = stroke.spine(outer_left);
                let thick = inward.iter().map(|&inward| 2.0 * spine.half(inward));
                thick.map(|thick| thick / stroke.thick).collect()
            },
        );
        // As thick here and thin there as it is drawn, within bounds, but for a wing that
        // goes up to `from`.
        let halves = |most: f64, from: f64, shares: Vec<f64>| -> Vec<f64> {
            let own = (0..PLACES).map(|i| {
                if inward[i] < from {
                    return 1.0;
                }
                (drawn[i] / shares[i].max(1e-6)).clamp(DRAWN[0], DRAWN[1])
            });
            let own = evened(&own.collect::<Vec<_>>(), EVEN[3]);
            let both = shares.iter().zip(own);
            both.map(|(share, own)| most * share * own).collect()
        };
        let winged = inward.iter().map(|&inward| {
            let near = Line::near(inward);
            let less = (wing[0] - wing[1] * near) * near / half.max(1e-6);
            (1.0 - less).max(0.0) * taper(inward.max(0.3))
        });
        let winged = winged.collect();
        let tapered = inward.iter().map(|&inward| taper(inward)).collect();
        Self {
            halves: [
                halves(most, 0.0, tapered),
                halves(SWELL * most, WING[0], winged),
            ],
            lines: [shut, smile, sad],
            height,
        }
    }

    /// The one it is, or the one it is in a smile.
    #[must_use]
    pub fn line(&self, smiling: bool) -> &Line {
        &self.lines[usize::from(smiling)]
    }

    /// What the hairs on the lash of a smile stand on: its line without the wing, which
    /// would bend them, and from where on that is the same.
    #[must_use]
    pub fn arch(&self) -> (Line, f64) {
        let wing = [0.0; 2];
        let line = self.lines[1].clone();
        (Line { wing, ..line }, WING[0])
    }

    #[must_use]
    pub fn width(&self) -> f64 {
        self.lines[0].width()
    }

    /// How far `x` is from the outer end to the inner one.
    #[must_use]
    pub fn inward(&self, x: f64) -> f64 {
        self.lines[0].inward(x)
    }

    /// To which side its outer end is: -1 on the left and 1 on the right.
    #[must_use]
    pub const fn outward(&self) -> f64 {
        if self.lines[0].outer_left { -1.0 } else { 1.0 }
    }

    #[must_use]
    pub fn y(&self, x: f64) -> f64 {
        self.lines[0].y(x)
    }

    /// An arch over it, `rise` high in heights of the opening.
    #[must_use]
    pub fn over(&self, x: f64, rise: f64) -> f64 {
        let line = &self.lines[0];
        line.chord(x) - rise * self.height * line.arch(x)
    }

    /// `count` places along it.
    #[must_use]
    pub fn places(&self, count: usize) -> Vec<DVec2> {
        let [a, b] = self.lines[0].ends.map(|end| end.x);
        let xs = linspace(a, b, count).into_iter();
        xs.map(|x| dvec2(x, self.y(x))).collect()
    }

    /// Half of how thick the lash is `inward` of its outer end, across the line.
    #[must_use]
    pub fn half(&self, inward: f64, smiling: bool) -> f64 {
        along(&self.halves[usize::from(smiling)], inward)
    }

    /// That where it is thickest.
    #[must_use]
    pub fn most(&self) -> f64 {
        self.halves[0].iter().copied().fold(0.0, f64::max)
    }

    /// Its upper and its lower edge at `x`, `more` out.
    #[must_use]
    pub fn around(&self, x: f64, smiling: bool, more: f64) -> [f64; 2] {
        let line = self.line(smiling);
        let half = self.half(line.inward(x), smiling) + more;
        let across = half * line.slope(x).hypot(1.0);
        [line.y(x) - across, line.y(x) + across]
    }

    /// The upper and the lower edge of the shut lash at `x`.
    #[must_use]
    pub fn edges(&self, x: f64) -> [f64; 2] {
        self.around(x, false, 0.0)
    }

    /// Those of the lash of a smile.
    #[must_use]
    pub fn smile_edges(&self, x: f64) -> [f64; 2] {
        self.around(x, true, 0.0)
    }

    /// Between what the shut lash lies at `x` with its soft edge.
    #[must_use]
    pub fn room(&self, x: f64) -> [f64; 2] {
        self.around(x, false, SOFT * self.most())
    }

    /// Where a place on the shut lash, or beside it, lies on that of a smile.
    #[must_use]
    pub fn smiled(&self, p: DVec2) -> DVec2 {
        // At the very ends neither is thick.
        let x = self.lines[0].at(self.inward(p.x).clamp(0.01, 0.99));
        let [own, thick] = [false, true].map(|smiling| {
            let [top, bottom] = self.around(x, smiling, 0.0);
            bottom - top
        });
        let times = if own > 0.0 { thick / own } else { 1.0 };
        dvec2(p.x, self.lines[1].y(p.x) + times * (p.y - self.y(p.x)))
    }

    /// How much farther down it goes there than the line.
    #[must_use]
    pub fn swells(&self, p: DVec2) -> f64 {
        self.smiled(p).y - p.y - self.mood(p.x, 1.0)
    }

    /// How far down the shut line goes at `x` as the eye smiles, from 0 to 1, or
    /// is sad, from 0 to -1.
    #[must_use]
    pub fn mood(&self, x: f64, mood: f64) -> f64 {
        let to = &self.lines[if mood >= 0.0 { 1 } else { 2 }];
        mood.abs() * (to.y(x) - self.y(x))
    }
}

/// The lower lid of an eye that smiles while it is open.
#[derive(Debug, Clone, PartialEq)]
pub struct Smiling {
    /// How low it hangs as drawn, away from its corners.
    low: f64,
    opening: Rect,
    /// How far it goes up where it does, by x.
    xs: Vec<f64>,
    ups: Vec<f64>,
}

impl Smiling {
    /// How far a smile takes it up in its middle, and how much farther at its ends,
    /// in heights of the opening. It lies level with the head, whichever way the
    /// drawn lid slants.
    pub const RISE: [f64; 2] = [0.085, 0.08];
    /// Below which part of that height it does not bend sharply.
    const SOFT: f64 = 0.045;

    /// Of an eye with its lower lid at `lower` for each x.
    #[must_use]
    pub fn of(lower: impl Fn(f64) -> f64, opening: &Rect) -> Self {
        let middle = 0.35 * opening.w();
        let xs = linspace(opening.cx() - middle, opening.cx() + middle, 25);
        let lows: Vec<f64> = xs.into_iter().map(&lower).collect();
        let mut lid = Self {
            low: percentile(&lows, 70.0),
            opening: *opening,
            xs: linspace(opening.x0, opening.x1, 129),
            ups: Vec::new(),
        };
        let up = |&x: &f64| {
            let by = (lower(x) - lid.y(x)) / opening.h() / Self::SOFT;
            // Zero below zero, and round where it leaves that.
            Self::SOFT * opening.h() * (by.max(0.0) + (-by.abs()).exp().ln_1p())
        };
        lid.ups = lid.xs.iter().map(up).collect();
        lid
    }

    /// Where it goes up to.
    #[must_use]
    pub fn y(&self, x: f64) -> f64 {
        let n = 2.0 * (x - self.opening.cx()) / self.opening.w();
        let [middle, ends] = Self::RISE;
        self.low - self.opening.h() * (middle + ends * n * n)
    }

    /// How far it goes up to there.
    #[must_use]
    pub fn up(&self, x: f64) -> f64 {
        interp(x, &self.xs, &self.ups)
    }

    /// From where to where it does.
    #[must_use]
    pub fn shown(&self) -> Option<[f64; 2]> {
        let least = Self::SOFT * self.opening.h();
        let mut shown = self.xs.iter().zip(&self.ups);
        let mut shown = shown.by_ref().filter(|(_, up)| **up > least);
        let first = shown.next()?;
        Some([*first.0, *shown.last().unwrap_or(first).0])
    }
}

/// How thick a shut lash is `inward` of its outer end, as a share of the most.
fn taper(inward: f64) -> f64 {
    let [at, share] = [0, 1].map(|i| TAPER.map(|point| point[i]));
    interp_smooth(inward, &at, &share)
}

/// What `values` are at a share of the way from the first to the last.
fn along<T: Copy + Add<Output = T> + Mul<f64, Output = T>>(values: &[T], share: f64) -> T {
    let last = values.len() - 1;
    let at = share.clamp(0.0, 1.0) * last as f64;
    let from = (at as usize).min(last - 1);
    let by = at - from as f64;
    values[from] * (1.0 - by) + values[from + 1] * by
}

/// `values` without what is shorter than a `share` of them. Both ends stay.
fn evened(values: &[f64], share: f64) -> Vec<f64> {
    let by = values.len() / 4;
    let wide = gaussian_1d(
        &pad_odd(values, by),
        share * values.len() as f64,
        Edge::Nearest,
    );
    wide[by..by + values.len()].to_vec()
}

/// The middle of a stroke, from its outer to its inner end.
#[derive(Debug, Clone, PartialEq)]
pub struct Spine {
    /// Places as far from one another, and which way it goes on there.
    places: Vec<DVec2>,
    ways: Vec<DVec2>,
    /// Half of how thick the stroke is there.
    halves: Vec<f64>,
    pub long: f64,
}

impl Spine {
    /// What is `above` the place a `share` of the way along it. Past its ends it goes
    /// on straight.
    #[must_use]
    pub fn at(&self, share: f64, above: f64) -> DVec2 {
        let [on, way] = [&self.places, &self.ways].map(|values| along(values, share));
        let past = (share - share.clamp(0.0, 1.0)) * self.long;
        on + past * way - above * down(way)
    }

    #[must_use]
    pub fn half(&self, share: f64) -> f64 {
        along(&self.halves, share)
    }

    /// How far along it the nearest place to `p` is, which is less than 0 or more
    /// than 1 past its ends, and how far above it `p` lies.
    #[must_use]
    pub fn place(&self, p: DVec2) -> [f64; 2] {
        let far: Vec<f64> = self
            .places
            .iter()
            .map(|on| on.distance_squared(p))
            .collect();
        let i = argmin(&far);
        let (by, way) = (p - self.places[i], self.ways[i]);
        let share = i as f64 / (self.places.len() - 1) as f64;
        [share + by.dot(way) / self.long, -by.dot(down(way))]
    }
}

/// Which way is down across a line that goes on that `way`.
fn down(way: DVec2) -> DVec2 {
    way.perp() * way.x.signum()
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
        let mut crest = even(&grey_closing_1d(&top, spike), EVEN[0]);
        for (crest, lid) in crest.iter_mut().zip(&lid) {
            *crest = crest.min(lid - 0.5 * step);
        }
        let slope = gradient(&even(&crest, 0.02), step);
        let middle = (3 * along.len() / 10)..(7 * along.len() / 10);
        let across: Vec<f64> = middle
            .map(|x| (lid[x] - crest[x]) / slope[x].hypot(1.0))
            .collect();
        let thick = median(&across);
        Some(Self {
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

    /// Its middle, for an eye with its outer corner on the viewer's left if
    /// `outer_left`.
    #[must_use]
    pub fn spine(&self, outer_left: bool) -> Spine {
        let count = self.xs.len();
        let edges = || self.crest.iter().zip(&self.lids[0]);
        let tall: Vec<f64> = edges().map(|(crest, lid)| (lid - crest).max(0.0)).collect();
        let middle: Vec<f64> = edges().map(|(a, b)| f64::midpoint(*a, *b)).collect();
        // Where only a strand is left of it, it goes on from where it is thick.
        let weight = |tall: f64| (tall / self.thick).min(1.0).powi(2) + 1e-4;
        let reach = EVEN[1] * (self.xs[count - 1] - self.xs[0]);
        let even = |x: f64| {
            let mut sums = [0.0; 5];
            for ((&at, &y), &tall) in self.xs.iter().zip(&middle).zip(&tall) {
                let by = (at - x) / reach;
                let weight = weight(tall) * (-0.5 * by * by).exp();
                let terms = [1.0, by, by * by, y, y * by];
                for (sum, term) in sums.iter_mut().zip(terms) {
                    *sum += weight * term;
                }
            }
            let [s, sx, sxx, sy, sxy] = sums;
            (sxx * sy - sx * sxy) / (s * sxx - sx * sx).max(1e-12)
        };
        let ys: Vec<f64> = self.xs.iter().map(|&x| even(x)).collect();
        let slopes = gradient(&ys, (self.xs[count - 1] - self.xs[0]) / (count - 1) as f64);
        let halves: Vec<f64> = tall
            .iter()
            .zip(slopes)
            .map(|(tall, slope)| 0.5 * tall / slope.hypot(1.0))
            .collect();
        let mut far = vec![0.0];
        for (x, y) in self.xs.windows(2).zip(ys.windows(2)) {
            far.push(far[far.len() - 1] + (x[1] - x[0]).hypot(y[1] - y[0]));
        }
        let long = far[count - 1];
        let mut at = linspace(0.0, long, PLACES);
        if !outer_left {
            at.reverse();
        }
        let of = |values: &[f64]| {
            at.iter()
                .map(|&at| interp(at, &far, values))
                .collect::<Vec<_>>()
        };
        let places = of(&self.xs).into_iter().zip(of(&ys)).map(DVec2::from);
        let places: Vec<DVec2> = places.collect();
        let ways = (0..PLACES).map(|i| {
            let [from, to] = [i.saturating_sub(1), (i + 1).min(PLACES - 1)];
            (places[to] - places[from]).normalize()
        });
        Spine {
            ways: ways.collect(),
            halves: evened(&of(&halves), EVEN[2]),
            places,
            long,
        }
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
        for width in [0.0, 0.3, 12.0] {
            let scrap = drawn("eyelash-r", |p| {
                (112.0..112.0 + width).contains(&p.x) && (88.0..91.0).contains(&p.y)
            });
            assert_eq!(Stroke::of(&scrap, &opening, &LEVEL), None, "{width}");
        }
    }

    #[test]
    fn an_eye_shuts_near_its_lower_lid_from_end_to_end_of_its_lash() {
        let ([lash, opening], eye) = eye();
        let stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
        for outer_left in [true, false] {
            let closure = Closure::of(&eye, Some(&stroke), outer_left);
            let [_, upper, lower] = stroke.at(125.0);
            near(closure.y(125.0), upper + MEET * (lower - upper), 0.01);
            let line = closure.line(false);
            for (inward, end) in [0.0, 1.0].into_iter().zip(SINK) {
                let x = line.at(inward);
                near(closure.inward(x), inward, 1e-9);
                near(closure.y(x), stroke.ends[0].y + 20.0 * end, 0.8);
            }
            // It hangs through more beside the outer corner than toward the nose.
            let hangs = |inward: f64| {
                let [a, b, at] = [0.0, 1.0, inward].map(|u| closure.y(line.at(u)));
                at - a * (1.0 - inward) - b * inward
            };
            assert!(hangs(0.25) > hangs(0.75) + 0.5 && hangs(0.75) > 0.5);

            let thick = |inward: f64| {
                let x = line.at(inward);
                let [top, bottom] = closure.edges(x);
                near(f64::midpoint(top, bottom), closure.y(x), 1e-9);
                (bottom - top) / closure.line(false).slope(x).hypot(1.0)
            };
            let most = weight(&stroke);
            near(thick(0.4), most, 0.02 * most);
            assert!(thick(0.15) > 0.8 * most && thick(0.75) > 0.7 * most);
            assert!(thick(0.0) < 1e-9 && thick(1.0) < 1e-9);
            // There is room for its soft edge.
            for inward in [0.0, 0.1, 0.5, 1.0] {
                let x = line.at(inward);
                let ([a, b], [high, low]) = (closure.edges(x), closure.room(x));
                assert!(high < a && low > b);
                assert!(a - high < 0.1 * most && low - b < 0.1 * most);
            }
        }
        let bare = Closure::of(&eye, None, true);
        assert_eq!(bare.edges(120.0)[0], bare.y(120.0));
        near(bare.y(125.0), 87.0 + 20.0 * MEET, 1e-9);
    }

    #[test]
    fn a_shut_lash_gets_thinner_without_a_corner() {
        let slope = |from: f64, to: f64| (taper(to) - taper(from)) / (to - from);
        for [at, share] in &TAPER[1..TAPER.len() - 1] {
            near(taper(*at), *share, 1e-9);
            let step = 1e-4;
            near(slope(at - step, *at), slope(*at, at + step), 0.05);
        }
    }

    /// How thick it lies once shut, where it is thickest.
    fn weight(stroke: &Stroke) -> f64 {
        let [own, drawn] = SHUT_WEIGHT;
        own * 44.0 + drawn * stroke.thick
    }

    #[test]
    fn a_shut_lash_is_as_uneven_as_it_is_drawn_within_bounds() {
        let ([_, opening], eye) = eye();
        // How thick it is toward the nose, where the others are 3.
        let halves = |thick: f64| {
            let lash = drawn("eyelash-r", |p| {
                let crest = 85.0 + 10.0 * ((p.x - 125.0) / 22.0).powi(2);
                let thick = if p.x > 133.0 { thick } else { 3.0 };
                (103.0..147.0).contains(&p.x) && (0.0..thick).contains(&(p.y - crest))
            });
            let stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
            let closure = Closure::of(&eye, Some(&stroke), true);
            let share = |inward: f64, smiling: bool| {
                let most = 0.5 * weight(&stroke) * if smiling { SWELL } else { 1.0 };
                closure.half(inward, smiling) / (most * taper(inward))
            };
            [false, true].map(|smiling| [0.4, 0.8].map(|inward| share(inward, smiling)))
        };
        let [plain, thin, heavy] = [3.0, 1.0, 5.0].map(halves);
        for smiling in [0, 1] {
            let [[_, plain], [_, thin], [_, heavy]] =
                [plain, thin, heavy].map(|halves| halves[smiling]);
            assert!(thin < plain && plain < heavy, "{thin} {plain} {heavy}");
            near(thin, DRAWN[0], 0.02);
            near(heavy, DRAWN[1], 0.02);
        }
        near(plain[0][0], 1.0, 0.03);
    }

    #[test]
    fn a_shut_eye_smiles_in_a_level_arch_however_it_slants_while_open() {
        let (_, eye) = eye();
        let width = 36.0;
        let arch = |eye: &Eye, outer_left: bool| {
            let closure = Closure::of(eye, None, outer_left);
            let line = closure.line(true);
            let ys = linspace(0.0, 1.0, 101).into_iter();
            let ys: Vec<f64> = ys.map(|inward| line.y(line.at(inward))).collect();
            let top = (0..101).min_by(|&a, &b| ys[a].total_cmp(&ys[b])).unwrap();
            (top, ys[top], [ys[0], ys[100]])
        };
        for outer_left in [true, false] {
            for slant in [-7.0, 0.0, 7.0] {
                let mut eye = eye.clone();
                eye.corners[usize::from(!outer_left)].y += slant;
                let (top, highest, [outer, inner]) = arch(&eye, outer_left);
                assert!((40..=62).contains(&top), "{slant}: {top}");
                near(highest, 87.0 + 20.0 * TOP, 0.02 * width);
                assert!((outer - inner).abs() < 0.14 * width, "{outer} {inner}");
                assert!(outer.min(inner) > highest + 0.08 * width);
            }
        }
        // A narrow one smiles lower, in an arch that is as much flatter.
        let mut narrow = eye.clone();
        narrow.opening.y0 = 99.0;
        let [(_, wide, [_, a]), (_, highest, [_, b])] = [&eye, &narrow].map(|eye| arch(eye, true));
        assert!(highest > 99.0);
        let hangs = 0.5 * SLANT[0] * width;
        near((b + hangs - highest) / (a + hangs - wide), 8.0 / 20.0, 0.02);
    }

    #[test]
    fn the_lash_of_a_smile_is_no_thinner_where_it_is_steep_and_runs_out_in_a_wing() {
        let ([lash, opening], eye) = eye();
        let stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
        for outer_left in [true, false] {
            let closure = Closure::of(&eye, Some(&stroke), outer_left);
            let line = closure.line(true);
            let edges = |inward: f64| closure.smile_edges(line.at(inward));
            let thick = |inward: f64| {
                let [top, bottom] = edges(inward);
                (bottom - top) / line.slope(line.at(inward)).hypot(1.0)
            };
            let most = SWELL * weight(&stroke);
            for inward in [0.15_f64, 0.2, 0.3, 0.5, 0.8] {
                let share = thick(inward) / (most * taper(inward.max(0.3)));
                let least = DRAWN[0] - 0.02;
                assert!((least..DRAWN[1]).contains(&share), "{inward}: {share}");
            }

            let width = closure.width();
            let [start, tip] = [WING[0], 0.01].map(edges);
            assert!(tip[1] - tip[0] < 0.15 * most);
            near(tip[0] - start[0], WING[1] * width, 0.015 * width);
            // Its lower edge goes straight to the tip, and its upper one in a bend.
            let middle = edges(0.5 * WING[0]);
            near(middle[1], f64::midpoint(start[1], tip[1]), 0.01 * width);
            assert!(middle[0] > f64::midpoint(start[0], tip[0]) + 0.003 * width);

            // Hairs stand on it as if there were none.
            let (arch, from) = closure.arch();
            for inward in [0.0, 0.05, 0.3, 0.6, 1.0] {
                let by = arch.y(line.at(inward)) - line.y(line.at(inward));
                assert_eq!(by > 0.01 * width, inward < from, "{inward}: {by}");
            }

            let on = dvec2(125.0, closure.y(125.0));
            near(closure.swells(on), 0.0, 1e-9);
            assert!(closure.swells(on - DVec2::Y) < 0.0 && closure.swells(on + DVec2::Y) > 0.0);
        }
        // Without a lash there is nothing to get thicker.
        let bare = Closure::of(&eye, None, true);
        near(bare.swells(dvec2(125.0, 90.0)), 0.0, 1e-9);
    }

    #[test]
    fn the_nearest_place_on_a_line_is_found_from_both_sides_of_it() {
        let (_, eye) = eye();
        let closure = Closure::of(&eye, None, true);
        for (smiling, x) in [(false, 110.0), (false, 138.0), (true, 116.0), (true, 139.0)] {
            let line = closure.line(smiling);
            let down = dvec2(-line.slope(x), 1.0).normalize();
            for by in [-3.0, 0.0, 2.0] {
                let (at, below) = line.foot(dvec2(x, line.y(x)) + by * down);
                near(at, x, 0.02);
                near(below, by, 0.02);
            }
        }
    }

    #[test]
    fn a_spine_runs_along_the_middle_of_a_stroke_and_follows_no_strand_at_its_end() {
        let crest = |x: f64| 85.0 + 10.0 * ((x - 125.0) / 22.0).powi(2);
        let ([lash, opening], _) = eye();
        // It runs out in a thin strand that bends up.
        let strand = drawn("eyelash-r", |p| {
            let on = p.y - crest(p.x);
            let out = p.y - crest(145.0) + 0.8 * (p.x - 145.0);
            (103.0..145.0).contains(&p.x) && (0.0..3.0).contains(&on)
                || (145.0..147.0).contains(&p.x) && (0.0..0.7).contains(&out)
        });
        for outer_left in [true, false] {
            let spine = Stroke::of(&lash, &opening, &LEVEL)
                .unwrap()
                .spine(outer_left);
            let places = [0.0, 0.2, 0.5, 0.9, 1.0].map(|share| spine.at(share, 0.0));
            assert_eq!(places[0].x < places[4].x, outer_left);
            for p in &places[1..4] {
                near(p.y, crest(p.x) + 1.5, 0.3);
            }
            let steps = [0.2, 0.4, 0.6, 0.8, 1.0];
            let steps = steps.map(|to| spine.at(to, 0.0).distance(spine.at(to - 0.2, 0.0)));
            for step in steps {
                near(step, 0.2 * spine.long, 0.01 * spine.long);
            }
            near(spine.half(0.5), 1.5, 0.15);
            for (share, above) in [(0.3, 0.0), (0.3, 4.0), (0.7, -2.0), (-0.1, 1.0), (1.1, 1.0)] {
                let [a, b] = spine.place(spine.at(share, above));
                near(a, share, 0.02);
                near(b, above, 0.15);
            }
            assert!(spine.at(0.5, 2.0).y < spine.at(0.5, 0.0).y);

            let spine = Stroke::of(&strand, &opening, &LEVEL)
                .unwrap()
                .spine(outer_left);
            let end = spine.at(if outer_left { 1.0 } else { 0.0 }, 0.0);
            near(end.x, 147.0, 0.5);
            // The strand itself ends at 92.
            assert!(end.y > 93.7, "{end}");
        }
    }

    #[test]
    fn a_smile_pushes_the_lower_lid_up_to_a_flatter_line() {
        let (_, eye) = eye();
        let lower = |x: f64| 107.0 - 8.0 * ((x - 125.0) / 18.0).powi(2);
        let lid = Smiling::of(lower, &eye.opening);
        // It ends up on the line where it hangs below that, and stays elsewhere.
        for x in [121.0, 125.0, 129.0] {
            near(lower(x) - lid.up(x), lid.y(x), 0.15);
        }
        let hangs = |y: &dyn Fn(f64) -> f64| [118.0, 132.0].map(|x| y(125.0) - y(x));
        for (smiling, drawn) in hangs(&|x| lid.y(x)).into_iter().zip(hangs(&lower)) {
            assert!(smiling > 0.0 && smiling < 0.3 * drawn, "{smiling} {drawn}");
        }
        for x in [107.5, 142.5] {
            assert!(lower(x) < lid.y(x) && lid.up(x) < 0.15, "{}", lid.up(x));
        }
        let [from, to] = lid.shown().unwrap();
        assert!(from > 114.0 && from < 118.0 && to > 132.0 && to < 136.0);
        // One that hangs lower on one side ends up as level.
        let slanted = Smiling::of(|x| lower(x).max(107.0) + 0.1 * (x - 125.0), &eye.opening);
        near(slanted.y(118.0), slanted.y(132.0), 1e-9);
        assert_eq!(
            Smiling::of(|_| 87.0, &eye.opening).shown().map(|_| ()),
            Some(())
        );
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
            let hangs = |end: f64| (at(end, -1.0) - at(end, 0.0)) / h;
            assert!(hangs(outer) > 0.1 && hangs(outer) > hangs(inner) + 0.1);
            for x in [107.0, 125.0, 143.0] {
                near(closure.mood(x, 0.0), 0.0, 1e-9);
                near(closure.mood(x, 0.5), 0.5 * closure.mood(x, 1.0), 1e-9);
            }
        }
    }
}
