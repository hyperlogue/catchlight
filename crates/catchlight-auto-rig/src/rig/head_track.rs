//! Follows each part of the face through the head graph's views: where the
//! head's fields leave a landmark short of where the graph draws it, the rig
//! adds the difference. A feature moves as one piece; the skin follows the
//! landmarks smoothly between them, so the features keep their place on it.

use std::ops::Range;

use glam::{DMat2, DMat3, DVec2, DVec3, dvec2};

use super::fields::{self, Feature, Tuning};
use super::frame::Anchors;
use super::head_fit::View;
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
/// The least reach of a feature's hold on the skin under it, in eye spans.
const SIZE: f64 = 0.15;

/// What a correction is for: the skin, or a feature of a kind, which moves
/// as one piece with the part of its kind nearest it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follow {
    Skin,
    Feature(Feature),
}

/// A part's correction in one view: `shift + bend (p - centre)`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Motion {
    shift: DVec2,
    bend: DMat2,
}

/// The correction at each of the graph's nine views, indexed by yaw then
/// pitch, each from -1, on the roll-aligned canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    sites: Vec<DVec2>,
    reach: f64,
    /// Each landmark's weight in the skin's correction.
    skin: [[Vec<DVec2>; 3]; 3],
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

/// The landmarks of `view` as corrections, before the head's placement.
fn seen(a: &Anchors, rest: &[DVec2], view: &View, t: &Tuning) -> Marks {
    let (yaw, pitch) = (view.yaw, view.pitch);
    let mut out: Marks = std::array::from_fn(|point| {
        let (at, trust) = view.points[point]?;
        let wanted = a.roll.to_aligned(at);
        let mut q = wanted;
        for _ in 0..4 {
            q = wanted - fields::head_placement(a, q, yaw, pitch, t);
        }
        let p = rest[point];
        // The outline is seen where the head's side widens past the face.
        let field = feature(point).map_or_else(
            || fields::face(a, p, yaw, pitch, t),
            |kind| fields::feature(a, kind, p, yaw, pitch, t),
        );
        Some(Seen {
            miss: q - p - field,
            trust,
        })
    });
    if !view.placed {
        let (mut sum, mut total) = (DVec2::ZERO, 0.0);
        for s in out.iter().flatten() {
            sum += s.miss * s.trust;
            total += s.trust;
        }
        let mean = sum / total.max(f64::MIN_POSITIVE);
        for s in out.iter_mut().flatten() {
            s.miss -= mean;
        }
    }
    out
}

