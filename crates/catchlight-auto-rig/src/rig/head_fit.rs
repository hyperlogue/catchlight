//! Fits the tuning of the head's turn and nod to landmarks of the head drawn
//! turned and nodded.

use glam::{DVec2, dvec2};

use super::fields::{self, Feature, Override, Tuning};
use super::frame::Anchors;
use super::head_track::{Follow, Track};
use crate::face_landmarks::POINTS;
use crate::grid::Mask;
use crate::ops::math::least_squares;

/// Each tuning a fit may move, and the range it stays in.
const KNOBS: [(&str, f64, f64); 24] = [
    ("turn_degrees", 10.0, 45.0),
    ("nod_degrees", 2.0, 25.0),
    ("nod_down", 0.2, 1.0),
    ("shift_x", -10.0, 60.0),
    ("shift_y", -10.0, 10.0),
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
    ("chin_width", 0.2, 1.0),
];
/// The tunings that only move the whole head.
const PLACING: [&str; 3] = ["shift_x", "shift_y", "turn_lift"];
/// A face outline point slides along the outline, so it counts for less.
const OUTLINE_WEIGHT: f64 = 0.5;
/// A tuning moved across its whole range costs this share of the eye-to-chin
/// height, as a miss.
const PRIOR: f64 = 0.02;
/// Misses beyond this share of the face's half height count linearly.
const SOFT: f64 = 0.03;
const STEP: f64 = 1e-4;
const ROUNDS: usize = 60;

/// The head drawn `yaw` and `pitch` of the way to its full turn and nod.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub yaw: f64,
    pub pitch: f64,
    /// Where each rest landmark is drawn, on the canvas, and how far to
    /// trust it; `None` where the view does not show it.
    pub points: [Option<(DVec2, f64)>; POINTS],
    /// Whether the view is registered to the rest picture. One that is not
    /// tells the head's shape but not its place.
    pub placed: bool,
    pub silhouette: Option<Silhouette>,
}

/// Where a view draws the bald head, read through the canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct Silhouette {
    head: Mask,
    /// Carries a canvas point onto `head`: `turn * p + shift`, `turn` as a
    /// complex factor.
    turn: DVec2,
    shift: DVec2,
}

impl Silhouette {
    #[must_use]
    pub const fn new(head: Mask, turn: DVec2, shift: DVec2) -> Self {
        Self { head, turn, shift }
    }

