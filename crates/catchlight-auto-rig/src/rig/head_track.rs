//! Follows the face through the head graph's views: where the head's fields
//! leave a piece of it short of where the graph draws it, the rig adds the
//! difference. Each feature, the jaw line and the back of the head move as
//! measured once in each view; the skin takes a share of the pieces nearest
//! it, and the hair is pushed out where the skull would show past it.

use std::ops::Range;

use glam::{DMat2, DMat3, DVec2, DVec3, dvec2};

use super::fields::{self, Feature, Tuning};
use super::frame::Anchors;
use super::layers::Layer;
use crate::face_landmarks::POINTS;
use crate::headgraph::{Pose, Silhouette, View};
use crate::ops::math::{least_squares, median, smoothstep};

/// The landmarks of the jaw line, and of each part that moves as one with
/// what kind of feature it is.
const OUTLINE: Range<usize> = 0..5;
const PARTS: [(Range<usize>, Feature); 6] = [
    (5..8, Feature::Brow),
    (8..11, Feature::Brow),
    (11..17, Feature::Eye),
    (17..23, Feature::Eye),
    (23..24, Feature::Nose),
    (24..28, Feature::Mouth),
];
/// Each part's mirror image among [`PARTS`].
const MIRROR_PART: [usize; 6] = [1, 0, 3, 2, 4, 5];
/// The longest correction, in eye spans.
const MOST: f64 = 0.4;
/// The most a part's correction may stretch, squash or turn it.
const BEND: f64 = 0.3;
/// How far a part's stretch costs as much as its landmarks' misses, in eye
/// spans: a part only a few landmarks long mostly moves whole.
const STIFF: f64 = 0.15;
/// An eye's six landmarks carry its tilt, lean, width and height, so it
/// takes its whole fitted shape, held only enough to stay solvable when the
/// views show few of them.
const EYE_STIFF: f64 = 0.02;
const EYE_BEND: f64 = 0.5;
/// A place this far from its piece's motion, in eye spans, counts half.
const NOISE: f64 = 0.08;
/// How far the skin's share of a piece reaches, as a share of the face's half
/// width, beyond which the correction fades.
const REACH: f64 = 0.6;
/// How sharply a piece holds the skin right at it, in eye spans.
const HOLD: f64 = 0.05;
/// The skull's outline is read at these shares of the way from its top down
/// to the ears' tops, above which the drawn outline is the skull's own.
const RIM: [f64; 4] = [0.2, 0.45, 0.7, 0.9];
/// The ball's outline is read again at these shares of the way from the
/// ears' tops to their lobes, on the side the head turns from.
const LOW_RIM: [f64; 3] = [0.25, 0.6, 0.95];
/// The share of the hair's rest thickness over the skull a turned or nodded
/// head keeps.
const HAIR_KEEP: f64 = 0.3;
/// The longest correction of the skull's outline, in eye spans.
const RIM_MOST: f64 = 0.5;
/// How far around a predicted outline the drawn one is looked for, as a share
/// of the face's half width.
const RIM_LOOK: f64 = 0.5;
/// What a correction is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follow {
    /// The skin as the face's pieces move it.
    Skin,
    /// The face: its top on the ball, the rest on the skin.
    Shell,
    /// The back of the head, moving as one piece.
    Ball,
    /// Between the skin and the ball, as the ears sit.
    Ear,
    /// The hair, pushed out where the skull would show past it.
    Hair,
    /// A feature of a kind, which moves as one piece with the part of its kind
    /// nearest it.
    Feature(Feature),
}

/// A piece's correction in one view: `shift + bend (p - centre)`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Motion {
    shift: DVec2,
    bend: DMat2,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            shift: DVec2::ZERO,
            bend: DMat2::ZERO,
        }
    }
}

impl Motion {
    fn at(&self, offset: DVec2) -> DVec2 {
        self.shift + self.bend * offset
    }

    // Limit stretch in the most affected direction while preserving the
    // relative bend along both axes.
    fn limit_bend(mut self, most: f64) -> Self {
        let gram = self.bend.transpose() * self.bend;
        let half = f64::midpoint(gram.x_axis.x, gram.y_axis.y);
        let widest = (half + (half * half - gram.determinant()).max(0.0).sqrt()).sqrt();
        if widest > most {
            self.bend *= most / widest;
        }
        self
    }

    /// The motion seen in a mirror.
    fn flipped(self) -> Self {
        let mirror = DMat2::from_diagonal(dvec2(-1.0, 1.0));
        Self {
            shift: flip(self.shift),
            bend: mirror * self.bend * mirror,
        }
    }

    fn mean(self, other: Self) -> Self {
        Self {
            shift: (self.shift + other.shift) / 2.0,
            bend: (self.bend + other.bend) * 0.5,
        }
    }

    fn plus(self, other: Self) -> Self {
        Self {
            shift: self.shift + other.shift,
            bend: self.bend + other.bend,
        }
    }
}

/// How each piece moves past its fields in one view, where the view shows it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Moves {
    parts: [Option<Motion>; PARTS.len()],
    jaw: Option<Motion>,
    ball: Option<Motion>,
}

impl Moves {
    fn flipped(&self) -> Self {
        Self {
            parts: std::array::from_fn(|part| self.parts[MIRROR_PART[part]].map(Motion::flipped)),
            jaw: self.jaw.map(Motion::flipped),
            ball: self.ball.map(Motion::flipped),
        }
    }

    /// Each piece this view lacks taken from `other`.
    fn or(self, other: &Self) -> Self {
        Self {
            parts: std::array::from_fn(|part| self.parts[part].or(other.parts[part])),
            jaw: self.jaw.or(other.jaw),
            ball: self.ball.or(other.ball),
        }
    }

    /// A turned and nodded view's pieces where it shows none, as its turn
    /// and its nod move them apart.
    fn joined(turn: &Self, nod: &Self) -> Self {
        let both = |a: Option<Motion>, b: Option<Motion>| Some(a?.plus(b?));
        Self {
            parts: std::array::from_fn(|part| both(turn.parts[part], nod.parts[part])),
            jaw: both(turn.jaw, nod.jaw),
            ball: both(turn.ball, nod.ball),
        }
    }
}

