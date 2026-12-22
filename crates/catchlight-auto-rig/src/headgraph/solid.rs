//! One mirror-symmetric set of landmarks in depth, fitted to every picture of
//! the head at once. It says how far each picture, the character's own drawing
//! included, really turns, nods and tilts the head, whatever its cell asked
//! for, and what the head shows at the poses between them.

use glam::{DVec2, DVec3, dvec2, dvec3};

use crate::face_landmarks::{Landmarks, PAIRS, POINTS};
use crate::ops::math::least_squares;

/// The landmarks on the face's middle line, which only move in its plane.
const MIDDLE: [usize; 4] = [2, 23, 25, 27];
const SHAPE: usize = 3 * PAIRS.len() + 2 * MIDDLE.len();
const LENS: usize = 6;
/// The landmarks from this one on are the face's features. The outline's
/// before it slide along the cheek, so they count half.
const FEATURES: usize = 5;
/// Misses beyond this share of the features' spread count linearly.
const SOFT: f64 = 0.08;
const ROUNDS: usize = 60;
/// The depth of the face's front, in the features' spread, that a rounded
/// face falls from.
const FRONT: f64 = 1.3;
/// How firmly each unknown is held where the pictures leave it open.
const HOLD_DEPTH: f64 = 0.12;
const HOLD_POSE: f64 = 0.03;
const HOLD_ROLL: f64 = 0.3;
const HOLD_SCALE: f64 = 0.4;
/// How firmly the solid's own middle is held at its features' height. A nod
/// barely tells how high the axis it turns about runs.
const HOLD_HEIGHT: f64 = 1.0;
/// Poses this far apart count as one unit away in [`Atlas`].
const APART: f64 = 0.5;
/// How firmly a view's tilt is held level where few views tell it.
const HOLD_TILT: f64 = 0.05;
/// How far [`Atlas`] may pass the drawn views by to stay smooth.
const EASE: f64 = 0.05;

/// How a picture shows the head: turned toward the viewer's right, nodded
/// up, then tilted clockwise, in radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub yaw: f64,
    pub pitch: f64,
    roll: f64,
    scale: f64,
    /// Where the picture shows the axis the head turns about.
    pub axis: DVec2,
}

/// A landmark as a camera sees it, and how that moves with the landmark and
/// with the camera.
struct Sight {
    at: DVec2,
    point: [DVec2; 3],
    lens: [DVec2; LENS],
}

impl Camera {
    const fn level(yaw: f64, pitch: f64) -> Self {
        Self {
            yaw,
            pitch,
            roll: 0.0,
            scale: 1.0,
            axis: DVec2::ZERO,
        }
    }

    fn sight(&self, p: DVec3) -> Sight {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let tilt = DVec2::from_angle(self.roll);
        let turned = |x: f64, y: f64| tilt.rotate(dvec2(x, y));
        let (x, z) = (cy * p.x + sy * p.z, cy * p.z - sy * p.x);
        let (y, depth) = (cp * p.y - sp * z, sp * p.y + cp * z);
        let flat = turned(x, y);
        Sight {
            at: self.scale * flat + self.axis,
            point: [
                turned(cy, sp * sy) * self.scale,
                turned(0.0, cp) * self.scale,
                turned(sy, -sp * cy) * self.scale,
            ],
            lens: [
                turned(z, sp * x) * self.scale,
                turned(0.0, -depth) * self.scale,
                flat.perp() * self.scale,
                flat,
                DVec2::X,
                DVec2::Y,
            ],
        }
    }
}

/// The normal equations of a least-squares step.
struct System {
    size: usize,
    normal: Vec<f64>,
    slope: Vec<f64>,
    cost: f64,
}

impl System {
    fn new(size: usize) -> Self {
        Self {
            size,
            normal: vec![0.0; size * size],
            slope: vec![0.0; size],
            cost: 0.0,
        }
    }

    /// Adds a miss and how it moves with each unknown it depends on.
    fn add(&mut self, miss: f64, by: &[(usize, f64)]) {
        let far = (1.0 + (miss / SOFT).powi(2)).sqrt();
        self.cost += 2.0 * SOFT * SOFT * (far - 1.0);
        for &(row, a) in by {
            self.slope[row] += a * miss / far;
            for &(column, b) in by {
                self.normal[row * self.size + column] += a * b / far;
            }
        }
    }