    /// Whether the head covers `p` on the canvas.
    #[must_use]
    pub fn covers(&self, p: DVec2) -> bool {
        let at = dvec2(
            self.turn.x * p.x - self.turn.y * p.y,
            self.turn.y * p.x + self.turn.x * p.y,
        ) + self.shift;
        at.x >= 0.0
            && at.y >= 0.0
            && (at.x as usize) < self.head.w()
            && (at.y as usize) < self.head.h()
            && self.head[(at.y as usize, at.x as usize)]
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

fn posed(
    a: &Anchors,
    point: usize,
    p: DVec2,
    view: &View,
    t: &Tuning,
    track: Option<&Track>,
) -> DVec2 {
    let (yaw, pitch) = (view.yaw, view.pitch);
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

    fn unit(&self) -> Vec<f64> {
        let unit = |&(key, low, high): &(&str, f64, f64)| {
            (self.start.value(key).unwrap_or(low) - low) / (high - low)
        };
        self.knobs.iter().map(unit).collect()
    }

    /// Each view's misses on the aligned canvas, x then y, weighted.
    fn misses(&self, tuning: &Tuning, weighted: bool) -> Vec<f64> {
        let mut out = Vec::new();
        for view in self.views {
            let seen = view.points.iter().zip(&self.rest).enumerate();
            let mut misses: Vec<(DVec2, f64)> = seen
                .filter_map(|(point, (seen, &rest))| {
                    let (at, trust) = (*seen)?;
                    let weight = if feature(point).is_some() {
                        trust
                    } else {
                        trust * OUTLINE_WEIGHT
                    };
                    let miss = posed(self.a, point, rest, view, tuning, self.track)
                        - self.a.roll.to_aligned(at);
                    Some((miss, weight))
                })
                .collect();
            if !view.placed {
                let total: f64 = misses.iter().map(|(_, weight)| weight).sum();
                let mean = misses
                    .iter()
                    .map(|(miss, weight)| *miss * *weight)
                    .sum::<DVec2>()
                    / total.max(f64::MIN_POSITIVE);
                for (miss, _) in &mut misses {
                    *miss -= mean;
                }
            }
            for (miss, weight) in misses {
                let weight = if weighted { weight } else { 1.0 };
                out.extend([miss.x * weight, miss.y * weight]);
            }
        }
        out
    }

    fn residual(&self, unit: &[f64], home: &[f64]) -> Vec<f64> {
        let mut out = self.misses(&self.tuning(unit), true);
        let prior = PRIOR * (self.a.chin_y - self.a.eye_y);
        out.extend(
            unit.iter()
                .zip(home)
                .map(|(unit, home)| prior * (unit - home)),
        );
        out
    }

    fn rms(&self, tuning: &Tuning) -> f64 {
        let misses = self.misses(tuning, false);
        let points = (misses.len() / 2).max(1) as f64;
        (misses.iter().map(|miss| miss * miss).sum::<f64>() / points).sqrt()
    }
}

fn cost(residual: &[f64], soft: f64) -> f64 {
    let each = |r: &f64| 2.0 * soft * soft * ((1.0 + (r / soft).powi(2)).sqrt() - 1.0);
    residual.iter().map(each).sum()
}

/// Levenberg-Marquardt inside the unit box, on a soft-L1 loss.
fn minimise(residual: impl Fn(&[f64]) -> Vec<f64>, start: &[f64], soft: f64) -> Vec<f64> {
    let mut at = start.to_vec();
    let mut misses = residual(&at);
    let mut best = cost(&misses, soft);
    let mut damping = 1e-3;
    for _ in 0..ROUNDS {
        let weights: Vec<f64> = misses
            .iter()
            .map(|r| (1.0 + (r / soft).powi(2)).powf(-0.25))
            .collect();
        let slopes: Vec<Vec<f64>> = (0..at.len())
            .map(|knob| {
                let (mut low, mut high) = (at.clone(), at.clone());
                low[knob] = (at[knob] - STEP).max(0.0);
                high[knob] = (at[knob] + STEP).min(1.0);
                let span = high[knob] - low[knob];
                let (low, high) = (residual(&low), residual(&high));
                let slope =
                    |((low, high), weight): ((&f64, &f64), &f64)| (high - low) / span * weight;
                low.iter().zip(&high).zip(&weights).map(slope).collect()
            })
            .collect();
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
            let step = least_squares(&columns, &[padded], f64::EPSILON * target.len() as f64);
            let mut trial = at.clone();
            for (&knob, step) in free.iter().zip(&step[0]) {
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

/// The tuning that best carries `rest`, the head's landmarks on the canvas,
/// to where each of `views` draws them, starting from `start`.
#[must_use]
pub fn fit(a: &Anchors, rest: &[DVec2; POINTS], views: &[View], start: &Tuning) -> HeadFit {
    let placed = views.iter().any(|view| view.placed);
    let knobs = KNOBS
        .into_iter()
        .filter(|(key, ..)| placed || !PLACING.contains(key))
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
    let home = problem.unit();
    let found = minimise(|unit| problem.residual(unit, &home), &home, SOFT * a.ry);
    let fitted = problem.tuning(&found);
    let (before, after) = (problem.rms(start), problem.rms(&fitted));
    if after >= before {
        return HeadFit {
            tuning: Vec::new(),
            before,
            after: before,
            tracked: None,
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
    }
}

/// The landmarks' RMS miss on the canvas once `track` corrects the head's
/// motion under `t`.
#[must_use]
pub fn tracked_miss(
    a: &Anchors,
    rest: &[DVec2; POINTS],
    views: &[View],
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
    problem.rms(t)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::rig::frame::{self, tests::portrait};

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

    pub fn views(a: &Anchors, rest: &[DVec2; POINTS], drawn: &Tuning, placed: bool) -> Vec<View> {
        let mut views = Vec::new();
        for yaw in [-1.0, 0.0, 1.0] {
            for pitch in [-1.0, 0.0, 1.0] {
                if yaw == 0.0 && pitch == 0.0 {
                    continue;
                }
                let mut view = View {
                    yaw,
                    pitch,
                    points: [None; POINTS],
                    placed,
                    silhouette: None,
                };
                let slide = if placed {
                    DVec2::ZERO
                } else {
                    DVec2::new(7.0, -3.0)
                };
                view.points = std::array::from_fn(|point| {
                    let at = posed(a, point, rest[point], &view, drawn, None) + slide;
                    Some((a.roll.to_canvas(at), 1.0))
                });
                views.push(view);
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
        let fit = fit(&a, &rest, &views(&a, &rest, &drawn, true), &start);
        assert!(fit.after < 0.1 * fit.before, "{fit:?}");
        let found = fitted(&start, &fit);
        assert!(
            found.turn_degrees > 26.0 && found.nod_degrees > 8.0,
            "{found:?}"
        );
        assert!(found.shift_x > 24.0, "{found:?}");
    }

    #[test]
    fn views_that_are_not_placed_leave_the_head_where_it_is() {
        let a = frame::measure(&portrait()).unwrap();
        let start = fields::single_image_tuning(&a);
        let drawn = Tuning {
            turn_degrees: 32.0,
            ..start
        };
        let rest = rest(&a);
        let fit = fit(&a, &rest, &views(&a, &rest, &drawn, false), &start);
        assert!(fit.after < 0.2 * fit.before, "{fit:?}");
        let found = fitted(&start, &fit);
        assert!(found.turn_degrees > 26.0, "{found:?}");
        assert_eq!(
            (found.shift_x, found.shift_y, found.turn_lift),
            (start.shift_x, start.shift_y, start.turn_lift)
        );
    }

    #[test]
    fn views_the_rig_already_matches_change_nothing() {
        let a = frame::measure(&portrait()).unwrap();
        let start = fields::single_image_tuning(&a);
        let rest = rest(&a);
        let fit = fit(&a, &rest, &views(&a, &rest, &start, true), &start);
        assert_eq!((fit.tuning.len(), fit.after), (0, fit.before));
    }
}
