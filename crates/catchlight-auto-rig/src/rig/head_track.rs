//! Follows each part of the face through the head graph's views: where the
//! head's fields leave a landmark short of where the graph draws it, the rig
//! adds the difference. A feature moves as one piece; the skin follows the
//! landmarks smoothly between them, so the features keep their place on it.
//! The bald head's drawn outline moves the skull the same way, and the hair
//! is pushed out where the skull would show past it.

use std::ops::Range;

use glam::{DMat2, DMat3, DVec2, DVec3, dvec2};

use super::fields::{self, Feature, Tuning};
use super::frame::Anchors;
use super::head_fit::{Silhouette, View};
use crate::face_landmarks::{PAIRS, POINTS};
use crate::ops::math::{least_squares, smoothstep};

/// The landmarks of each part that moves as one, the face outline first,
/// and what kind of feature each other part is.
const OUTLINE: Range<usize> = 0..5;
const PARTS: [(Range<usize>, Feature); 6] = [
    (5..8, Feature::Brow),
    (8..11, Feature::Brow),
    (11..17, Feature::Eye),
    (17..23, Feature::Eye),
    (23..24, Feature::Nose),
    (24..28, Feature::Mouth),
];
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
/// A landmark this far from its part's motion, in eye spans, counts half.
const NOISE: f64 = 0.08;
/// A landmark's pull on the skin around it reaches this far, as a share of
/// the face's half width.
const REACH: f64 = 0.6;
/// Where the landmarks' pull adds to less than this, the correction fades.
const FADE: f64 = 0.1;
/// How much a landmark's mirror image in the mirrored view counts against it.
const MIRROR: f64 = 0.3;
const SMOOTH: f64 = 1e-3;
/// How many places between each two of the outline's landmarks carry its
/// correction.
const JAW: usize = 3;
/// The skull's outline is read at these shares of the way from its top down
/// to the ears' tops, above which the drawn outline is the skull's own.
const RIM: [f64; 4] = [0.2, 0.45, 0.7, 0.9];
/// The ball's outline is read again at these shares of the way from the
/// ears' tops to their lobes, on the side the head turns from.
const LOW_RIM: [f64; 3] = [0.25, 0.6, 0.95];
/// The longest correction of the skull's outline, in eye spans.
const RIM_MOST: f64 = 0.5;
/// How far around a predicted outline the drawn one is looked for, as a share
/// of the face's half width.
const RIM_LOOK: f64 = 0.5;
/// The share of the hair's rest thickness over the skull a turned or nodded
/// head keeps.
const HAIR_KEEP: f64 = 0.3;
/// The least reach of a feature's hold on the skin under it, in eye spans.
const SIZE: f64 = 0.15;

/// What a correction is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follow {
    /// The skin as the face's landmarks move it.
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

/// A part's correction in one view: `shift + bend (p - centre)`.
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

/// A correction spread smoothly from a few sites, in each of the nine views.
#[derive(Debug, Clone, PartialEq)]
struct Spread {
    sites: Vec<DVec2>,
    reach: f64,
    /// Each site's weight, indexed by yaw then pitch, each from -1.
    weights: [[Vec<DVec2>; 3]; 3],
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
    skin: Spread,
    /// How the ball moves past its fields in each view, about `ball_centre`.
    ball: [[Motion; 3]; 3],
    ball_centre: DVec2,
    /// The face's half width.
    half: f64,
    /// The rows of the ears' middle and lobes.
    ears: (f64, f64),
    /// The rows between which the face leaves the ball for the skin.
    crown: (f64, f64),
    hair: Spread,
    centres: [DVec2; PARTS.len()],
    /// How far from its centre each part carries the skin with it.
    sizes: [f64; PARTS.len()],
    span: f64,
    parts: [[[Motion; PARTS.len()]; 3]; 3],
}

const fn feature(point: usize) -> Option<Feature> {
    match point {
        5..=10 => Some(Feature::Brow),
        11..=22 => Some(Feature::Eye),
        23 => Some(Feature::Nose),
        24..=27 => Some(Feature::Mouth),
        _ => None,
    }
}