/// The motion that best carries a part's landmarks, given as their place
/// from its centre, their miss and trust, with outlying ones counting less.
fn affine(points: &[(DVec2, DVec2, f64)], span: f64) -> Motion {
    let mut weights: Vec<f64> = points.iter().map(|&(.., w)| w).collect();
    let mut motion = Motion::default();
    for _ in 0..3 {
        let total: f64 = weights.iter().sum();
        let mut normal = DMat3::from_diagonal(DVec3::new(0.0, 1.0, 1.0) * STIFF * STIFF * total);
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
/// as seen.
fn steadied(seen: &Marks, rest: &[DVec2], span: f64) -> Marks {
    let mut out = [None; POINTS];
    for point in OUTLINE {
        out[point] = seen[point];
    }
    for (part, _) in &PARTS {
        let shown: Vec<(usize, Seen)> = part.clone().filter_map(|p| Some((p, seen[p]?))).collect();
        if shown.is_empty() {
            continue;
        }
        let middle = centre(shown.iter().map(|&(p, _)| rest[p]));
        let fitted: Vec<_> = shown
            .iter()
            .map(|&(p, s)| (rest[p] - middle, s.miss, s.trust))
            .collect();
        let motion = affine(&fitted, span);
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
/// misses takes its mirror's.
fn mirrored(own: &Marks, other: &Marks) -> Marks {
    let mirror = flipped(other);
    std::array::from_fn(|point| match (own[point], mirror[point]) {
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

impl Track {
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

    /// The landmarks' pulls on the skin at `p`, and how far each feature
    /// under it carries it whole, so the skin keeps with its features.
    fn skin_pulls(&self, p: DVec2) -> (Vec<f64>, Vec<(usize, f64)>) {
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
        (self.pulls(p), under)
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
        let mut out = DVec2::ZERO;
        let mut pulls = None;
        let mut shares = None;
        for (column, across) in between(yaw) {
            for (row, down) in between(pitch) {
                let share = across * down;
                if share == 0.0 || (column, row) == (1, 1) {
                    continue;
                }
                out += share
                    * match follow {
                        Follow::Skin => {
                            let (pulls, under) = pulls.get_or_insert_with(|| self.skin_pulls(p));
                            let weights = &self.skin[column][row];
                            let spread = pulls
                                .iter()
                                .zip(weights)
                                .map(|(k, w)| *w * *k)
                                .sum::<DVec2>();
                            let motions = &self.parts[column][row];
                            under.iter().fold(spread, |out, &(part, w)| {
                                let motion = motions[part];
                                let moved = motion.shift + motion.bend * (p - self.centres[part]);
                                out + (moved - spread) * w
                            })
                        }
                        Follow::Feature(kind) => {
                            let shares = shares.get_or_insert_with(|| self.shares(kind, p));
                            let motions = &self.parts[column][row];
                            shares
                                .iter()
                                .map(|&(part, w)| {
                                    let motion = motions[part];
                                    w * (motion.shift + motion.bend * (p - self.centres[part]))
                                })
                                .sum::<DVec2>()
                        }
                    };
            }
        }
        out
    }
}

/// How the face's parts move in `views` beyond what `t` carries them, from
/// `rest`, the head's landmarks on the canvas; `None` without the eyes.
#[must_use]
pub fn track(a: &Anchors, rest: &[DVec2; POINTS], views: &[View], t: &Tuning) -> Option<Track> {
    let rest: Vec<DVec2> = rest.iter().map(|&p| a.roll.to_aligned(p)).collect();
    let span = centre(rest[11..17].iter().copied()).distance(centre(rest[17..23].iter().copied()));
    if span.is_nan() || span <= 1e-6 || views.is_empty() {
        return None;
    }
    let index = |v: f64| (v.round().clamp(-1.0, 1.0) + 1.0) as usize;
    let mut drawn: [[Option<Marks>; 3]; 3] = Default::default();
    for view in views {
        drawn[index(view.yaw)][index(view.pitch)] =
            Some(steadied(&seen(a, &rest, view, t), &rest, span));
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
    let mut values = [[[DVec2::ZERO; POINTS]; 3]; 3];
    for (column, values) in values.iter_mut().enumerate() {
        for (row, values) in values.iter_mut().enumerate() {
            for (point, value) in values.iter_mut().enumerate() {
                *value = at(column, row, point)
                    .or_else(|| {
                        Some((at(column, 1, point)? + at(1, row, point)?).clamp_length_max(most))
                    })
                    .unwrap_or(DVec2::ZERO);
            }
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
        for (index, (part, _)) in PARTS.iter().enumerate() {
            let points: Vec<_> = part
                .clone()
                .map(|p| (rest[p] - centres[index], values[column][row][p], 1.0))
                .collect();
            parts[column][row][index] = affine(&points, span);
        }
    }
    let mut track = Track {
        sites: rest,
        reach: REACH * a.rx,
        skin: Default::default(),
        centres,
        sizes,
        span,
        parts,
    };
    let pulls: Vec<Vec<f64>> = track.sites.iter().map(|&site| track.pulls(site)).collect();
    let columns: Vec<Vec<f64>> = (0..POINTS)
        .map(|site| {
            let mut column: Vec<f64> = pulls.iter().map(|row| row[site]).collect();
            column.extend((0..POINTS).map(|other| if other == site { SMOOTH.sqrt() } else { 0.0 }));
            column
        })
        .collect();
    let mut targets = Vec::new();
    for view in values.iter().flatten() {
        for axis in [0, 1] {
            let mut target: Vec<f64> = view.iter().map(|v| v[axis]).collect();
            target.resize(2 * POINTS, 0.0);
            targets.push(target);
        }
    }
    let solved = least_squares(&columns, &targets, f64::EPSILON * POINTS as f64);
    for (weights, pair) in track.skin.iter_mut().flatten().zip(solved.chunks(2)) {
        *weights = pair[0]
            .iter()
            .zip(&pair[1])
            .map(|(&x, &y)| dvec2(x, y))
            .collect();
    }
    track.skin[1][1].fill(DVec2::ZERO);
    track.parts[1][1] = [Motion::default(); PARTS.len()];
    Some(track)
}

#[cfg(test)]
mod tests {
    use super::*;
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
            track(&self.a, &self.rest, &self.views, &self.t).unwrap()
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
        // The mirror view, which draws its eye where the fields put it,
        // steadies this one a little.
        let kept = by / (1.0 + MIRROR);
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
}
