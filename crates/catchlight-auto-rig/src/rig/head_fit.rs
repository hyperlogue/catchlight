//! Fits the tuning of the head's turn and nod to landmarks of the head drawn
//! turned and nodded.

use glam::DVec2;

use super::fields::{self, Override, Tuning};
use super::frame::Anchors;
use super::head_track::{Follow, Track, feature};
use crate::face_landmarks::POINTS;
use crate::headgraph::{Pose, View};
use crate::ops::par;

/// Each tuning a fit may move, and the range it stays in.
const KNOBS: [(&str, f64, f64); 23] = [
    ("turn_degrees", 10.0, 45.0),
    ("nod_degrees", 2.0, 25.0),
    ("nod_down", 0.2, 1.0),
    ("shift_x", -10.0, 60.0),
    ("shift_y", -20.0, 10.0),
    ("turn_lift", -20.0, 20.0),
    ("skin_depth", 0.05, 1.2),
    ("feature_depth", 0.05, 1.4),
    ("feature_nod", 0.0, 0.8),
    ("nod_radius", 0.6, 3.0),
    ("nod_up", -0.5, 1.5),
    ("nod_side", 0.0, 0.95),
    ("eye_nod_side", 0.0, 0.95),
    ("nod_shear", 0.0, 2.0),
    ("relief", 0.0, 0.5),
    ("brow_relief", -0.2, 0.4),
    ("nose_relief", 0.0, 0.8),
    ("mouth_relief", -0.4, 0.3),
    ("chin_lift", 0.0, 30.0),
    ("jaw_up", 0.0, 0.5),
    ("jaw_down", 0.0, 0.35),
    ("cheek_bulge", 0.0, 0.6),
    ("chin_relief", 0.0, 1.0),
];
/// The furthest a view's turn or nod may be fitted, in shares of the full.
const POSE: f64 = 1.75;
/// A view's pose moved a whole share of the full turn or nod costs this
/// share of the eye-to-chin height, as a miss.
const POSE_PRIOR: f64 = 0.1;
/// A view turned or nodded this share of the full turn or nod is clearly
/// turned or nodded.
const CLEAR: f64 = 0.25;
/// The most times the views are sorted again into those that set the full
/// turn and nod.
const SORTS: usize = 3;
/// A face outline point slides along the outline, so it counts for less.
const OUTLINE_WEIGHT: f64 = 0.5;
/// A tuning moved across its whole range costs this share of the eye-to-chin
/// height, as a miss.
const PRIOR: f64 = 0.02;
/// Misses beyond this share of the face's half height count linearly.
const SOFT: f64 = 0.03;
const STEP: f64 = 1e-4;
const ROUNDS: usize = 60;

/// The pose a view is fitted at, and the one its cell asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewPose {
    pub cell: Pose,
    pub pose: Pose,
}

impl ViewPose {
    /// The graph's pose on whose side of level the view is clearly turned and
    /// nodded.
    #[must_use]
    pub fn drawn_as(&self) -> Pose {
        let side = |share: f64| {
            if share.abs() < CLEAR {
                0.0
            } else {
                share.signum()
            }
        };
        Pose {
            yaw: side(self.pose.yaw),
            pitch: side(self.pose.pitch),
        }
    }

    /// Whether the view is drawn turned or nodded the other way from its
    /// cell.
    #[must_use]
    pub fn misdrawn(&self) -> bool {
        let drawn = self.drawn_as();
        self.cell.yaw * drawn.yaw < 0.0 || self.cell.pitch * drawn.pitch < 0.0
    }