fn partner(point: usize) -> usize {
    PAIRS
        .iter()
        .find_map(|&(a, b)| match point {
            _ if a == point => Some(b),
            _ if b == point => Some(a),
            _ => None,
        })
        .unwrap_or(point)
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

/// The landmarks of `view` as corrections, before the head's placement, and
/// how far an unplaced view is taken to be drawn off its place.
fn seen(a: &Anchors, rest: &[DVec2], view: &View, t: &Tuning) -> (Marks, DVec2) {
    let (yaw, pitch) = (view.yaw, view.pitch);
    let mut out: Marks = std::array::from_fn(|point| {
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
    });
    if view.placed {
        return (out, DVec2::ZERO);
    }
    let (mut sum, mut total) = (DVec2::ZERO, 0.0);
    for s in out.iter().flatten() {
        sum += s.miss * s.trust;
        total += s.trust;
    }
    let mean = sum / total.max(f64::MIN_POSITIVE);
    for s in out.iter_mut().flatten() {
        s.miss -= mean;
    }
    (out, mean)
}

/// The motion that best carries a part's landmarks, given as their place
/// from its centre, their miss and trust, with outlying ones counting less.
fn affine(points: &[(DVec2, DVec2, f64)], span: f64, kind: Feature) -> Motion {
    let (stiff, most) = if kind == Feature::Eye {
        (EYE_STIFF, EYE_BEND)
    } else {
        (STIFF, BEND)
    };
    let mut weights: Vec<f64> = points.iter().map(|&(.., w)| w).collect();
    let mut motion = Motion::default();
    for _ in 0..3 {
        let total: f64 = weights.iter().sum();
        let mut normal = DMat3::from_diagonal(DVec3::new(0.0, 1.0, 1.0) * stiff * stiff * total);
        let (mut bx, mut by) = (DVec3::ZERO, DVec3::ZERO);
        for (&(at, wanted, _), &w) in points.iter().zip(&weights) {
            let row = DVec3::new(1.0, at.x / span, at.y / span);
            normal += DMat3::from_cols(row * row.x, row * row.y, row * row.z) * w;
            bx += row * wanted.x * w;
            by += row * wanted.y * w;
        }
        if normal.determinant().abs() < 1e-12 {
            break;
        }
        let inverse = normal.inverse();
        let (x, y) = (inverse * bx, inverse * by);
        motion = Motion {
            shift: dvec2(x.x, y.x),
            bend: DMat2::from_cols(dvec2(x.y, y.y), dvec2(x.z, y.z)) / span,
        };
        for (&(at, wanted, trust), w) in points.iter().zip(&mut weights) {
            let miss = (motion.shift + motion.bend * at - wanted).length() / (NOISE * span);
            *w = trust / (1.0 + miss * miss);
        }
    }
    let gram = motion.bend.transpose() * motion.bend;
    let half = f64::midpoint(gram.x_axis.x, gram.y_axis.y);
    let widest = (half + (half * half - gram.determinant()).max(0.0).sqrt()).sqrt();
    if widest > most {
        motion.bend *= most / widest;
    }
    motion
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
            let miss = (out.dot(motion.shift + motion.bend * at) - far) / (NOISE * span);
            *w = 1.0 / (1.0 + miss * miss);
        }
    }
    let gram = motion.bend.transpose() * motion.bend;
    let half = f64::midpoint(gram.x_axis.x, gram.y_axis.y);
    let widest = (half + (half * half - gram.determinant()).max(0.0).sqrt()).sqrt();
    if widest > BEND {
        motion.bend *= BEND / widest;
    }
    motion
}

fn centre(points: impl Iterator<Item = DVec2>) -> DVec2 {
    let (sum, count) = points.fold((DVec2::ZERO, 0.0), |(sum, n), p| (sum + p, n + 1.0));
    sum / f64::max(count, 1.0)
}