    /// The step down the slope, shorter the more it is damped; `None` where
    /// rounding leaves the damped system indefinite.
    fn step(&self, damping: f64) -> Option<Vec<f64>> {
        let n = self.size;
        let mut l = self.normal.clone();
        for i in 0..n {
            l[i * n + i] += damping * self.normal[i * n + i].max(1e-9);
        }
        let mut x: Vec<f64> = self.slope.iter().map(|v| -v).collect();
        for i in 0..n {
            for j in 0..=i {
                let known: f64 = (0..j).map(|k| l[i * n + k] * l[j * n + k]).sum();
                let left = l[i * n + j] - known;
                l[i * n + j] = if i > j {
                    left / l[j * n + j]
                } else if left > 0.0 {
                    left.sqrt()
                } else {
                    return None;
                };
            }
            let known: f64 = (0..i).map(|k| l[i * n + k] * x[k]).sum();
            x[i] = (x[i] - known) / l[i * n + i];
        }
        for i in (0..n).rev() {
            let known: f64 = (i + 1..n).map(|k| l[k * n + i] * x[k]).sum();
            x[i] = (x[i] - known) / l[i * n + i];
        }
        Some(x)
    }
}

/// A picture to fit: its landmarks, and the turn and nod it was asked for.
#[derive(Debug, Clone, Copy)]
pub struct Shown<'a> {
    pub marks: &'a Landmarks,
    pub asked: Option<DVec2>,
}

struct Picture {
    marks: [(DVec2, f64); POINTS],
    asked: Option<DVec2>,
    centre: DVec2,
    spread: f64,
}