    /// The pose the rig is measured against the view at: its cell's, which
    /// the rig follows the view to, or where a misdrawn view is drawn.
    #[must_use]
    pub fn shown(&self) -> Pose {
        if self.misdrawn() {
            self.pose
        } else {
            self.cell
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeadFit {
    pub tuning: Vec<Override>,
    /// The landmarks' RMS miss on the canvas before and after.
    pub before: f64,
    pub after: f64,
    /// The miss once the face's tracked motion is added, where it is.
    pub tracked: Option<f64>,
    /// Each view's pose, in the order the graph's views are read.
    pub views: Vec<ViewPose>,
}

impl HeadFit {
    /// A line for each view drawn turned or nodded the other way from its
    /// cell.
    #[must_use]
    pub fn misdrawn(&self) -> Vec<String> {
        self.views
            .iter()
            .filter(|view| view.misdrawn())
            .map(|view| {
                format!(
                    "{} view is drawn as {}: turned {:+.2} and nodded {:+.2} of the full turn and nod",
                    view.cell.cell_name(),
                    view.drawn_as().cell_name(),
                    view.pose.yaw,
                    view.pose.pitch
                )
            })
            .collect()
    }

    /// The ways no view turns or nods the head.
    #[must_use]
    pub fn uncovered(&self) -> Vec<&'static str> {
        let shown = |test: fn(Pose) -> bool| self.views.iter().any(|view| test(view.drawn_as()));
        [
            (shown(|p| p.yaw < 0.0), "no view turns to the viewer's left"),
            (
                shown(|p| p.yaw > 0.0),
                "no view turns to the viewer's right",
            ),
            (shown(|p| p.pitch > 0.0), "no view nods up"),
            (shown(|p| p.pitch < 0.0), "no view nods down"),
        ]
        .into_iter()
        .filter_map(|(shown, missing)| (!shown).then_some(missing))
        .collect()
    }
}

fn posed(
    a: &Anchors,
    point: usize,
    p: DVec2,
    pose: Pose,
    t: &Tuning,
    track: Option<&Track>,
) -> DVec2 {
    let Pose { yaw, pitch } = pose;
    let (field, follow) = match feature(point) {
        Some(kind) => (
            fields::feature(a, kind, p, yaw, pitch, t),
            Follow::Feature(kind),
        ),
        None => (fields::crowned(a, p, yaw, pitch, t), Follow::Shell),
    };
    let tracked = track.map_or(DVec2::ZERO, |track| {
        track.at(follow, p, yaw, pitch) * t.head_track
    });
    let moved = p + field + tracked;
    moved + fields::head_placement(a, moved, yaw, pitch, t)
}

/// `raw` scaled so the views `sorted` turns, nods up and nods down are turned
/// and nodded the full way on average, which leaves the tuning's degrees the
/// only measure of the full turn and nod.
fn normalised(raw: &[Pose], sorted: &[Pose]) -> Vec<Pose> {
    let mean = |pick: fn(Pose) -> f64, of: fn(Pose) -> bool| {
        let shares: Vec<f64> = raw
            .iter()
            .zip(sorted)
            .filter(|&(_, &sort)| of(sort))
            .map(|(&pose, _)| pick(pose).abs())
            .collect();
        let mean = shares.iter().sum::<f64>() / shares.len().max(1) as f64;
        if mean > 1e-3 { mean } else { 1.0 }
    };
    let turn = mean(|p| p.yaw, |p| p.yaw != 0.0);
    let up = mean(|p| p.pitch, |p| p.pitch > 0.0);
    let down = mean(|p| p.pitch, |p| p.pitch < 0.0);
    raw.iter()
        .map(|pose| Pose {
            yaw: pose.yaw / turn,
            pitch: pose.pitch / if pose.pitch >= 0.0 { up } else { down },
        })
        .collect()
}

struct Problem<'a> {
    a: &'a Anchors,
    rest: Vec<DVec2>,
    views: &'a [View],
    start: &'a Tuning,
    knobs: Vec<(&'static str, f64, f64)>,
    track: Option<&'a Track>,
}

impl Problem<'_> {
    fn tuning(&self, unit: &[f64]) -> Tuning {
        let mut tuning = self.start.clone();
        for (&(key, low, high), unit) in self.knobs.iter().zip(unit) {
            if let Some(slot) = tuning.slot(key) {
                *slot = low + unit * (high - low);
            }
        }
        tuning
    }

    /// The views' poses, sorted as `sorted`, after the tuning in `unit`.
    fn poses(&self, unit: &[f64], sorted: &[Pose]) -> Vec<Pose> {
        let share = |unit: f64| (2.0 * unit - 1.0) * POSE;
        let raw: Vec<Pose> = unit[self.knobs.len()..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[yaw, pitch]| Pose {
                yaw: share(yaw),
                pitch: share(pitch),
            })
            .collect();
        normalised(&raw, sorted)
    }

    fn unit(&self, tuning: &Tuning, poses: &[Pose]) -> Vec<f64> {
        let unit = |&(key, low, high): &(&str, f64, f64)| {
            (tuning.value(key).unwrap_or(low) - low) / (high - low)
        };
        let share = |share: f64| (share / POSE).mul_add(0.5, 0.5).clamp(0.0, 1.0);
        self.knobs
            .iter()
            .map(unit)
            .chain(
                poses
                    .iter()
                    .flat_map(|pose| [share(pose.yaw), share(pose.pitch)]),
            )
            .collect()
    }

    /// `view`'s misses at `pose` on the aligned canvas, x then y, weighted.
    fn view_misses(&self, view: &View, pose: Pose, tuning: &Tuning, weighted: bool) -> Vec<f64> {
        let mut out = Vec::new();
        for (point, (seen, &rest)) in view.points.iter().zip(&self.rest).enumerate() {
            let Some((at, trust)) = *seen else {
                continue;
            };
            let weight = match (weighted, feature(point)) {
                (false, _) => 1.0,
                (true, Some(_)) => trust,
                (true, None) => trust * OUTLINE_WEIGHT,
            };
            let miss =
                posed(self.a, point, rest, pose, tuning, self.track) - self.a.roll.to_aligned(at);
            out.extend([miss.x * weight, miss.y * weight]);
        }
        out
    }

    fn misses(&self, tuning: &Tuning, poses: &[Pose], weighted: bool) -> Vec<f64> {
        self.views
            .iter()
            .zip(poses)
            .flat_map(|(view, &pose)| self.view_misses(view, pose, tuning, weighted))
            .collect()
    }

    fn residual(&self, unit: &[f64], home: &[f64], sorted: &[Pose]) -> Vec<f64> {
        let mut out = self.misses(&self.tuning(unit), &self.poses(unit, sorted), true);
        let height = self.a.chin_y - self.a.eye_y;
        let priors = std::iter::repeat_n(PRIOR * height, self.knobs.len())
            .chain(std::iter::repeat(POSE_PRIOR * height * 2.0 * POSE));
        out.extend(
            unit.iter()
                .zip(home)
                .zip(priors)
                .map(|((unit, home), prior)| prior * (unit - home)),
        );
        out
    }

    fn rms(&self, tuning: &Tuning, poses: &[Pose]) -> f64 {
        let misses = self.misses(tuning, poses, false);
        let points = (misses.len() / 2).max(1) as f64;
        (misses.iter().map(|miss| miss * miss).sum::<f64>() / points).sqrt()
    }

    /// Each view at whichever of the graph's nine poses `tuning` carries the
    /// rest landmarks nearest to it, its own cell's on a tie.
    fn nearest(&self, tuning: &Tuning) -> Vec<Pose> {
        self.views
            .iter()
            .map(|view| {
                let miss = |pose: Pose| -> f64 {
                    let misses = self.view_misses(view, pose, tuning, true);
                    misses.iter().map(|miss| miss * miss).sum()
                };
                let mut best = (view.cell, miss(view.cell));
                for cell in 0..9 {
                    let pose = Pose::of_cell(cell / 3, cell % 3);
                    let found = miss(pose);
                    if found < best.1 {
                        best = (pose, found);
                    }
                }
                best.0
            })
            .collect()
    }
}

fn cost(residual: &[f64], soft: f64) -> f64 {
    let each = |r: &f64| 2.0 * soft * soft * ((1.0 + (r / soft).powi(2)).sqrt() - 1.0);
    residual.iter().map(each).sum()
}

/// Solve the augmented system by Householder QR. Each free column has a
/// positive damping entry in its own row, so the system has full column rank.
fn damped_step(mut columns: Vec<Vec<f64>>, mut rhs: Vec<f64>) -> Vec<f64> {
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    for k in 0..columns.len() {
        let (left, right) = columns.split_at_mut(k + 1);
        let v = &mut left[k][k..];
        let diagonal = -dot(v, v).sqrt().copysign(v[0]);
        v[0] -= diagonal;
        let scale = -1.0 / (diagonal * v[0]);
        for column in right.iter_mut().chain(std::iter::once(&mut rhs)) {
            let tail = &mut column[k..];
            let factor = scale * dot(v, tail);
            for (x, &y) in tail.iter_mut().zip(v.iter()) {
                *x -= factor * y;
            }
        }
        v[0] = diagonal;
    }
    rhs.truncate(columns.len());
    for (k, column) in columns.iter().enumerate().rev() {
        rhs[k] /= column[k];
        let x = rhs[k];
        for (b, &a) in rhs[..k].iter_mut().zip(column) {
            *b -= a * x;
        }
    }
    rhs
}

/// Levenberg-Marquardt inside the unit box, on a soft-L1 loss.
fn minimise(residual: impl Fn(&[f64]) -> Vec<f64> + Sync, start: &[f64], soft: f64) -> Vec<f64> {
    let mut at = start.to_vec();
    let mut misses = residual(&at);
    let mut best = cost(&misses, soft);
    let mut damping = 1e-3;
    let knobs: Vec<_> = (0..at.len()).collect();
    for _ in 0..ROUNDS {
        let weights: Vec<f64> = misses
            .iter()
            .map(|r| (1.0 + (r / soft).powi(2)).powf(-0.25))
            .collect();
        let slopes: Vec<Vec<f64>> = par::map(&knobs, |&knob| {
            let (mut low, mut high) = (at.clone(), at.clone());
            low[knob] = (at[knob] - STEP).max(0.0);
            high[knob] = (at[knob] + STEP).min(1.0);
            let span = high[knob] - low[knob];
            let (low, high) = (residual(&low), residual(&high));
            let slope = |((low, high), weight): ((&f64, &f64), &f64)| (high - low) / span * weight;
            low.iter().zip(&high).zip(&weights).map(slope).collect()
        });
        let target: Vec<f64> = misses.iter().zip(&weights).map(|(r, w)| -r * w).collect();
        let free: Vec<usize> = (0..at.len())
            .filter(|&knob| {
                let downhill: f64 = slopes[knob].iter().zip(&target).map(|(s, t)| s * t).sum();
                let size: f64 = slopes[knob].iter().map(|s| s * s).sum();
                size > 0.0
                    && !(at[knob] <= 0.0 && downhill < 0.0 || at[knob] >= 1.0 && downhill > 0.0)
            })
            .collect();
        let mut moved = false;
        for _ in 0..8 {
            let mut columns = Vec::with_capacity(free.len());
            for (row, &knob) in free.iter().enumerate() {
                let size: f64 = slopes[knob].iter().map(|s| s * s).sum();
                let mut column = slopes[knob].clone();
                column.extend((0..free.len()).map(|other| {
                    if other == row {
                        (damping * size).sqrt()
                    } else {
                        0.0
                    }
                }));
                columns.push(column);
            }
            let mut padded = target.clone();
            padded.resize(target.len() + free.len(), 0.0);
            let step = damped_step(columns, padded);
            let mut trial = at.clone();
            for (&knob, step) in free.iter().zip(&step) {
                trial[knob] = (at[knob] + step).clamp(0.0, 1.0);
            }
            let found = residual(&trial);
            let found_cost = cost(&found, soft);
            if found_cost < best {
                moved = best - found_cost > 1e-9 * best;
                (at, misses, best) = (trial, found, found_cost);
                damping = (damping / 3.0).max(1e-9);
                break;
            }
            damping *= 4.0;
        }
        if !moved {
            break;
        }
    }
    at
}

/// The tuning and the views' poses that best carry `rest`, the head's
/// landmarks on the canvas, to where each of `views` draws them, starting
/// from `start`.
#[must_use]
pub fn fit(a: &Anchors, rest: &[DVec2; POINTS], views: &[View], start: &Tuning) -> HeadFit {
    let knobs = KNOBS
        .into_iter()
        .map(|(key, low, high)| {
            let value = start.value(key).unwrap_or(low);
            (key, low.min(value), high.max(value))
        })
        .collect();
    let problem = Problem {
        a,
        rest: rest.iter().map(|&p| a.roll.to_aligned(p)).collect(),
        views,
        start,
        knobs,
        track: None,
    };
    let cells: Vec<Pose> = views.iter().map(|view| view.cell).collect();
    let before = problem.rms(start, &cells);
    let nearest = problem.nearest(start);
    let home = problem.unit(start, &nearest);
    let (mut found, mut sorted) = (home.clone(), nearest);
    // Which views set the full turn and nod is only known once they are
    // fitted.
    for round in 1..=SORTS {
        found = minimise(
            |unit| problem.residual(unit, &home, &sorted),
            &found,
            SOFT * a.ry,
        );
        let poses = problem.poses(&found, &sorted);
        let nodes: Vec<Pose> = poses.iter().map(|pose| pose.node()).collect();
        if nodes == sorted || round == SORTS {
            break;
        }
        found = problem.unit(&problem.tuning(&found), &poses);
        sorted = nodes;
    }
    // A shallow but legible nod can round to the middle row in every
    // column. That leaves no view defining a full nod in this direction,
    // so playback would extrapolate well past every measured pose.
    let poses = problem.poses(&found, &sorted);
    let mut anchored = false;
    for direction in [-1.0, 1.0] {
        if sorted.iter().any(|pose| pose.pitch == direction) {
            continue;
        }
        for (node, pose) in sorted.iter_mut().zip(&poses) {
            if direction * pose.pitch >= CLEAR {
                node.pitch = direction;
                anchored = true;
            }
        }
    }
    if anchored {
        found = minimise(
            |unit| problem.residual(unit, &home, &sorted),
            &found,
            SOFT * a.ry,
        );
    }
    let fitted = problem.tuning(&found);
    let poses = problem.poses(&found, &sorted);
    let after = problem.rms(&fitted, &poses);
    let posed = |poses: &[Pose]| {
        cells
            .iter()
            .zip(poses)
            .map(|(&cell, &pose)| ViewPose { cell, pose })
            .collect()
    };
    if after >= before {
        return HeadFit {
            tuning: Vec::new(),
            before,
            after: before,
            tracked: None,
            views: posed(&cells),
        };
    }
    let changed = problem.knobs.iter().filter_map(|&(key, ..)| {
        let value = fitted.value(key)?;
        (Some(value) != start.value(key)).then(|| Override::new(key, value))
    });
    HeadFit {
        tuning: changed.collect(),
        before,
        after,
        tracked: None,
        views: posed(&poses),
    }
}

/// The landmarks' RMS miss on the canvas once `track` corrects the head's
/// motion under `t`, each view shown at its pose in `poses`.
#[must_use]
pub fn tracked_miss(
    a: &Anchors,
    rest: &[DVec2; POINTS],
    views: &[View],
    poses: &[Pose],
    t: &Tuning,
    track: &Track,
) -> f64 {
    let problem = Problem {
        a,
        rest: rest.iter().map(|&p| a.roll.to_aligned(p)).collect(),
        views,
        start: t,
        knobs: Vec::new(),
        track: Some(track),
    };
    problem.rms(t, poses)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::rig::frame::{self, tests::portrait};

    #[test]
    fn damped_step_matches_the_minimum_norm_solver_for_nearly_parallel_columns() {
        let columns = vec![vec![1., 2., 3., 1e-4, 0.], vec![1., 2., 3.00001, 0., 1e-4]];
        let rhs = vec![2., 3., 4., 0., 0.];
        let expected = crate::ops::math::least_squares(&columns, std::slice::from_ref(&rhs), 1e-12);
        for (found, want) in damped_step(columns, rhs).iter().zip(&expected[0]) {
            assert!((found - want).abs() < 1e-7, "{found} != {want}");
        }
    }

    pub fn rest(a: &Anchors) -> [DVec2; POINTS] {
        let at = |u: f64, v: f64| DVec2::new(a.cx + u * a.rx, a.eye_y + v * (a.chin_y - a.eye_y));
        let mut points = [DVec2::ZERO; POINTS];
        let outline = [
            (-0.95, 0.1),
            (-0.7, 0.6),
            (0.0, 1.0),
            (0.7, 0.6),
            (0.95, 0.1),
        ];
        for (point, (u, v)) in outline.into_iter().enumerate() {
            points[point] = at(u, v);
        }
        for (point, brow) in points.iter_mut().enumerate().take(11).skip(5) {
            let side = if point < 8 { -1.0 } else { 1.0 };
            *brow = at(side * 0.5 + (point % 3) as f64 * 0.15 - 0.15, -0.25);
        }
        for (point, lid) in points.iter_mut().enumerate().take(23).skip(11) {
            let side = if point < 17 { -1.0 } else { 1.0 };
            let lower = f64::from(u8::from((point - 11) % 6 >= 3));
            *lid = at(side * 0.5 + (point % 3) as f64 * 0.15 - 0.15, lower * 0.1);
        }
        points[23] = at(0.0, 0.45);
        for (point, (u, v)) in [(-0.2, 0.7), (0.0, 0.68), (0.2, 0.7), (0.0, 0.72)]
            .into_iter()
            .enumerate()
        {
            points[24 + point] = at(u, v);
        }
        points
    }

    /// The view in `cell` drawn as `drawn` poses the head at `pose`.
    pub fn view(
        a: &Anchors,
        rest: &[DVec2; POINTS],
        drawn: &Tuning,
        cell: Pose,
        pose: Pose,
    ) -> View {
        View {
            cell,
            points: std::array::from_fn(|point| {
                let at = posed(a, point, rest[point], pose, drawn, None);
                Some((a.roll.to_canvas(at), 1.0))
            }),
            silhouette: None,
        }
    }

    /// The eight turned and nodded views, each drawn at its cell's pose.
    pub fn views(a: &Anchors, rest: &[DVec2; POINTS], drawn: &Tuning) -> Vec<View> {
        drawn_at(a, rest, drawn, |cell| cell)
    }

    /// The eight turned and nodded views, each drawn at `pose` of its cell's.
    pub fn drawn_at(
        a: &Anchors,
        rest: &[DVec2; POINTS],
        drawn: &Tuning,
        pose: impl Fn(Pose) -> Pose,
    ) -> Vec<View> {
        let mut views = Vec::new();
        for yaw in [-1.0, 0.0, 1.0] {
            for pitch in [-1.0, 0.0, 1.0] {
                if yaw == 0.0 && pitch == 0.0 {
                    continue;
                }
                let cell = Pose { yaw, pitch };
                views.push(view(a, rest, drawn, cell, pose(cell)));
            }
        }
        views
    }

    fn fitted(start: &Tuning, fit: &HeadFit) -> Tuning {
        let mut tuning = start.clone();
        tuning.apply(&fit.tuning);
        tuning
    }

    #[test]
    fn a_shallow_but_readable_nod_sets_the_end_of_travel() {
        let a = frame::measure(&portrait()).unwrap();
        let marks = rest(&a);
        let start = Tuning {
            nod_degrees: 25.0,
            nod_down: 0.3,
            ..fields::single_image_tuning(&a)
        };
        let views = drawn_at(&a, &marks, &start, |cell| Pose {
            pitch: if cell.pitch > 0.0 { 0.42 } else { cell.pitch },
            ..cell
        });
        let fit = fit(&a, &marks, &views, &start);
        let up = Pose {
            yaw: 0.0,
            pitch: 1.0,
        };
        let view = views.iter().find(|view| view.cell == up).unwrap();
        let shown = posed(&a, 2, marks[2], up, &fitted(&start, &fit), None);
        let drawn = view.points[2].unwrap().0;
        assert!(fit.uncovered().is_empty());
        assert!((pose_of(&fit, up).pitch - 1.0).abs() < 0.1);
        assert!(shown.distance(drawn) < 1.0, "{shown:?} vs {drawn:?}");
    }

    #[test]
    fn a_head_drawn_turning_further_is_followed() {
        let a = frame::measure(&portrait()).unwrap();
        let start = fields::single_image_tuning(&a);
        let drawn = Tuning {
            turn_degrees: 32.0,
            nod_degrees: 11.0,
            shift_x: 30.0,
            ..start
        };
        let rest = rest(&a);
        let fit = fit(&a, &rest, &views(&a, &rest, &drawn), &start);
        assert!(fit.after < 0.1 * fit.before, "{fit:?}");
        let found = fitted(&start, &fit);
        assert!(
            found.turn_degrees > 26.0 && found.nod_degrees > 8.0,
            "{found:?}"
        );
        assert!(found.shift_x > 24.0, "{found:?}");
    }

    #[test]
    fn views_the_rig_already_matches_change_nothing() {
        let a = frame::measure(&portrait()).unwrap();
        let start = fields::single_image_tuning(&a);
        let rest = rest(&a);
        let fit = fit(&a, &rest, &views(&a, &rest, &start), &start);
        assert_eq!((fit.tuning.len(), fit.after), (0, fit.before));
    }

    fn drawn() -> (Anchors, Tuning, Tuning) {
        let a = frame::measure(&portrait()).unwrap();
        let start = fields::single_image_tuning(&a);
        let drawn = Tuning {
            turn_degrees: 30.0,
            nod_degrees: 12.0,
            nod_down: 0.7,
            ..start
        };
        (a, start, drawn)
    }

    fn pose_of(fit: &HeadFit, cell: Pose) -> Pose {
        fit.views
            .iter()
            .find(|view| view.cell == cell)
            .unwrap()
            .pose
    }

    fn near(found: Pose, wanted: Pose, within: f64) {
        assert!(
            (found.yaw - wanted.yaw).abs() < within && (found.pitch - wanted.pitch).abs() < within,
            "{found:?} is not {wanted:?}"
        );
    }

    #[test]
    fn a_view_drawn_turned_the_other_way_is_fitted_where_it_is_drawn() {
        let (a, start, drawn) = drawn();
        let rest = rest(&a);
        let mirrored = |cell: Pose| Pose {
            yaw: -cell.yaw,
            ..cell
        };
        let up_right = Pose {
            yaw: 1.0,
            pitch: 1.0,
        };
        let faulty = drawn_at(&a, &rest, &drawn, |cell| {
            if cell == up_right {
                mirrored(cell)
            } else {
                cell
            }
        });
        let fit = fit(&a, &rest, &faulty, &start);
        near(
            pose_of(&fit, up_right),
            Pose {
                yaw: -1.0,
                pitch: 1.0,
            },
            0.1,
        );
        let clean = super::fit(&a, &rest, &views(&a, &rest, &drawn), &start);
        assert!(
            fit.after < 1.5 * clean.after + 0.05,
            "{} against {}",
            fit.after,
            clean.after
        );
        let found = fitted(&start, &fit);
        assert!((found.turn_degrees - 30.0).abs() < 2.0, "{found:?}");
        assert_eq!(
            fit.misdrawn(),
            [
                "top-right view is drawn as top-left: turned -1.00 and nodded +1.00 of the full turn and nod"
            ]
        );
        assert_eq!(clean.misdrawn(), Vec::<String>::new());
    }

    #[test]
    fn columns_drawn_turned_apart_are_each_fitted_where_they_are() {
        let (a, start, drawn) = drawn();
        let rest = rest(&a);
        let apart = |cell: Pose| Pose {
            yaw: cell.yaw * if cell.yaw < 0.0 { 0.8 } else { 1.2 },
            ..cell
        };
        let fit = fit(&a, &rest, &drawn_at(&a, &rest, &drawn, apart), &start);
        for view in &fit.views {
            near(view.pose, apart(view.cell), 0.05);
        }
        let found = fitted(&start, &fit);
        assert!((found.turn_degrees - 30.0).abs() < 1.0, "{found:?}");
        assert!(fit.after < 0.1 * fit.before, "{fit:?}");
    }

    #[test]
    fn a_graph_with_no_head_turned_one_way_is_not_covered() {
        let (a, start, drawn) = drawn();
        let rest = rest(&a);
        let leftward = |cell: Pose| Pose {
            yaw: -cell.yaw.abs(),
            ..cell
        };
        let fit = fit(&a, &rest, &drawn_at(&a, &rest, &drawn, leftward), &start);
        assert_eq!(fit.uncovered(), ["no view turns to the viewer's right"]);
        let clean = super::fit(&a, &rest, &views(&a, &rest, &drawn), &start);
        assert_eq!(clean.uncovered(), Vec::<&str>::new());
    }
}