/// Each feature landmark moved as its part moves in one view; the outline's
/// as seen, eased toward its neighbours' so no one point pulls the jaw alone.
fn steadied(seen: &Marks, rest: &[DVec2], span: f64) -> Marks {
    let mut out = [None; POINTS];
    for point in OUTLINE {
        let near = [point.wrapping_sub(1), point + 1]
            .into_iter()
            .filter(|n| OUTLINE.contains(n))
            .filter_map(|n| seen[n]);
        out[point] = seen[point].map(|own| {
            let (sum, weight) = near.fold((own.miss * 2.0, 2.0), |(sum, weight), s| {
                (sum + s.miss, weight + 1.0)
            });
            Seen {
                miss: sum / weight,
                ..own
            }
        });
    }
    for (part, kind) in &PARTS {
        let shown: Vec<(usize, Seen)> = part.clone().filter_map(|p| Some((p, seen[p]?))).collect();
        if shown.is_empty() {
            continue;
        }
        let middle = centre(shown.iter().map(|&(p, _)| rest[p]));
        let fitted: Vec<_> = shown
            .iter()
            .map(|&(p, s)| (rest[p] - middle, s.miss, s.trust))
            .collect();
        let motion = affine(&fitted, span, *kind);
        let trust = shown.iter().map(|(_, s)| s.trust).sum::<f64>() / part.len() as f64;
        for point in part.clone() {
            out[point] = Some(Seen {
                miss: motion.shift + motion.bend * (rest[point] - middle),
                trust,
            });
        }
    }
    out
}

/// The view seen in a mirror.
fn flipped(view: &Marks) -> Marks {
    std::array::from_fn(|point| {
        view[partner(point)].map(|s| Seen {
            miss: flip(s.miss),
            ..s
        })
    })
}

/// A view's landmarks steadied by the mirror view's, so a landmark the view
/// misses takes its mirror's. An eye keeps the shape its own view draws.
fn mirrored(own: &Marks, other: &Marks) -> Marks {
    let mirror = flipped(other);
    std::array::from_fn(|point| match (own[point], mirror[point]) {
        (Some(a), Some(_)) if feature(point) == Some(Feature::Eye) => Some(a),
        (Some(a), Some(b)) => {
            let b_trust = b.trust * MIRROR;
            let total = (a.trust + b_trust).max(f64::MIN_POSITIVE);
            Some(Seen {
                miss: (a.miss * a.trust + b.miss * b_trust) / total,
                trust: a.trust,
            })
        }
        (one, other) => one.or(other),
    })
}

/// Which of the graph's three columns or rows `v` lies between, and how far
/// toward each.
fn between(v: f64) -> [(usize, f64); 2] {
    let v = v.clamp(-1.0, 1.0);
    [(1, 1.0 - v.abs()), (if v < 0.0 { 0 } else { 2 }, v.abs())]
}

impl Spread {
    fn pulls(&self, p: DVec2) -> Vec<f64> {
        let mut pulls: Vec<f64> = self
            .sites
            .iter()
            .map(|site| (-(p - *site).length_squared() / (2.0 * self.reach * self.reach)).exp())
            .collect();
        let total: f64 = pulls.iter().sum::<f64>() + FADE;
        for pull in &mut pulls {
            *pull /= total;
        }
        pulls
    }

    fn view(&self, pulls: &[f64], column: usize, row: usize) -> DVec2 {
        let weights = &self.weights[column][row];
        pulls.iter().zip(weights).map(|(k, w)| *w * *k).sum()
    }