/// A place on the skull's rest outline, the way out of the head there, and
/// how thick the hair lies over it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rim {
    at: DVec2,
    out: DVec2,
    hair: f64,
    /// Which side the rim is on, left or right; none at the crown.
    side: Option<bool>,
    /// Whether the rim is beside the ears, where only the side the head
    /// turns from shows the skull.
    low: bool,
}

/// The correction at each of the graph's nine views, on the roll-aligned
/// canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    /// Indexed by yaw then pitch, each from -1.
    moves: [[Moves; 3]; 3],
    centres: [DVec2; PARTS.len()],
    /// The landmarks at rest.
    rest: Vec<DVec2>,
    /// The jaw line at rest, and its middle.
    jaw: [DVec2; OUTLINE.end],
    jaw_centre: DVec2,
    ball_centre: DVec2,
    /// The face's half width.
    half: f64,
    cranium: fields::Cranium,
    /// The rows between which the face leaves the ball for the skin.
    crown: (f64, f64),
    pub(super) forehead: Forehead,
    /// The skull's rest outline, and how far out each view pushes the hair
    /// there so the skull keeps under it.
    rims: Vec<DVec2>,
    pushes: [[Vec<DVec2>; 3]; 3],
    span: f64,
}

/// The kind of feature a landmark marks; `None` on the jaw line.
pub(super) const fn feature(point: usize) -> Option<Feature> {
    match point {
        5..=10 => Some(Feature::Brow),
        11..=22 => Some(Feature::Eye),
        23 => Some(Feature::Nose),
        24..=27 => Some(Feature::Mouth),
        _ => None,
    }
}

const fn flip(v: DVec2) -> DVec2 {
    dvec2(-v.x, v.y)
}

/// How far a landmark is drawn from where its own field carries it, and how
/// far that is trusted.
#[derive(Debug, Clone, Copy, Default)]
struct Seen {
    miss: DVec2,
    trust: f64,
}

type Marks = [Option<Seen>; POINTS];

/// The landmarks of `view` as corrections at its cell's pose, before the
/// head's placement.
fn seen(a: &Anchors, rest: &[DVec2], view: &View, t: &Tuning) -> Marks {
    let Pose { yaw, pitch } = view.cell;
    std::array::from_fn(|point| {
        let (at, trust) = view.points[point]?;
        let wanted = a.roll.to_aligned(at);
        let mut q = wanted;
        for _ in 0..4 {
            q = wanted - fields::head_placement(a, q, yaw, pitch, t);
        }
        let p = rest[point];
        let field = feature(point).map_or_else(
            || fields::crowned(a, p, yaw, pitch, t),
            |kind| fields::feature(a, kind, p, yaw, pitch, t),
        );
        Some(Seen {
            miss: q - p - field,
            trust,
        })
    })
}

/// The motion that best carries a piece's places, given as their offset from
/// its centre, their miss and trust, with outlying ones counting less; `None`
/// without any.
fn affine(points: &[(DVec2, DVec2, f64)], span: f64, (stiff, most): (f64, f64)) -> Option<Motion> {
    let mut weights: Vec<f64> = points.iter().map(|&(.., w)| w).collect();
    let mut motion = None;
    for _ in 0..3 {
        let total: f64 = weights.iter().sum();
        if total <= 0.0 {
            break;
        }
        let mut normal = DMat3::from_diagonal(DVec3::new(0.0, 1.0, 1.0) * stiff * stiff * total);
        let (mut bx, mut by) = (DVec3::ZERO, DVec3::ZERO);
        for (&(at, wanted, _), &w) in points.iter().zip(&weights) {
            let row = DVec3::new(1.0, at.x / span, at.y / span);
            normal += DMat3::from_cols(row * row.x, row * row.y, row * row.z) * w;
            bx += row * wanted.x * w;
            by += row * wanted.y * w;
        }
        let inverse = normal.inverse();
        let (x, y) = (inverse * bx, inverse * by);
        let fitted = Motion {
            shift: dvec2(x.x, y.x),
            bend: DMat2::from_cols(dvec2(x.y, y.y), dvec2(x.z, y.z)) / span,
        };
        for (&(at, wanted, trust), w) in points.iter().zip(&mut weights) {
            let miss = (fitted.at(at) - wanted).length() / (NOISE * span);
            *w = trust / (1.0 + miss * miss);
        }
        motion = Some(fitted);
    }
    Some(motion?.limit_bend(most))
}

/// The motion that best moves each of a ball's outline places, given as its
/// place from the ball's centre, the way out there and how far out it is
/// drawn, with outlying ones counting less. A place only says how far its
/// outline moved out: sliding along the outline is free.
fn across_outline(points: &[(DVec2, DVec2, f64)], span: f64) -> Motion {
    let rows: Vec<[f64; 6]> = points
        .iter()
        .map(|&(at, out, _)| {
            let at = at / span;
            [
                out.x,
                out.y,
                out.x * at.x,
                out.y * at.x,
                out.x * at.y,
                out.y * at.y,
            ]
        })
        .collect();
    let mut weights = vec![1.0; points.len()];
    let mut motion = Motion::default();
    for _ in 0..3 {
        let total: f64 = weights.iter().sum();
        // Each unknown is held a little, so what the outline leaves open
        // stays still; the bend as firmly as a part's.
        let hold = [1e-3, 1e-3, STIFF, STIFF, STIFF, STIFF];
        let columns: Vec<Vec<f64>> = (0..6)
            .map(|k| {
                let mut column: Vec<f64> = rows
                    .iter()
                    .zip(&weights)
                    .map(|(row, w)| row[k] * w.sqrt())
                    .collect();
                column.extend((0..6).map(|j| if j == k { hold[k] * total.sqrt() } else { 0.0 }));
                column
            })
            .collect();
        let mut target: Vec<f64> = points
            .iter()
            .zip(&weights)
            .map(|(&(.., far), w)| far * w.sqrt())
            .collect();
        target.resize(points.len() + 6, 0.0);
        let x = &least_squares(&columns, &[target], 1e-12)[0];
        motion = Motion {
            shift: dvec2(x[0], x[1]),
            bend: DMat2::from_cols(dvec2(x[2], x[3]), dvec2(x[4], x[5])) / span,
        };
        for (&(at, out, far), w) in points.iter().zip(&mut weights) {
            let miss = (out.dot(motion.at(at)) - far) / (NOISE * span);
            *w = 1.0 / (1.0 + miss * miss);
        }
    }
    motion.limit_bend(BEND)
}