impl Picture {
    fn of(shown: &Shown<'_>) -> Self {
        let features = shown.marks[FEATURES..].iter().map(|mark| mark.at);
        let count = (POINTS - FEATURES) as f64;
        let centre = features.clone().sum::<DVec2>() / count;
        let spread = features.map(|p| p.distance_squared(centre)).sum::<f64>() / count;
        let spread = spread.sqrt().max(f64::MIN_POSITIVE);
        Self {
            marks: std::array::from_fn(|point| {
                let mark = shown.marks[point];
                let share = if point < FEATURES { 0.5 } else { 1.0 };
                let trust = mark.score.clamp(0.0, 1.0).sqrt() * share;
                ((mark.at - centre) / spread, trust)
            }),
            asked: shown.asked,
            centre,
            spread,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Solid {
    points: [DVec3; POINTS],
}

impl Solid {
    /// `marks`, with the solid's own standing in for those read too poorly.
    pub fn seen(&self, camera: &Camera, marks: &Landmarks, least: f64) -> [DVec2; POINTS] {
        std::array::from_fn(|point| {
            let mark = marks[point];
            if mark.score < least {
                camera.sight(self.points[point]).at
            } else {
                mark.at
            }
        })
    }
}

fn points(shape: &[f64]) -> [DVec3; POINTS] {
    let mut points = [DVec3::ZERO; POINTS];
    let (pairs, middle) = shape.split_at(3 * PAIRS.len());
    for (&(left, right), &[x, y, z]) in PAIRS.iter().zip(pairs.as_chunks::<3>().0) {
        points[left] = dvec3(-x, y, z);
        points[right] = dvec3(x, y, z);
    }
    for (&point, &[y, z]) in MIDDLE.iter().zip(middle.as_chunks::<2>().0) {
        points[point] = dvec3(0.0, y, z);
    }
    points
}

/// The unknowns each landmark's place depends on, and which way.
fn unknowns() -> [[Option<(usize, f64)>; 3]; POINTS] {
    let mut out = [[None; 3]; POINTS];
    for (pair, &(left, right)) in PAIRS.iter().enumerate() {
        let at = 3 * pair;
        out[left] = [Some((at, -1.0)), Some((at + 1, 1.0)), Some((at + 2, 1.0))];
        out[right] = [Some((at, 1.0)), Some((at + 1, 1.0)), Some((at + 2, 1.0))];
    }
    for (index, &point) in MIDDLE.iter().enumerate() {
        let at = 3 * PAIRS.len() + 2 * index;
        out[point] = [None, Some((at, 1.0)), Some((at + 1, 1.0))];
    }
    out
}

const fn camera(lens: &[f64]) -> Camera {
    Camera {
        yaw: lens[0],
        pitch: lens[1],
        roll: lens[2],
        scale: lens[3],
        axis: dvec2(lens[4], lens[5]),
    }
}

/// Fits the landmarks in depth to `shown`, with `level` the picture facing
/// the viewer, and each picture's camera. The landmarks are in the units of
/// `level`'s own picture.
#[must_use]
pub fn fit(shown: &[Shown<'_>], level: usize) -> (Solid, Vec<Camera>) {
    let pictures: Vec<Picture> = shown.iter().map(Picture::of).collect();
    let front = &pictures[level].marks;
    let half = PAIRS
        .iter()
        .map(|&(left, right)| (front[right].0.x - front[left].0.x) / 2.0)
        .fold(1e-3, f64::max);
    let round = |x: f64| FRONT * (1.0 - (x / (1.15 * half)).powi(2)).max(0.0).sqrt();
    let mut start = Vec::with_capacity(SHAPE + LENS * pictures.len());
    let mut depths = Vec::new();
    for &(left, right) in &PAIRS {
        let (l, r) = (front[left].0, front[right].0);
        let x = (r.x - l.x) / 2.0;
        depths.push((start.len() + 2, round(x)));
        start.extend([x, f64::midpoint(l.y, r.y), round(x)]);
    }
    for &point in &MIDDLE {
        depths.push((start.len() + 1, FRONT));
        start.extend([front[point].0.y, FRONT]);
    }
    for picture in &pictures {
        let asked = picture.asked.unwrap_or(DVec2::ZERO);
        start.extend([asked.x, asked.y, 0.0, 1.0, 0.0, 0.0]);
    }
    let depends = unknowns();
    let system = |unknown: &[f64]| {
        let points = points(&unknown[..SHAPE]);
        let mut system = System::new(unknown.len());
        for (index, picture) in pictures.iter().enumerate() {
            let at = SHAPE + index * LENS;
            let lens = &unknown[at..at + LENS];
            let camera = camera(lens);
            for (point, &(seen, trust)) in picture.marks.iter().enumerate() {
                let sight = camera.sight(points[point]);
                let miss = (sight.at - seen) * trust;
                for axis in 0..2 {
                    let shape = depends[point]
                        .iter()
                        .zip(sight.point)
                        .filter_map(|(on, by)| on.map(|(k, sign)| (k, sign * by[axis] * trust)));
                    let lens = sight.lens.iter().enumerate();
                    let lens = lens.map(|(k, by)| (at + k, by[axis] * trust));
                    let by: Vec<_> = shape.chain(lens).collect();
                    system.add(miss[axis], &by);
                }
            }
            let mut hold = |k: usize, home: f64, hold: f64| {
                system.add(hold * (lens[k] - home), &[(at + k, hold)]);
            };
            let home = picture.asked.unwrap_or(DVec2::ZERO);
            hold(0, home.x, HOLD_POSE);
            hold(1, home.y, HOLD_POSE);
            if picture.asked.is_some() {
                hold(2, 0.0, HOLD_ROLL);
                hold(3, 1.0, HOLD_SCALE);
            }
            if index == level {
                hold(5, 0.0, HOLD_HEIGHT);
            }
        }
        for &(k, home) in &depths {
            system.add(HOLD_DEPTH * (unknown[k] - home), &[(k, HOLD_DEPTH)]);
        }
        system
    };
    let mut at = start;
    let mut here = system(&at);
    let mut damping = 1e-3;
    for _ in 0..ROUNDS {
        let mut gained = 0.0;
        for _ in 0..8 {
            if let Some(step) = here.step(damping) {
                let trial: Vec<f64> = at.iter().zip(&step).map(|(a, b)| a + b).collect();
                let found = system(&trial);
                if found.cost < here.cost {
                    gained = here.cost - found.cost;
                    (at, here) = (trial, found);
                    damping = (damping / 4.0).max(1e-9);
                    break;
                }
            }
            damping *= 6.0;
        }
        if gained <= 1e-9 * here.cost {
            break;
        }
    }
    let unit = pictures[level].spread;
    let cameras = at[SHAPE..]
        .as_chunks::<LENS>()
        .0
        .iter()
        .zip(&pictures)
        .map(|(lens, picture)| {
            let found = camera(lens);
            Camera {
                scale: found.scale * picture.spread / unit,
                axis: picture.centre + found.axis * picture.spread,
                ..found
            }
        })
        .collect();
    let solid = Solid {
        points: points(&at[..SHAPE]).map(|p| p * unit),
    };
    (solid, cameras)
}

const fn flip(v: DVec2) -> DVec2 {
    dvec2(-v.x, v.y)
}

fn mirrored(marks: &[DVec2]) -> Vec<DVec2> {
    let mut out: Vec<DVec2> = marks.iter().map(|&p| flip(p)).collect();
    for &(left, right) in &PAIRS {
        out.swap(left, right);
    }
    out
}

/// A thin plate's sag at a distance from where it is pushed.
fn sag(far: f64) -> f64 {
    if far > 1e-9 {
        far * far * far.ln()
    } else {
        0.0
    }
}

/// The views with each tilt that is not its turn's or nod's own taken out: a
/// head drawn leaning is turned upright where it is.
fn upright(drawn: &[(Camera, [DVec2; POINTS])], level: &Camera) -> Vec<(Camera, [DVec2; POINTS])> {
    let lean = |camera: &Camera| {
        let (turn, nod) = (camera.yaw / APART, (camera.pitch - level.pitch) / APART);
        [turn, turn * nod]
    };
    let columns: Vec<Vec<f64>> = (0..2)
        .map(|k| {
            let held = [0, 1].map(|row| if row == k { HOLD_TILT } else { 0.0 });
            let shown = drawn.iter().map(|(camera, _)| lean(camera)[k]);
            shown.chain(held).collect()
        })
        .collect();
    let tilts = drawn.iter().map(|(camera, _)| camera.roll);
    let found = &least_squares(&columns, &[tilts.chain([0.0; 2]).collect()], 1e-12)[0];
    drawn
        .iter()
        .map(|(camera, marks)| {
            let [turn, both] = lean(camera);
            let roll = found[0] * turn + found[1] * both;
            let by = DVec2::from_angle(roll - camera.roll);
            let place = |p: DVec2| camera.axis + by.rotate(p - camera.axis);
            (Camera { roll, ..*camera }, marks.map(place))
        })
        .collect()
}

/// What one fixed camera shows of the head at any pose: the solid turned
/// there, and what the drawn views add to it, eased between them. Each view
/// also counts as its mirror image, so a way no view turns is read off the
/// other.
#[derive(Debug, Clone)]
pub struct Atlas {
    points: [DVec3; POINTS],
    /// The axis the head turns about in the view facing the viewer.
    axis: DVec2,
    /// What sets every view's landmarks off from a symmetric face alike.
    own: Vec<DVec2>,
    poses: Vec<DVec2>,
    /// The pull of each pose, then of the level and the two slopes, on each
    /// landmark and last on the head's axis.
    pulls: Vec<Vec<DVec2>>,
}

impl Atlas {
    /// `drawn` holds the views' landmarks, all on the picture of the view
    /// facing the viewer, `level`.
    #[must_use]
    pub fn new(solid: &Solid, drawn: &[(Camera, [DVec2; POINTS])], level: &Camera) -> Self {
        let drawn = &upright(drawn, level);
        let mut own = vec![DVec2::ZERO; POINTS];
        for (camera, marks) in drawn {
            for ((own, mark), &p) in own.iter_mut().zip(marks).zip(&solid.points) {
                *own += (*mark - camera.sight(p).at) / drawn.len() as f64;
            }
        }
        let other = mirrored(&own);
        for (own, other) in own.iter_mut().zip(other) {
            *own = (*own - other) / 2.0;
        }
        let axis = dvec2(level.axis.x, 0.0);
        let (mut poses, mut added) = (Vec::new(), Vec::new());
        for (camera, marks) in drawn {
            let plain = Camera::level(camera.yaw, camera.pitch);
            let own_marks = marks.iter().zip(&own).zip(&solid.points);
            let mut views: Vec<DVec2> = own_marks
                .map(|((mark, own), &p)| *mark - *own - axis - plain.sight(p).at)
                .collect();
            let place = camera.axis - axis;
            let mut twin = mirrored(&views);
            views.push(place);
            twin.push(flip(place));
            let pose = dvec2(camera.yaw, camera.pitch) / APART;
            poses.extend([pose, flip(pose)]);
            added.extend([views, twin]);
        }
        let n = poses.len();
        let columns: Vec<Vec<f64>> = (0..n + 3)
            .map(|column| {
                (0..n + 3)
                    .map(|row| match (row < n, column < n) {
                        (true, true) if row == column => EASE,
                        (true, true) => sag(poses[row].distance(poses[column])),
                        (true, false) => plane(poses[row])[column - n],
                        (false, true) => plane(poses[column])[row - n],
                        (false, false) => 0.0,
                    })
                    .collect()
            })
            .collect();
        let targets: Vec<Vec<f64>> = (0..=POINTS)
            .flat_map(|mark| (0..2).map(move |axis| (mark, axis)))
            .map(|(mark, axis)| {
                let shown = added.iter().map(|view| view[mark][axis]);
                shown.chain([0.0; 3]).collect()
            })
            .collect();
        let found = least_squares(&columns, &targets, 1e-10);
        let pulls = (0..n + 3)
            .map(|k| {
                let pull = found.as_chunks::<2>().0.iter();
                pull.map(|[x, y]| dvec2(x[k], y[k])).collect()
            })
            .collect();
        Self {
            points: solid.points,
            axis,
            own,
            poses,
            pulls,
        }
    }

    fn added(&self, yaw: f64, pitch: f64) -> Vec<DVec2> {
        let pose = dvec2(yaw, pitch) / APART;
        let near = self.poses.iter().map(|&other| sag(pose.distance(other)));
        let mut out = vec![DVec2::ZERO; POINTS + 1];
        for (weight, pull) in near.chain(plane(pose)).zip(&self.pulls) {
            for (out, pull) in out.iter_mut().zip(pull) {
                *out += weight * *pull;
            }
        }
        out
    }

    /// The landmarks with the head at `yaw` and `pitch`.
    #[must_use]
    pub fn marks(&self, yaw: f64, pitch: f64) -> [DVec2; POINTS] {
        let plain = Camera::level(yaw, pitch);
        let added = self.added(yaw, pitch);
        std::array::from_fn(|point| {
            plain.sight(self.points[point]).at + added[point] + self.axis + self.own[point]
        })
    }

    /// Where the axis the head turns about is, with it at `yaw` and `pitch`.
    #[must_use]
    pub fn axis(&self, yaw: f64, pitch: f64) -> DVec2 {
        self.added(yaw, pitch)[POINTS] + self.axis
    }

    /// Where a mirror stands that shows the head turned the other way.
    #[must_use]
    pub const fn mirror(&self) -> f64 {
        self.axis.x
    }
}

const fn plane(pose: DVec2) -> [f64; 3] {
    [1.0, pose.x, pose.y]
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::face_landmarks::Landmark;

    /// A symmetric head with a pointed nose and receding cheeks.
    pub fn head() -> Solid {
        let mut points = [DVec3::ZERO; POINTS];
        for (index, &(left, right)) in PAIRS.iter().enumerate() {
            let x = 14.0 + 5.0 * (index % 7) as f64;
            let y = -30.0 + 6.0 * index as f64;
            let z = 60.0 - 0.02 * x * x + (index % 3) as f64;
            points[left] = dvec3(-x, y, z);
            points[right] = dvec3(x, y, z);
        }
        for (&point, (y, z)) in
            MIDDLE
                .iter()
                .zip([(55.0, 52.0), (10.0, 80.0), (30.0, 62.0), (36.0, 60.0)])
        {
            points[point] = dvec3(0.0, y, z);
        }
        Solid { points }
    }

    pub fn drawn(camera: &Camera) -> [DVec2; POINTS] {
        head().points.map(|p| camera.sight(p).at)
    }

    fn marks(camera: &Camera) -> Landmarks {
        drawn(camera).map(|at| Landmark { at, score: 1.0 })
    }

    /// The head filmed by the graph's one camera, leaning into its turn.
    pub fn view(yaw: f64, pitch: f64) -> Camera {
        Camera {
            yaw: yaw.to_radians(),
            pitch: pitch.to_radians(),
            roll: 0.0,
            scale: 1.0,
            axis: dvec2(100.0 + 0.2 * yaw, 90.0 - 0.1 * pitch),
        }
    }

    /// Nine cells, the middle one facing the viewer, and a drawing at `rest`.
    fn cameras(rest: (f64, f64), turned: [f64; 3]) -> Vec<Camera> {
        let mut out: Vec<Camera> = [14.0, 1.0, -11.0]
            .into_iter()
            .flat_map(|pitch| turned.map(|yaw| view(yaw, pitch)))
            .collect();
        out.push(drawing(rest));
        out
    }

    impl Camera {
        /// The same picture with the head turned and nodded as in `other`.
        pub fn posed(&self, other: &Self, axis: DVec2) -> Self {
            Self {
                yaw: other.yaw,
                pitch: other.pitch,
                axis,
                ..*self
            }
        }
    }

    /// The character's own drawing, tilted and larger.
    pub fn drawing(rest: (f64, f64)) -> Camera {
        Camera {
            roll: -0.12,
            scale: 3.7,
            axis: dvec2(640.0, 480.0),
            ..view(rest.0, rest.1)
        }
    }

    fn fitted(cameras: &[Camera]) -> (Solid, Vec<Camera>) {
        let marks: Vec<Landmarks> = cameras.iter().map(marks).collect();
        let shown: Vec<Shown<'_>> = marks
            .iter()
            .enumerate()
            .map(|(index, marks)| Shown {
                marks,
                asked: (index < 9)
                    .then(|| dvec2((index % 3) as f64 - 1.0, 1.0 - (index / 3) as f64) * 0.4),
            })
            .collect();
        fit(&shown, 4)
    }

    #[test]
    fn each_step_follows_the_slope_of_the_projection() {
        let camera = Camera {
            roll: 0.3,
            scale: 1.7,
            ..view(20.0, -12.0)
        };
        let p = dvec3(12.0, -7.0, 30.0);
        let sight = camera.sight(p);
        let step = 1e-6;
        for (axis, by) in [DVec3::X, DVec3::Y, DVec3::Z].into_iter().zip(sight.point) {
            let moved = (camera.sight(p + step * axis).at - sight.at) / step;
            assert!(moved.distance(by) < 1e-4, "{moved} {by}");
        }
        let lens = |k: usize| {
            let mut moved = camera;
            match k {
                0 => moved.yaw += step,
                1 => moved.pitch += step,
                2 => moved.roll += step,
                3 => moved.scale += step,
                4 => moved.axis.x += step,
                _ => moved.axis.y += step,
            }
            (moved.sight(p).at - sight.at) / step
        };
        for (k, by) in sight.lens.into_iter().enumerate() {
            assert!(lens(k).distance(by) < 1e-3, "{k}: {} {by}", lens(k));
        }
    }

    #[test]
    fn a_turned_and_tilted_drawing_is_read_at_its_own_pose() {
        for rest in [(0.0, 0.0), (-21.0, 4.0), (25.0, -6.0)] {
            let cameras = cameras(rest, [-29.0, 0.0, 31.0]);
            let (_, found) = fitted(&cameras);
            for (found, wanted) in found.iter().zip(&cameras) {
                let off = dvec2(found.yaw - wanted.yaw, found.pitch - wanted.pitch);
                assert!(off.length() < 1.5f64.to_radians(), "{found:?} {wanted:?}");
            }
        }
    }

    #[test]
    fn a_column_drawn_turned_the_other_way_is_read_where_it_is_drawn() {
        let cameras = cameras((24.0, -5.0), [26.0, 1.0, 29.0]);
        let (_, found) = fitted(&cameras);
        for row in 0..3 {
            assert!(found[3 * row].yaw > 20f64.to_radians(), "{found:?}");
        }
        assert!((found[9].yaw.to_degrees() - 24.0).abs() < 2.0);
    }

    #[test]
    fn a_row_drawn_leaning_leaves_the_turns_level() {
        let mut cameras = cameras((8.0, -3.0), [-28.0, 0.0, 31.0]);
        for camera in &mut cameras[..3] {
            camera.roll = -0.2;
        }
        let (solid, found) = fitted(&cameras);
        let views: Vec<_> = found[..9]
            .iter()
            .zip(&cameras)
            .map(|(found, camera)| (*found, drawn(camera)))
            .collect();
        let atlas = Atlas::new(&solid, &views, &found[4]);
        let tilt = |marks: [DVec2; POINTS]| (marks[PAIRS[0].1] - marks[PAIRS[0].0]).to_angle();
        for yaw in [-25.0f64, 0.0, 25.0] {
            let read = tilt(atlas.marks(yaw.to_radians(), 10f64.to_radians()));
            let off = (read - tilt(drawn(&view(yaw, 10.0)))).to_degrees();
            assert!(off.abs() < 2.0, "{yaw}: {off}");
        }
    }

    #[test]
    fn a_pose_no_view_shows_is_read_from_the_others_and_their_mirrors() {
        let cameras = cameras((0.0, 0.0), [26.0, 0.0, 30.0]);
        let (solid, found) = fitted(&cameras);
        let views: Vec<_> = found[..9]
            .iter()
            .zip(&cameras)
            .map(|(found, camera)| (*found, drawn(camera)))
            .collect();
        let atlas = Atlas::new(&solid, &views, &found[4]);
        for camera in [view(-28.0, 1.0), view(12.0, 5.0), view(-15.0, -10.0)] {
            let shown = atlas.marks(camera.yaw, camera.pitch);
            for (shown, wanted) in shown.iter().zip(drawn(&camera)) {
                assert!(shown.distance(wanted) < 1.5, "{shown} {wanted}");
            }
        }
    }
}