    /// The spread that takes each of `values` at its site, in each view.
    fn solve(sites: Vec<DVec2>, reach: f64, values: &[[Vec<DVec2>; 3]; 3]) -> Self {
        let mut spread = Self {
            sites,
            reach,
            weights: Default::default(),
        };
        let count = spread.sites.len();
        let pulls: Vec<Vec<f64>> = spread
            .sites
            .iter()
            .map(|&site| spread.pulls(site))
            .collect();
        let columns: Vec<Vec<f64>> = (0..count)
            .map(|site| {
                let mut column: Vec<f64> = pulls.iter().map(|row| row[site]).collect();
                column.extend(
                    (0..count).map(|other| if other == site { SMOOTH.sqrt() } else { 0.0 }),
                );
                column
            })
            .collect();
        let mut targets = Vec::new();
        for view in values.iter().flatten() {
            for axis in [0, 1] {
                let mut target: Vec<f64> = view.iter().map(|v| v[axis]).collect();
                target.resize(2 * count, 0.0);
                targets.push(target);
            }
        }
        let solved = least_squares(&columns, &targets, f64::EPSILON * count as f64);
        for (weights, pair) in spread.weights.iter_mut().flatten().zip(solved.chunks(2)) {
            *weights = pair[0]
                .iter()
                .zip(&pair[1])
                .map(|(&x, &y)| dvec2(x, y))
                .collect();
        }
        spread.weights[1][1].fill(DVec2::ZERO);
        spread
    }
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

/// The same place on the rim's other side.
fn across(rims: &[Rim], rim: usize) -> usize {
    let own = &rims[rim];
    rims.iter()
        .position(|other| other.at.y == own.at.y && other.side != own.side)
        .unwrap_or(rim)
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
fn drawn_edge(
    a: &Anchors,
    silhouette: &Silhouette,
    from: DVec2,
    out: DVec2,
    offset: DVec2,
) -> Option<f64> {
    let step = 0.01 * a.rx;
    let steps = (RIM_LOOK * a.rx / step) as i32;
    let covers = |t: f64| silhouette.covers(a.roll.to_canvas(from + out * t + offset));
    (-steps..steps)
        .map(|i| f64::from(i) * step)
        .filter(|&t| covers(t) && !covers(t + step))
        .map(|t| t + step / 2.0)
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
}

impl Track {
    /// How far each feature under `p` carries the skin there whole, so the
    /// skin keeps with its features.
    fn holds(&self, p: DVec2) -> Vec<(usize, f64)> {
        let mut under: Vec<(usize, f64)> = (0..PARTS.len())
            .map(|part| {
                let far = p.distance(self.centres[part]) / self.sizes[part];
                (part, 1.0 - smoothstep(far - 1.0))
            })
            .collect();
        let total: f64 = under.iter().map(|&(_, w)| w).sum();
        if total > 1.0 {
            for (_, w) in &mut under {
                *w /= total;
            }
        }
        under
    }

    /// The ball's move as one piece.
    fn whole(&self, p: DVec2, yaw: f64, pitch: f64) -> DVec2 {
        let mut out = DVec2::ZERO;
        for (column, across) in between(yaw) {
            for (row, down) in between(pitch) {
                let motion = self.ball[column][row];
                out += across * down * (motion.shift + motion.bend * (p - self.ball_centre));
            }
        }
        out
    }

    fn moved(&self, part: usize, p: DVec2, column: usize, row: usize) -> DVec2 {
        let motion = self.parts[column][row][part];
        motion.shift + motion.bend * (p - self.centres[part])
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
        match follow {
            Follow::Ear => {
                let skin = self.at(Follow::Skin, p, yaw, pitch);
                return skin + (self.at(Follow::Ball, p, yaw, pitch) - skin) * fields::EAR_SWING;
            }
            Follow::Shell => {
                let skin = self.at(Follow::Skin, p, yaw, pitch);
                let on = fields::on_ball_between(self.crown, p.y);
                return skin + (self.whole(p, yaw, pitch) - skin) * on;
            }
            Follow::Ball => {
                let out = self.whole(p, yaw, pitch);
                // The ball shows behind the face only at its crown and on the
                // side the head turns from, above the ears' lobes; elsewhere
                // it keeps behind the face's edge, which rides the skin.
                let from = -yaw.signum() * (p.x - self.ball_centre.x) / self.half;
                let (waist, lobe) = self.ears;
                let above = 1.0 - smoothstep((p.y - waist) / (lobe - waist).max(1.0));
                let shows = fields::on_ball_between(self.crown, p.y)
                    .max(smoothstep(from / 0.3 + 0.5) * (yaw.abs() * 3.0).min(1.0) * above);
                let skin = self.at(Follow::Skin, p, yaw, pitch);
                return skin + (out - skin) * shows;
            }
            _ => {}
        }
        let spread = match follow {
            Follow::Hair => Some(&self.hair),
            Follow::Feature(_) => None,
            _ => Some(&self.skin),
        };
        let mut out = DVec2::ZERO;
        let mut pulls = None;
        let mut weights = None;
        for (column, across) in between(yaw) {
            for (row, down) in between(pitch) {
                let share = across * down;
                if share == 0.0 || (column, row) == (1, 1) {
                    continue;
                }
                out += share
                    * match (follow, spread) {
                        (Follow::Feature(kind), _) => {
                            let shares = weights.get_or_insert_with(|| self.shares(kind, p));
                            shares
                                .iter()
                                .map(|&(part, w)| w * self.moved(part, p, column, row))
                                .sum::<DVec2>()
                        }
                        (_, Some(spread)) => {
                            let pulls = pulls.get_or_insert_with(|| spread.pulls(p));
                            let spread_out = spread.view(pulls, column, row);
                            if follow == Follow::Hair {
                                spread_out
                            } else {
                                let holds = weights.get_or_insert_with(|| self.holds(p));
                                holds.iter().fold(spread_out, |out, &(part, w)| {
                                    out + (self.moved(part, p, column, row) - spread_out) * w
                                })
                            }
                        }
                        (_, None) => DVec2::ZERO,
                    };
            }
        }
        out
    }
}

/// How the face's parts move in `views` beyond what `t` carries them, from
/// `rest`, the head's landmarks on the canvas, and how the skull's outline
/// moves from where `middle` draws it; `None` without the eyes.
#[must_use]
pub fn track(
    a: &Anchors,
    rest: &[DVec2; POINTS],
    views: &[View],
    middle: Option<&Silhouette>,
    t: &Tuning,
) -> Option<Track> {
    let rest: Vec<DVec2> = rest.iter().map(|&p| a.roll.to_aligned(p)).collect();
    let span = centre(rest[11..17].iter().copied()).distance(centre(rest[17..23].iter().copied()));
    if span.is_nan() || span <= 1e-6 || views.is_empty() {
        return None;
    }
    let index = |v: f64| (v.round().clamp(-1.0, 1.0) + 1.0) as usize;
    let mut drawn: [[Option<Marks>; 3]; 3] = Default::default();
    let mut outlines: [[Option<(&Silhouette, DVec2)>; 3]; 3] = Default::default();
    outlines[1][1] = middle.map(|s| (s, DVec2::ZERO));
    for view in views {
        let (marks, offset) = seen(a, &rest, view, t);
        let (column, row) = (index(view.yaw), index(view.pitch));
        drawn[column][row] = Some(steadied(&marks, &rest, span));
        outlines[column][row] = view.silhouette.as_ref().map(|s| (s, offset));
    }
    let mut steady = drawn;
    for column in [0, 1, 2] {
        for row in [0, 1, 2] {
            steady[column][row] = match (&drawn[column][row], &drawn[2 - column][row]) {
                (Some(own), Some(other)) => Some(mirrored(own, other)),
                (None, Some(other)) => Some(flipped(other)),
                (own, None) => *own,
            };
        }
    }
    let most = MOST * span;
    let at = |column: usize, row: usize, point: usize| -> Option<DVec2> {
        if (column, row) == (1, 1) {
            return Some(DVec2::ZERO);
        }
        Some(
            steady[column][row].as_ref()?[point]?
                .miss
                .clamp_length_max(most),
        )
    };
    let mut values: [[Vec<DVec2>; 3]; 3] = Default::default();
    for (column, values) in values.iter_mut().enumerate() {
        for (row, values) in values.iter_mut().enumerate() {
            *values = (0..POINTS)
                .map(|point| {
                    at(column, row, point)
                        .or_else(|| {
                            Some(
                                (at(column, 1, point)? + at(1, row, point)?).clamp_length_max(most),
                            )
                        })
                        .unwrap_or(DVec2::ZERO)
                })
                .collect();
        }
    }
    let centres = PARTS.map(|(part, _)| centre(part.map(|p| rest[p])));
    let sizes = std::array::from_fn(|index| {
        let (part, _) = &PARTS[index];
        let reach = part.clone().map(|p| rest[p].distance(centres[index]));
        reach.fold(SIZE * span, f64::max)
    });
    let mut parts = [[[Motion::default(); PARTS.len()]; 3]; 3];
    for (column, row) in (0..3).flat_map(|c| (0..3).map(move |r| (c, r))) {
        for (index, (part, kind)) in PARTS.iter().enumerate() {
            let points: Vec<_> = part
                .clone()
                .map(|p| (rest[p] - centres[index], values[column][row][p], 1.0))
                .collect();
            parts[column][row][index] = affine(&points, span, *kind);
        }
    }
    parts[1][1] = [Motion::default(); PARTS.len()];
    let reach = REACH * a.rx;
    // The outline's correction runs along the jaw between its landmarks, so
    // the skin between them cannot bulge or dent the jaw's curve.
    let mut skin_sites = rest.clone();
    for pair in OUTLINE.collect::<Vec<_>>().windows(2) {
        for step in 1..=JAW {
            let along = step as f64 / (JAW + 1) as f64;
            skin_sites.push(rest[pair[0]].lerp(rest[pair[1]], along));
            for view in values.iter_mut().flatten() {
                let value = view[pair[0]].lerp(view[pair[1]], along);
                view.push(value);
            }
        }
    }
    let skin = Spread::solve(skin_sites.clone(), reach, &values);
    let rims = rims(a);
    let pose = |column: usize, row: usize| (column as f64 - 1.0, row as f64 - 1.0);
    let middle = dvec2(a.cx, centre(rims.iter().map(|rim| rim.at)).y);
    // The drawn outline is read where the ball's motion so far carries each
    // place, and read again: a place read off the curve's crest where the
    // view draws the head beside it would read as a drop.
    let mut ball = [[Motion::default(); 3]; 3];
    for _ in 0..3 {
        // How far past where its field carries it each view draws the ball.
        let mut past: [[Option<Vec<Option<DVec2>>>; 3]; 3] = Default::default();
        for (column, row) in (0..3).flat_map(|c| (0..3).map(move |r| (c, r))) {
            let Some((silhouette, offset)) = outlines[column][row] else {
                continue;
            };
            let (yaw, pitch) = pose(column, row);
            past[column][row] = Some(
                rims.iter()
                    .map(|rim| {
                        let turned_from = rim.side == Some(yaw > 0.0) && yaw != 0.0;
                        if rim.low && !turned_from && (column, row) != (1, 1) {
                            return None;
                        }
                        let base = rim.at + fields::ball(a, rim.at, yaw, pitch, t);
                        let placed = base + fields::head_placement(a, base, yaw, pitch, t);
                        let ahead =
                            ball[column][row].shift + ball[column][row].bend * (rim.at - middle);
                        let edge = drawn_edge(a, silhouette, placed + ahead, rim.out, offset)?;
                        Some(rim.out * (edge + rim.out.dot(ahead)))
                    })
                    .collect(),
            );
        }
        // The rest picture's skull may be drawn smaller than the graph's, cut
        // off by its hair; only how the outline moves from the middle view counts.
        let moved = |column: usize, row: usize, rim: usize| -> Option<DVec2> {
            let middle = past[1][1].as_ref()?[reference(&rims, rim)]?;
            let middle = rims[rim].out * middle.dot(rims[reference(&rims, rim)].out);
            Some((past[column][row].as_ref()?[rim]? - middle).clamp_length_max(RIM_MOST * span))
        };
        let measured = |column: usize, row: usize, rim: usize| -> Option<DVec2> {
            let own = moved(column, row, rim);
            let mirror = moved(2 - column, row, across(&rims, rim)).map(flip);
            match (own, mirror) {
                (Some(own), Some(mirror)) => Some((own + mirror * MIRROR) / (1.0 + MIRROR)),
                (one, other) => one.or(other),
            }
        };
        let mut fitted = [[Motion::default(); 3]; 3];
        for (column, row) in (0..3).flat_map(|c| (0..3).map(move |r| (c, r))) {
            if (column, row) == (1, 1) {
                continue;
            }
            // The ball moves as one piece, so a misread stretch of its outline
            // cannot dent it.
            let seen: Vec<_> = (0..rims.len())
                .filter_map(|rim| {
                    let past = measured(column, row, rim).or_else(|| {
                        (!rims[rim].low)
                            .then(|| Some(measured(column, 1, rim)? + measured(1, row, rim)?))
                            .flatten()
                    })?;
                    Some((
                        rims[rim].at - middle,
                        rims[rim].out,
                        past.dot(rims[rim].out),
                    ))
                })
                .collect();
            if !seen.is_empty() {
                fitted[column][row] = across_outline(&seen, span);
            }
        }
        ball = fitted;
    }
    let ball_at = |p: DVec2, column: usize, row: usize| {
        let motion = ball[column][row];
        motion.shift + motion.bend * (p - middle)
    };
    let rim_sites: Vec<DVec2> = rims.iter().map(|rim| rim.at).collect();
    // The front and back hair together cover the ball: where neither keeps
    // enough over it, both move out.
    let mut pushes: [[Vec<DVec2>; 3]; 3] = Default::default();
    for (column, row) in (0..3).flat_map(|c| (0..3).map(move |r| (c, r))) {
        let (yaw, pitch) = pose(column, row);
        pushes[column][row] = rims
            .iter()
            .map(|rim| {
                if (column, row) == (1, 1) {
                    return DVec2::ZERO;
                }
                let skull = fields::ball(a, rim.at, yaw, pitch, t) + ball_at(rim.at, column, row);
                let skull = rim.out.dot(skull);
                let hair = [true, false]
                    .map(|front| rim.out.dot(fields::hair(a, rim.at, yaw, pitch, front, t)));
                let short = skull - hair[0].max(hair[1]) - (1.0 - HAIR_KEEP) * rim.hair;
                rim.out * short.max(0.0)
            })
            .collect();
    }
    let hair = Spread::solve(rim_sites, reach, &pushes);
    Some(Track {
        skin,
        ball,
        ball_centre: middle,
        half: a.rx,
        ears: {
            let cranium = fields::Cranium::of(a);
            (cranium.waist, cranium.lobe)
        },
        crown: fields::crown_rows(a),
        hair,
        centres,
        sizes,
        span,
        parts,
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
            let views = views(&a, &rest, &t, true);
            Self { a, rest, views, t }
        }

        /// Draws `points` a further `by` aligned units in the view turned
        /// `yaw` and nodded `pitch`.
        fn moved(mut self, yaw: f64, pitch: f64, points: Range<usize>, by: DVec2) -> Self {
            let roll = self.a.roll;
            let view = self
                .views
                .iter_mut()
                .find(|v| (v.yaw, v.pitch) == (yaw, pitch))
                .unwrap();
            for point in points {
                if let Some((at, _)) = &mut view.points[point] {
                    *at = roll.to_canvas(roll.to_aligned(*at) + by);
                }
            }
            self
        }

        fn track(&self) -> Track {
            track(&self.a, &self.rest, &self.views, None, &self.t).unwrap()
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
        // An eye keeps its own view's drawing; the mirror view does not
        // steady it.
        let kept = by;
        let at = |follow, p, yaw, pitch| track.at(follow, p, yaw, pitch);
        let eyes = Follow::Feature(Feature::Eye);
        close(at(eyes, eye, 1.0, 0.0), kept, 0.05);
        close(at(eyes, other, 1.0, 0.0), DVec2::ZERO, 0.05);
        for point in 11..17 {
            close(at(Follow::Skin, case.aligned(point), 1.0, 0.0), kept, 0.2);
        }
        close(at(eyes, eye, 0.5, 0.0), kept / 2.0, 0.05);
        close(at(eyes, eye, 1.0, 1.0), DVec2::ZERO, 1e-9);
        let mirrored = by - kept;
        close(
            at(eyes, other, -1.0, 0.0),
            dvec2(-mirrored.x, mirrored.y),
            0.05,
        );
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
            .find(|v| (v.yaw, v.pitch) == (1.0, 0.0))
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
        case.views.retain(|v| (v.yaw, v.pitch) != (1.0, 0.0));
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
    fn views_that_are_not_placed_keep_the_head_where_the_fields_put_it() {
        let mut case = Case::new().moved(1.0, 0.0, 0..POINTS, dvec2(6.0, 0.0));
        for view in &mut case.views {
            view.placed = false;
        }
        let track = case.track();
        for point in 0..POINTS {
            close(
                track.at(Follow::Skin, case.aligned(point), 1.0, 0.0),
                DVec2::ZERO,
                1e-6,
            );
        }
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
            .find(|v| (v.yaw, v.pitch) == (yaw, 0.0))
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
            let track = track(&case.a, &case.rest, &case.views, Some(middle), &case.t).unwrap();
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
    fn a_crown_drawn_lower_lowers_the_ball_as_far() {
        let mut case = Case::new();
        let by = 0.2 * case.a.rx;
        let middle = drawn(&mut case, 1.0, 0.0, -by);
        let track = track(&case.a, &case.rest, &case.views, Some(&middle), &case.t).unwrap();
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
        let track = track(&case.a, &case.rest, &case.views, Some(&middle), &case.t).unwrap();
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
        assert!(alone.y > 0.2 * by.y && alone.y < 0.8 * by.y, "{alone}");
        let next = track.at(Follow::Skin, case.aligned(2), 1.0, 0.0);
        assert!(next.y > 0.1 * by.y, "{next}");
    }
}