fn centre(points: impl Iterator<Item = DVec2>) -> DVec2 {
    let (sum, count) = points.fold((DVec2::ZERO, 0.0), |(sum, n), p| (sum + p, n + 1.0));
    sum / f64::max(count, 1.0)
}

/// Which of the graph's three columns or rows `v` lies between, and how far
/// toward each.
fn between(v: f64) -> [(usize, f64); 2] {
    let v = v.clamp(-1.0, 1.0);
    [(1, 1.0 - v.abs()), (if v < 0.0 { 0 } else { 2 }, v.abs())]
}

/// Where the ears begin, below which the drawn outline is not the skull's.
fn skull_low(a: &Anchors) -> f64 {
    let ears: Vec<f64> = a.ears.values().map(|ear| ear.y0).collect();
    if ears.is_empty() {
        a.eye_y
    } else {
        ears.iter().sum::<f64>() / ears.len() as f64
    }
}

/// The ball's rest outline: its top, then the left and right sides at each
/// of [`RIM`]'s heights above the ears and [`LOW_RIM`]'s beside them.
fn rims(a: &Anchors) -> Vec<Rim> {
    let (top, low) = (a.face.y0, skull_low(a));
    let cranium = fields::Cranium::of(a);
    let lobe = a
        .ears
        .values()
        .map(|ear| ear.y1)
        .reduce(f64::max)
        .unwrap_or(low);
    let mut out = vec![Rim {
        at: dvec2(a.cx, top),
        out: dvec2(0.0, -1.0),
        hair: (top - a.crown_y).max(0.0),
        side: None,
        low: false,
    }];
    let heights = RIM
        .iter()
        .map(|share| (top + share * (low - top), false))
        .chain(
            LOW_RIM
                .iter()
                .map(|share| (low + share * (lobe - low), true)),
        );
    for (y, beside) in heights {
        for left in [true, false] {
            let half = |y: f64| a.head_outline.half(left, y).min(cranium.half(left, y));
            let step = 0.02 * a.ry;
            let slope = (half(y + step) - half(y - step)) / (2.0 * step);
            let sign = if left { -1.0 } else { 1.0 };
            out.push(Rim {
                at: dvec2(a.cx + sign * half(y), y),
                out: dvec2(sign, -slope).normalize_or(dvec2(sign, 0.0)),
                hair: (a.outline.half(left, y) - half(y)).max(0.0),
                side: Some(left),
                low: beside,
            });
        }
    }
    out
}

/// The rim whose middle view tells how the rest picture's skull is drawn
/// against the graph's at `rim`: beside the ears the middle view draws the
/// ear, so the lowest rim above them on its side stands in.
fn reference(rims: &[Rim], rim: usize) -> usize {
    if !rims[rim].low {
        return rim;
    }
    rims.iter()
        .enumerate()
        .filter(|(_, other)| !other.low && other.side == rims[rim].side)
        .max_by(|(_, a), (_, b)| a.at.y.total_cmp(&b.at.y))
        .map_or(rim, |(index, _)| index)
}

/// How far out along `out` from `from` the drawn head ends, nearest `from`.
fn drawn_edge(a: &Anchors, silhouette: &Silhouette, from: DVec2, out: DVec2) -> Option<f64> {
    let step = 0.01 * a.rx;
    let steps = (RIM_LOOK * a.rx / step) as i32;
    let covers = |t: f64| silhouette.covers(a.roll.to_canvas(from + out * t));
    (-steps..steps)
        .map(|i| f64::from(i) * step)
        .filter(|&t| covers(t) && !covers(t + step))
        .map(|t| t + step / 2.0)
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(super) struct Forehead {
    drop: f64,
    pinch: f64,
}

impl Forehead {
    pub(super) fn offset(self, a: &Anchors, p: DVec2) -> DVec2 {
        let brow = fields::crown_rows(a).1;
        let t = ((brow - p.y) / (brow - a.face.y0).max(1.0)).clamp(0.0, 1.0);
        dvec2(
            (a.cx - p.x) * self.pinch * smoothstep(t),
            self.drop * t * t * (2.0 - t),
        )
    }
}

impl Track {
    // The motion fit measures *changes* relative to the middle view. Use
    // the middle view itself to fit the bare scalp in its rest frame.
    pub(crate) fn fit_forehead(&mut self, a: &Anchors, face: &Layer, guide: &Silhouette) {
        let top = dvec2(a.cx, a.face.y0);
        let height = fields::crown_rows(a).1 - top.y;
        if guide.clipped_top() || height <= 1.0 {
            return;
        }
        let Some(edge) = drawn_edge(a, guide, top, -DVec2::Y) else {
            return;
        };
        if -edge < 0.01 * a.rx {
            return;
        }
        self.forehead.drop = (-edge).min(0.4 * height);
        // Fit one smooth taper to several cross-sections. The height
        // correction alone can leave a round scalp wide at the temples.
        let mut pinches = Vec::new();
        for t in [0.55, 0.62, 0.69, 0.76, 0.83] {
            let p = top + DVec2::Y * (height * (1.0 - t));
            let q = p + self.forehead.offset(a, p);
            let half = |out: DVec2| {
                let width = (1..=250)
                    .rev()
                    .map(|i| f64::from(i) * a.rx * 0.005)
                    .find(|&w| face.sample(a.roll.to_canvas(p + out * w)) >= 0.5)?;
                let shift = drawn_edge(a, guide, q + out * width, out)?;
                (width > 0.3 * a.rx).then_some((width, shift))
            };
            if let (Some((l, dl)), Some((r, dr))) = (half(-DVec2::X), half(DVec2::X)) {
                pinches.push(-(dl + dr) / ((l + r) * smoothstep(t)));
            }
        }
        if pinches.len() >= 3 {
            self.forehead.pinch = median(&pinches).clamp(0.0, 0.25);
        }
    }

    /// How much a piece `far` from `p` counts there: all of it at the piece,
    /// fading to nothing well past [`REACH`].
    fn weight(&self, far: f64) -> f64 {
        1.0 / (far * far + (HOLD * self.span).powi(2))
    }

    /// The skin's correction in one view: each piece's own at `p`, weighted
    /// by how near `p` lies to it, fading where none is near.
    fn skin(&self, moves: &Moves, p: DVec2) -> DVec2 {
        let near = |points: Range<usize>| {
            let far = points.map(|point| p.distance(self.rest[point]));
            far.fold(f64::MAX, f64::min)
        };
        let jaw = self.jaw.windows(2).map(|line| {
            let along = (p - line[0]).dot(line[1] - line[0]) / line[0].distance_squared(line[1]);
            p.distance(line[0].lerp(line[1], along.clamp(0.0, 1.0)))
        });
        let pieces = PARTS
            .iter()
            .zip(&moves.parts)
            .zip(self.centres)
            .map(|(((points, _), motion), centre)| (near(points.clone()), *motion, centre))
            .chain([(jaw.fold(f64::MAX, f64::min), moves.jaw, self.jaw_centre)]);
        let mut radius = HOLD * self.span;
        // Without a skull outline, a large vertical correction needs room
        // to fade between the jaw and the features above it during a nod.
        if moves.ball.is_none() {
            for part in moves.parts.iter().chain([&moves.jaw]).flatten() {
                radius = radius.max(part.shift.y.abs());
            }
        }
        let weight = |far: f64| 1.0 / (far * far + radius * radius);
        let mut total = weight(REACH * self.half);
        let mut sum = DVec2::ZERO;
        // A piece the views do not show counts for nothing, not as still.
        for (far, motion, centre) in pieces {
            let Some(motion) = motion else { continue };
            let w = weight(far);
            sum += w * motion.at(p - centre).clamp_length_max(MOST * self.span);
            total += w;
        }
        sum / total
    }

    // The side can widen independently, but both drawings must nod together.
    // Blending a second vertical displacement out over the short lobe-to-jaw
    // distance can turn a whole row of the skull inside out.
    fn skull_share(&self, follow: Follow, p: DVec2, yaw: f64) -> DVec2 {
        let crown = fields::on_ball_between(self.crown, p.y);
        if follow == Follow::Shell {
            return DVec2::splat(crown);
        }
        let from = -yaw.signum() * (p.x - self.ball_centre.x) / self.half;
        let above = self.cranium.above_lobe(p.y);
        let side = smoothstep(from / 0.3 + 0.5) * (yaw.abs() * 3.0).min(1.0) * above;
        let share = dvec2(crown.max(side), crown);
        if follow == Follow::Ear {
            share * fields::EAR_SWING
        } else {
            share
        }
    }

    /// Each part of `kind`'s share at `p`, the nearest taking nearly all.
    fn shares(&self, kind: Feature, p: DVec2) -> Vec<(usize, f64)> {
        let near: Vec<(usize, f64)> = PARTS
            .iter()
            .enumerate()
            .filter(|(_, (_, of))| *of == kind)
            .map(|(part, _)| {
                let far = p.distance(self.centres[part]) / (0.25 * self.span);
                (part, -far * far)
            })
            .collect();
        let most = near.iter().map(|&(_, w)| w).fold(f64::MIN, f64::max);
        let weights: Vec<(usize, f64)> = near
            .iter()
            .map(|&(part, w)| (part, (w - most).exp()))
            .collect();
        let total: f64 = weights.iter().map(|&(_, w)| w).sum();
        weights
            .into_iter()
            .map(|(part, w)| (part, w / total))
            .collect()
    }

    /// The correction to `follow`'s field at `p` on the roll-aligned canvas,
    /// with the head `yaw` and `pitch` of the way to its full turn and nod.
    #[must_use]
    pub fn at(&self, follow: Follow, p: DVec2, yaw: f64, pitch: f64) -> DVec2 {
        let shares = match follow {
            Follow::Feature(kind) => self.shares(kind, p),
            _ => Vec::new(),
        };
        let mut out = DVec2::ZERO;
        for (column, across) in between(yaw) {
            for (row, down) in between(pitch) {
                let share = across * down;
                if share == 0.0 || (column, row) == (1, 1) {
                    continue;
                }
                let moves = &self.moves[column][row];
                let correction = match follow {
                    Follow::Skin => self.skin(moves, p),
                    Follow::Shell | Follow::Ball | Follow::Ear => {
                        let skin = self.skin(moves, p);
                        moves.ball.map_or(skin, |ball| {
                            let delta = ball.at(p - self.ball_centre) - skin;
                            skin + delta * self.skull_share(follow, p, yaw)
                        })
                    }
                    Follow::Hair => {
                        let pushes = &self.pushes[column][row];
                        let mut total = self.weight(REACH * self.half);
                        let mut sum = DVec2::ZERO;
                        for (rim, push) in self.rims.iter().zip(pushes) {
                            let w = self.weight(p.distance(*rim));
                            sum += w * *push;
                            total += w;
                        }
                        sum / total
                    }
                    Follow::Feature(_) => shares
                        .iter()
                        .map(|&(part, w)| {
                            let motion = moves.parts[part].unwrap_or_default();
                            w * motion
                                .at(p - self.centres[part])
                                .clamp_length_max(MOST * self.span)
                        })
                        .sum(),
                };
                out += share * correction;
            }
        }
        out
    }
}

/// How the face's pieces move in `views` beyond what `t` carries them at
/// their cells' poses, from `rest`, the head's landmarks on the canvas, and
/// how the skull's outline moves from where `middle` draws it; `None` without
/// the eyes. A view `misdrawn` is left out.
#[must_use]
pub fn track(
    a: &Anchors,
    rest: &[DVec2; POINTS],
    views: &[View],
    misdrawn: &[bool],
    middle: Option<&Silhouette>,
    t: &Tuning,
) -> Option<Track> {
    let rest: Vec<DVec2> = rest.iter().map(|&p| a.roll.to_aligned(p)).collect();
    let span = centre(rest[11..17].iter().copied()).distance(centre(rest[17..23].iter().copied()));
    if span.is_nan() || span <= 1e-6 || views.is_empty() {
        return None;
    }
    let centres = PARTS.map(|(part, _)| centre(part.map(|p| rest[p])));
    let jaw_centre = centre(OUTLINE.map(|p| rest[p]));
    let rims = rims(a);
    let ball_centre = dvec2(a.cx, centre(rims.iter().map(|rim| rim.at)).y);
    // How far past where its field carries it a view draws the ball at each
    // rim, as the rim's offset, the rest picture's own rim for the middle.
    // A view's outline is read where `ahead`, the ball's motion so far,
    // carries each rim.
    let past =
        |silhouette: &Silhouette, yaw: f64, pitch: f64, ahead: Motion| -> Vec<Option<DVec2>> {
            rims.iter()
                .map(|rim| {
                    let turned_from = rim.side == Some(yaw > 0.0) && yaw != 0.0;
                    if rim.low && !turned_from && (yaw, pitch) != (0.0, 0.0) {
                        return None;
                    }
                    let base = rim.at + fields::ball(a, rim.at, yaw, pitch, t);
                    let placed = base + fields::head_placement(a, base, yaw, pitch, t);
                    let ahead = ahead.at(rim.at - ball_centre);
                    let edge = drawn_edge(a, silhouette, placed + ahead, rim.out)?;
                    Some(rim.out * (edge + rim.out.dot(ahead)))
                })
                .collect()
        };
    let middle = middle.map(|s| past(s, 0.0, 0.0, Motion::default()));
    let mut moves: [[Option<Moves>; 3]; 3] = Default::default();
    for (view, _) in views
        .iter()
        .zip(misdrawn)
        .filter(|(_, misdrawn)| !**misdrawn)
    {
        let marks = seen(a, &rest, view, t);
        let index = |v: f64| (v.round().clamp(-1.0, 1.0) + 1.0) as usize;
        let parts = std::array::from_fn(|index| {
            let (part, _) = &PARTS[index];
            let shown: Vec<_> = part
                .clone()
                .filter_map(|p| Some((p, marks[p]?)))
                .map(|(p, s)| (rest[p] - centres[index], s.miss, s.trust))
                .collect();
            let bend = if PARTS[index].1 == Feature::Eye {
                (EYE_STIFF, EYE_BEND)
            } else {
                (STIFF, BEND)
            };
            affine(&shown, span, bend)
        });
        let jaw: Vec<_> = OUTLINE
            .filter_map(|p| Some((rest[p] - jaw_centre, marks[p]?.miss, marks[p]?.trust)))
            .collect();
        let jaw = affine(&jaw, span, (STIFF, BEND));
        // The rest picture's skull may be drawn smaller than the graph's, cut
        // off by its hair; only how the outline moves from the middle view
        // counts.
        // A drawn outline only tells how far it moved out at each rim, so the
        // ball's motion is fitted to that alone. It is read again where that
        // motion carries the rims: a rim read off the curve's crest where the
        // view draws the head beside it would read as a drop.
        let ball = view
            .silhouette
            .as_ref()
            .zip(middle.as_ref())
            .and_then(|(s, middle)| {
                let mut ball = None;
                for _ in 0..3 {
                    let seen: Vec<_> =
                        past(s, view.cell.yaw, view.cell.pitch, ball.unwrap_or_default())
                            .iter()
                            .enumerate()
                            .filter_map(|(rim, own)| {
                                let reference = reference(&rims, rim);
                                let middle =
                                    rims[rim].out * middle[reference]?.dot(rims[reference].out);
                                let moved =
                                    (own.as_ref()? - middle).clamp_length_max(RIM_MOST * span);
                                Some((
                                    rims[rim].at - ball_centre,
                                    rims[rim].out,
                                    moved.dot(rims[rim].out),
                                ))
                            })
                            .collect();
                    if seen.is_empty() {
                        return None;
                    }
                    ball = Some(across_outline(&seen, span));
                }
                ball
            });
        moves[index(view.cell.yaw)][index(view.cell.pitch)] = Some(Moves { parts, jaw, ball });
    }
    let mut mirrored = moves;
    for (column, row) in (0..3).flat_map(|c| (0..3).map(move |r| (c, r))) {
        let mirror = moves[2 - column][row].map(|m| m.flipped());
        mirrored[column][row] = match (moves[column][row], mirror) {
            // A head's outline is symmetric and one reading of it is noisy,
            // so the jaw and the ball move as the mean of a view and its
            // mirror.
            (Some(own), Some(mirror)) => {
                let mean = |a: Option<Motion>, b: Option<Motion>| match (a, b) {
                    (Some(a), Some(b)) => Some(a.mean(b)),
                    (a, b) => a.or(b),
                };
                Some(Moves {
                    jaw: mean(own.jaw, mirror.jaw),
                    ball: mean(own.ball, mirror.ball),
                    ..own.or(&mirror)
                })
            }
            (own, mirror) => own.or(mirror),
        };
    }
    let mut out = [[Moves::default(); 3]; 3];
    for (column, row) in (0..3).flat_map(|c| (0..3).map(move |r| (c, r))) {
        if (column, row) == (1, 1) {
            continue;
        }
        let own = mirrored[column][row].unwrap_or_default();
        out[column][row] = match (mirrored[column][1], mirrored[1][row]) {
            (Some(turn), Some(nod)) if column != 1 && row != 1 => {
                own.or(&Moves::joined(&turn, &nod))
            }
            _ => own,
        };
    }
    // The front and back hair together cover the ball: where neither keeps
    // enough over it, both move out.
    let mut pushes: [[Vec<DVec2>; 3]; 3] = Default::default();
    for (column, row) in (0..3).flat_map(|c| (0..3).map(move |r| (c, r))) {
        if (column, row) == (1, 1) {
            pushes[column][row] = vec![DVec2::ZERO; rims.len()];
            continue;
        }
        let (yaw, pitch) = (column as f64 - 1.0, row as f64 - 1.0);
        let ball = out[column][row].ball.unwrap_or_default();
        pushes[column][row] = rims
            .iter()
            .map(|rim| {
                let skull = fields::ball(a, rim.at, yaw, pitch, t) + ball.at(rim.at - ball_centre);
                let hair = [true, false]
                    .map(|front| rim.out.dot(fields::hair(a, rim.at, yaw, pitch, front, t)));
                let short =
                    rim.out.dot(skull) - hair[0].max(hair[1]) - (1.0 - HAIR_KEEP) * rim.hair;
                rim.out * short.max(0.0)
            })
            .collect();
    }
    let jaw_points: [DVec2; OUTLINE.end] = std::array::from_fn(|point| rest[point]);
    Some(Track {
        moves: out,
        centres,
        rest,
        jaw: jaw_points,
        jaw_centre,
        ball_centre,
        half: a.rx,
        cranium: fields::Cranium::of(a),
        crown: fields::crown_rows(a),
        forehead: Forehead::default(),
        rims: rims.iter().map(|rim| rim.at).collect(),
        pushes,
        span,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Grid;
    use crate::rig::frame::{self, tests::portrait};
    use crate::rig::head_fit::tests::{rest, views};

    struct Case {
        a: Anchors,
        rest: [DVec2; POINTS],
        views: Vec<View>,
        t: Tuning,
    }

    impl Case {
        fn new() -> Self {
            let a = frame::measure(&portrait()).unwrap();
            let t = fields::single_image_tuning(&a);
            let rest = rest(&a);
            let views = views(&a, &rest, &t);
            Self { a, rest, views, t }
        }

        /// Draws `points` a further `by` aligned units in the view turned
        /// `yaw` and nodded `pitch`.
        fn moved(mut self, yaw: f64, pitch: f64, points: Range<usize>, by: DVec2) -> Self {
            let roll = self.a.roll;
            let view = self
                .views
                .iter_mut()
                .find(|v| v.cell == Pose { yaw, pitch })
                .unwrap();
            for point in points {
                if let Some((at, _)) = &mut view.points[point] {
                    *at = roll.to_canvas(roll.to_aligned(*at) + by);
                }
            }
            self
        }

        fn track(&self) -> Track {
            self.track_with(None)
        }

        fn track_with(&self, middle: Option<&Silhouette>) -> Track {
            let kept = vec![false; self.views.len()];
            track(&self.a, &self.rest, &self.views, &kept, middle, &self.t).unwrap()
        }

        fn aligned(&self, point: usize) -> DVec2 {
            self.a.roll.to_aligned(self.rest[point])
        }

        fn span(&self) -> f64 {
            self.track().span
        }
    }

    fn close(a: DVec2, b: DVec2, within: f64) {
        assert!(a.distance(b) <= within, "{a} != {b}");
    }

    #[test]
    fn views_the_fields_already_match_add_nothing() {
        let case = Case::new();
        let track = case.track();
        for point in 0..POINTS {
            let p = case.aligned(point);
            for (yaw, pitch) in [(1.0, 0.0), (-1.0, 1.0), (0.5, -0.5)] {
                close(track.at(Follow::Skin, p, yaw, pitch), DVec2::ZERO, 1e-6);
                close(
                    track.at(Follow::Feature(Feature::Eye), p, yaw, pitch),
                    DVec2::ZERO,
                    1e-6,
                );
            }
        }
    }

    #[test]
    fn an_eye_drawn_further_is_followed_by_it_and_the_skin_under_it() {
        let by = dvec2(4.0, -2.0);
        let case = Case::new().moved(1.0, 0.0, 11..17, by);
        let track = case.track();
        let eye = centre((11..17).map(|p| case.aligned(p)));
        let other = centre((17..23).map(|p| case.aligned(p)));
        let at = |follow, p, yaw, pitch| track.at(follow, p, yaw, pitch);
        let eyes = Follow::Feature(Feature::Eye);
        close(at(eyes, eye, 1.0, 0.0), by, 0.05);
        close(at(eyes, other, 1.0, 0.0), DVec2::ZERO, 0.05);
        for point in 11..17 {
            close(at(Follow::Skin, case.aligned(point), 1.0, 0.0), by, 0.3);
        }
        close(at(eyes, eye, 0.5, 0.0), by / 2.0, 0.05);
        close(at(eyes, eye, 1.0, 1.0), DVec2::ZERO, 1e-9);
        // The mirror view draws its own eyes where the fields put them.
        close(at(eyes, other, -1.0, 0.0), DVec2::ZERO, 0.05);
    }

    #[test]
    fn an_eye_drawn_taller_and_tilted_takes_that_shape() {
        let mut case = Case::new();
        let roll = case.a.roll;
        let (sin, cos) = 8f64.to_radians().sin_cos();
        let shape = DMat2::from_cols(dvec2(cos, sin), dvec2(-sin, cos))
            * DMat2::from_diagonal(dvec2(1.0, 1.15));
        let view = case
            .views
            .iter_mut()
            .find(|v| {
                v.cell
                    == Pose {
                        yaw: 1.0,
                        pitch: 0.0,
                    }
            })
            .unwrap();
        let drawn: Vec<DVec2> = (11..17)
            .map(|p| roll.to_aligned(view.points[p].unwrap().0))
            .collect();
        let middle = centre(drawn.iter().copied());
        let moved: Vec<DVec2> = drawn
            .iter()
            .map(|&p| (shape - DMat2::IDENTITY) * (p - middle))
            .collect();
        for (point, by) in (11..17).zip(&moved) {
            let (at, _) = view.points[point].as_mut().unwrap();
            *at = roll.to_canvas(roll.to_aligned(*at) + *by);
        }
        let track = case.track();
        for (point, by) in (11..17).zip(moved) {
            let found = track.at(Follow::Feature(Feature::Eye), case.aligned(point), 1.0, 0.0);
            close(found, by, 0.15 * by.length() + 0.05);
        }
    }

    #[test]
    fn rest_is_left_alone() {
        let case = Case::new().moved(1.0, 1.0, 0..POINTS, dvec2(5.0, 5.0));
        let track = case.track();
        for point in 0..POINTS {
            let p = case.aligned(point);
            assert_eq!(track.at(Follow::Skin, p, 0.0, 0.0), DVec2::ZERO);
            assert_eq!(
                track.at(Follow::Feature(Feature::Mouth), p, 0.0, 0.0),
                DVec2::ZERO
            );
        }
    }

    #[test]
    fn one_wild_landmark_neither_drags_its_part_nor_tears_the_skin() {
        let case = Case::new().moved(-1.0, 0.0, 12..13, dvec2(400.0, 0.0));
        let track = case.track();
        let span = case.span();
        let eye = centre((11..17).map(|p| case.aligned(p)));
        let moved = track.at(Follow::Feature(Feature::Eye), eye, -1.0, 0.0);
        assert!(moved.length() < 0.1 * span, "{moved}");
        for point in 0..POINTS {
            let p = case.aligned(point);
            assert!(track.at(Follow::Skin, p, -1.0, 0.0).length() <= MOST * span + 1e-9);
        }
    }

    #[test]
    fn a_missing_view_takes_its_mirror() {
        let by = dvec2(3.0, 1.0);
        let mut case = Case::new().moved(-1.0, 0.0, 23..24, by);
        case.views.retain(|v| {
            v.cell
                != Pose {
                    yaw: 1.0,
                    pitch: 0.0,
                }
        });
        let track = case.track();
        let nose = case.aligned(23);
        close(
            track.at(Follow::Feature(Feature::Nose), nose, -1.0, 0.0),
            by,
            0.05,
        );
        close(
            track.at(Follow::Feature(Feature::Nose), nose, 1.0, 0.0),
            dvec2(-by.x, by.y),
            0.05,
        );
    }

    #[test]
    fn a_misdrawn_view_gives_way_to_its_mirror() {
        let by = dvec2(3.0, 1.0);
        let case = Case::new().moved(-1.0, 0.0, 23..24, by);
        let right = Pose {
            yaw: 1.0,
            pitch: 0.0,
        };
        let misdrawn: Vec<bool> = case.views.iter().map(|view| view.cell == right).collect();
        let track = track(&case.a, &case.rest, &case.views, &misdrawn, None, &case.t).unwrap();
        close(
            track.at(Follow::Feature(Feature::Nose), case.aligned(23), 1.0, 0.0),
            dvec2(-by.x, by.y),
            0.05,
        );
    }

    /// A head drawn as an oval about the face, `wider` further out on the
    /// right and `taller` further up.
    fn oval(a: &Anchors, wider: f64, taller: f64) -> Silhouette {
        let (w, h) = (
            (a.cx + 4.0 * a.rx) as usize,
            (a.chin_y + 2.0 * a.ry) as usize,
        );
        let head = Grid::from_fn(h, w, |y, x| {
            let (x, y) = (x as f64 + 0.5 - a.cx, y as f64 + 0.5 - a.cy);
            let rx = a.rx * 1.05 + if x > 0.0 { wider } else { 0.0 };
            let ry = if y < 0.0 {
                a.cy - a.face.y0 + taller
            } else {
                a.ry * 1.2
            };
            (x / rx).powi(2) + (y / ry).powi(2) < 1.0
        });
        Silhouette::new(head, dvec2(1.0, 0.0), DVec2::ZERO)
    }

    fn drawn(case: &mut Case, yaw: f64, wider: f64, taller: f64) -> Silhouette {
        let view = case
            .views
            .iter_mut()
            .find(|v| v.cell == Pose { yaw, pitch: 0.0 })
            .unwrap();
        view.silhouette = Some(oval(&case.a, wider, taller));
        oval(&case.a, 0.0, 0.0)
    }

    #[test]
    fn a_skull_drawn_wider_on_the_side_turned_from_swells_the_ball_there() {
        let mut plain = Case::new();
        let middle = drawn(&mut plain, -1.0, 0.0, 0.0);
        let mut wide = Case::new();
        let by = 0.2 * wide.a.rx;
        drawn(&mut wide, -1.0, by, 0.0);
        let at = |case: &Case, middle: &Silhouette, left: bool| {
            let track = case.track_with(Some(middle));
            let a = &case.a;
            let y = a.eye_y;
            let half = a.head_outline.half(left, y);
            let p = dvec2(a.cx + if left { -half } else { half }, y);
            (
                track.at(Follow::Ball, p, -1.0, 0.0),
                track.at(Follow::Skin, p, -1.0, 0.0),
            )
        };
        let gained = at(&wide, &middle, false).0.x - at(&plain, &middle, false).0.x;
        assert!(gained > 0.4 * by, "{gained} of {by}");
        let (ball, skin) = at(&wide, &middle, true);
        close(ball, skin, 1e-6);
    }

    #[test]
    fn a_nod_keeps_the_side_and_face_together_as_the_ear_meets_the_jaw() {
        let case = Case::new();
        let mut track = case.track();
        let a = &case.a;
        let skull = track.cranium;
        let height = skull.lobe - skull.waist;
        assert!(height > 0.0);
        // The guide puts the side of the head well below the face. A
        // separate vertical correction would reverse the rows by the lobe.
        for column in [1, 2] {
            track.moves[column][2].ball = Some(Motion {
                shift: dvec2(-0.1 * a.rx, 2.0 * height),
                ..Motion::default()
            });
        }
        let mut previous = f64::NEG_INFINITY;
        for i in 0..=12 {
            let y = skull.waist + height * f64::from(i) / 12.0;
            let p = dvec2(a.cx - 0.8 * a.rx, y);
            let side = track.at(Follow::Ball, p, 0.5, 1.0);
            let front = track.at(Follow::Shell, p, 0.5, 1.0);
            assert_eq!(side.y, front.y);
            if i == 0 {
                assert!(side.x < front.x);
            }
            let posed = y + fields::ball(a, p, 0.5, 1.0, &case.t).y + side.y;
            assert!(posed > previous);
            previous = posed;
        }
    }

    #[test]
    fn a_crown_drawn_lower_lowers_the_ball_as_far() {
        let mut case = Case::new();
        let by = 0.2 * case.a.rx;
        let middle = drawn(&mut case, 1.0, 0.0, -by);
        let track = case.track_with(Some(&middle));
        let crown = dvec2(case.a.cx, case.a.face.y0);
        let lowered = track.at(Follow::Ball, crown, 1.0, 0.0).y;
        assert!(lowered > 0.7 * by, "{lowered} of {by}");
    }

    #[test]
    fn an_outline_drawn_where_the_fields_put_it_moves_no_ball() {
        let places: Vec<_> = (0..8)
            .map(|i| {
                let angle = f64::from(i) * std::f64::consts::FRAC_PI_4;
                let out = dvec2(angle.cos(), angle.sin());
                (out * 30.0, out, 0.0)
            })
            .collect();
        assert_eq!(across_outline(&places, 20.0), Motion::default());
        let moved: Vec<_> = places
            .iter()
            .map(|&(at, out, _)| (at, out, out.dot(dvec2(2.0, -3.0))))
            .collect();
        close(across_outline(&moved, 20.0).shift, dvec2(2.0, -3.0), 1e-4);
    }

    #[test]
    fn without_a_drawn_head_the_shell_is_the_skin() {
        let case = Case::new().moved(1.0, 0.0, 11..17, dvec2(3.0, 0.0));
        let track = case.track();
        for point in 0..POINTS {
            let p = case.aligned(point);
            close(
                track.at(Follow::Shell, p, 1.0, 0.0),
                track.at(Follow::Skin, p, 1.0, 0.0),
                1e-6,
            );
        }
    }

    #[test]
    fn hair_moves_out_where_a_taller_skull_would_show_past_it() {
        let mut case = Case::new();
        // Hair a few pixels thick over the crown.
        case.a.crown_y = case.a.face.y0 - 3.0;
        let taller = 0.4 * case.a.rx;
        let middle = drawn(&mut case, 1.0, 0.0, taller);
        let track = case.track_with(Some(&middle));
        let crown = dvec2(case.a.cx, case.a.face.y0);
        let pushed = track.at(Follow::Hair, crown, 1.0, 0.0);
        assert!(pushed.y < -0.05 * case.a.ry, "{pushed}");
        close(track.at(Follow::Hair, crown, 0.0, 0.0), DVec2::ZERO, 1e-9);
    }

    #[test]
    fn one_outline_point_drawn_off_alone_moves_the_jaw_less() {
        let by = dvec2(0.0, 6.0);
        let case = Case::new().moved(1.0, 0.0, 1..2, by);
        let track = case.track();
        let alone = track.at(Follow::Skin, case.aligned(1), 1.0, 0.0);
        assert!(alone.y > 0.05 * by.y && alone.y < 0.3 * by.y, "{alone}");
        let next = track.at(Follow::Skin, case.aligned(2), 1.0, 0.0);
        assert!(next.y > 0.05 * by.y, "{next}");
    }

    /// A seeded stream of numbers in -1..1.
    struct Seeded(u64);

    impl Seeded {
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 11) as f64 / (1u64 << 52) as f64 - 1.0
        }
    }

    /// The graph's views spoilt in one of four ways, by `seed`.
    fn spoilt(kind: usize, seed: u64) -> Case {
        // A graph the fields alone do not match, turned and nodded further.
        let mut case = Case::new();
        let drawn = Tuning {
            turn_degrees: 1.3 * case.t.turn_degrees,
            nod_degrees: 2.0 * case.t.nod_degrees,
            ..case.t.clone()
        };
        case.views = views(&case.a, &case.rest, &drawn);
        let mut random = Seeded(seed);
        let span = case.span();
        let roll = case.a.roll;
        match kind {
            0 => {
                for view in &mut case.views {
                    for (at, _) in view.points.iter_mut().flatten() {
                        let by = dvec2(random.next(), random.next()) * 0.05 * span;
                        *at = roll.to_canvas(roll.to_aligned(*at) + by);
                    }
                }
            }
            1 => {
                for view in &mut case.views {
                    for point in &mut view.points {
                        if random.next() < -0.6 {
                            *point = None;
                        }
                    }
                }
            }
            2 => {
                let gone = ((random.next() + 1.0) * 4.0) as usize % case.views.len();
                case.views.remove(gone);
            }
            _ => {
                let one = ((random.next() + 1.0) * 4.0) as usize % case.views.len();
                let point = ((random.next() + 1.0) * 14.0) as usize % POINTS;
                let angle = random.next() * std::f64::consts::PI;
                let by = dvec2(angle.cos(), angle.sin()) * span;
                if let Some((at, _)) = &mut case.views[one].points[point] {
                    *at = roll.to_canvas(roll.to_aligned(*at) + by);
                }
            }
        }
        case
    }

    /// How many of forty spoilt graphs, over a grid of face points at 25
    /// keys, move the rest, correct past the cap, or squash the face below
    /// a tenth of its area.
    fn stress() -> [usize; 3] {
        let mut failed = [0; 3];
        let keys = [-1.0, -0.5, 0.0, 0.5, 1.0];
        for (kind, seed) in (0..4).flat_map(|kind| (1..=10).map(move |seed| (kind, seed))) {
            let case = spoilt(kind, seed);
            let track = case.track();
            let (a, t, span) = (&case.a, &case.t, track.span);
            let eyes = [11..17, 17..23].map(|eye| centre(eye.map(|q| case.aligned(q))));
            let mut bad = [false; 3];
            for (yaw, pitch) in keys.iter().flat_map(|&y| keys.map(|p| (y, p))) {
                for (i, j) in (0..9).flat_map(|i| (0..9).map(move |j| (i, j))) {
                    let p = dvec2(
                        a.cx + (f64::from(i) / 4.0 - 1.0) * 0.85 * a.rx,
                        a.face.y0 + f64::from(j) / 8.0 * (a.chin_y - a.face.y0),
                    );
                    let eye = eyes.iter().any(|eye| p.distance(*eye) < 0.5 * span);
                    let follow = if eye {
                        Follow::Feature(Feature::Eye)
                    } else {
                        Follow::Shell
                    };
                    let moved = |q: DVec2| {
                        let field = if eye {
                            fields::feature(a, Feature::Eye, q, yaw, pitch, t)
                        } else {
                            fields::crowned(a, q, yaw, pitch, t)
                        };
                        q + field + track.at(follow, q, yaw, pitch)
                    };
                    let fix = track.at(follow, p, yaw, pitch);
                    let h = 0.5;
                    let dx = (moved(p + dvec2(h, 0.0)) - moved(p - dvec2(h, 0.0))) / (2.0 * h);
                    let dy = (moved(p + dvec2(0.0, h)) - moved(p - dvec2(0.0, h))) / (2.0 * h);
                    bad[0] |= (yaw, pitch) == (0.0, 0.0) && fix != DVec2::ZERO;
                    bad[1] |= fix.length() > MOST * span + 1e-9;
                    bad[2] |= DMat2::from_cols(dx, dy).determinant() < 0.1;
                }
            }
            for (failed, bad) in failed.iter_mut().zip(bad) {
                *failed += usize::from(bad);
            }
        }
        failed
    }

    #[test]
    fn spoilt_graphs_neither_move_the_rest_nor_fold_the_face() {
        assert_eq!(stress(), [0; 3]);
    }
}
