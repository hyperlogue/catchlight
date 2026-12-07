use glam::{DVec2, dvec2};

use super::frame::{Anchors, Outline};
use super::layers::Rect;
use crate::ops::math::smoothstep;

#[derive(Debug, Clone, PartialEq)]
pub struct Tuning {
    pub turn_degrees: f64,
    pub nod_degrees: f64,
    pub nod_down: f64,
    pub shift_x: f64,
    pub shift_y: f64,
    pub turn_lift: f64,
    pub hair_shift: f64,
    pub skin_depth: f64,
    pub feature_depth: f64,
    pub feature_nod: f64,
    pub rim_soft: f64,
    pub nod_radius: f64,
    pub nod_up: f64,
    pub nod_side: f64,
    pub eye_nod_side: f64,
    pub relief: f64,
    pub brow_relief: f64,
    pub mouth_relief: f64,
    pub nose_relief: f64,
    pub hair_depth: f64,
    pub back_depth: f64,
    pub back_nod: f64,
    pub back_shell: f64,
    pub hang_depth: f64,
    pub hair_blur: f64,
    pub side_face: f64,
    pub crown_hold: f64,
    pub shell_depth: f64,
    pub crown_depth: f64,
    pub crown_back: f64,
    pub lock_side: f64,
    pub chin_lift: f64,
    pub jaw_up: f64,
    pub jaw_down: f64,
    pub cheek_bulge: f64,
    pub chin_relief: f64,
    pub chin_width: f64,
    pub headback_follow: f64,
    pub nod_shear: f64,
    pub head_depth: f64,
    pub iris_shift: f64,
    pub iris_far_shift: f64,
    pub iris_keep_width: f64,
    pub ear_tuck: f64,
    pub hair_roll_hold: f64,
    pub roll_degrees: f64,
    pub body_roll_degrees: f64,
    pub body_turn_degrees: f64,
    pub torso_depth: f64,
    pub turn_fade: f64,
    pub turn_camera: f64,
    pub breath_lift: f64,
    pub breath_widen: f64,
    /// Iris travel as a fraction of the eye opening (width, height).
    pub gaze_x: f64,
    pub gaze_y: f64,
    /// Multiplier on both eyebrow travels.
    pub brow_scale: f64,
    /// `Some(k)`: headwear blends from the hair field (0) toward the face field (1).
    /// `None` keeps headwear on the shared hair field (legacy).
    pub hood_follow: Option<f64>,
    /// Same blend for `hood back`; falls back to `hood_follow`.
    pub hood_back_follow: Option<f64>,
}

/// Per-model overrides of the measured tuning. Every field `None` = legacy build.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ModelTuning {
    pub gaze_x: Option<f64>,
    pub gaze_y: Option<f64>,
    pub brow_scale: Option<f64>,
    pub hood_follow: Option<f64>,
    pub hood_back_follow: Option<f64>,
}

impl ModelTuning {
    pub const KEYS: [&'static str; 5] = [
        "gaze-x",
        "gaze-y",
        "brow-scale",
        "hood-follow",
        "hood-back-follow",
    ];

    /// Reads one `key=value` pair; ranges are bounded so a typo cannot wreck a rig.
    pub fn set(&mut self, pair: &str) -> Result<(), String> {
        let (key, value) = pair
            .split_once('=')
            .ok_or_else(|| format!("expected key=value, got {pair:?}"))?;
        let value: f64 = value
            .trim()
            .parse()
            .map_err(|_| format!("{key}: {value:?} is not a number"))?;
        let (slot, lo, hi) = match key.trim() {
            "gaze-x" => (&mut self.gaze_x, 0.0, 0.5),
            "gaze-y" => (&mut self.gaze_y, 0.0, 0.5),
            "brow-scale" => (&mut self.brow_scale, 0.0, 4.0),
            "hood-follow" => (&mut self.hood_follow, 0.0, 1.0),
            "hood-back-follow" => (&mut self.hood_back_follow, 0.0, 1.0),
            other => {
                return Err(format!(
                    "no tuning {other:?}; known: {}",
                    Self::KEYS.join(", ")
                ));
            }
        };
        if !(lo..=hi).contains(&value) {
            return Err(format!("{key}={value} is outside {lo}..={hi}"));
        }
        *slot = Some(value);
        Ok(())
    }

    pub const fn apply(&self, t: &mut Tuning) {
        if let Some(v) = self.gaze_x {
            t.gaze_x = v;
        }
        if let Some(v) = self.gaze_y {
            t.gaze_y = v;
        }
        if let Some(v) = self.brow_scale {
            t.brow_scale = v;
        }
        if self.hood_follow.is_some() {
            t.hood_follow = self.hood_follow;
        }
        if self.hood_back_follow.is_some() {
            t.hood_back_follow = self.hood_back_follow;
        }
    }
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            turn_degrees: 21.6,
            nod_degrees: 4.5,
            nod_down: 1.0,
            shift_x: 17.0,
            shift_y: 0.0,
            turn_lift: 0.0,
            hair_shift: 0.0,
            skin_depth: 0.3,
            feature_depth: 0.7,
            feature_nod: 0.4,
            rim_soft: 0.12,
            nod_radius: 1.6,
            nod_up: 0.5,
            nod_side: 0.6,
            eye_nod_side: 0.2,
            relief: 0.15,
            brow_relief: 0.05,
            mouth_relief: -0.2,
            nose_relief: 0.3,
            hair_depth: 0.75,
            back_depth: 0.8,
            back_nod: 0.3,
            back_shell: 1.0,
            hang_depth: 0.2,
            hair_blur: 0.3,
            side_face: 1.0,
            crown_hold: 0.5,
            shell_depth: 1.1,
            crown_depth: 1.6,
            crown_back: 0.3,
            lock_side: 0.7,
            chin_lift: 6.0,
            jaw_up: 0.35,
            jaw_down: 0.1,
            cheek_bulge: 0.2,
            chin_relief: 0.3,
            chin_width: 0.45,
            headback_follow: 60.0,
            nod_shear: 1.0,
            head_depth: 1.3,
            iris_shift: 5.5,
            iris_far_shift: 1.5,
            iris_keep_width: 5.0,
            ear_tuck: 2.0,
            hair_roll_hold: 80.0,
            roll_degrees: 15.0,
            body_roll_degrees: 10.0,
            body_turn_degrees: 30.0,
            torso_depth: 65.0,
            turn_fade: 0.5,
            turn_camera: 2.5,
            breath_lift: 1.6,
            breath_widen: 2.0,
            gaze_x: 0.15,
            gaze_y: 0.1,
            brow_scale: 1.0,
            hood_follow: None,
            hood_back_follow: None,
        }
    }
}

#[must_use]
pub fn single_image_tuning(a: &Anchors) -> Tuning {
    let mut tuning = Tuning::default();
    if let Some(width) = a.nose_width.filter(|_| a.rx > 0.0) {
        let most = 2.0 * tuning.nose_relief;
        tuning.nose_relief = (most + (width / a.rx).min(most)) / 3.0;
    }
    tuning
}

fn soft_sqrt(s: f64, w: f64) -> f64 {
    let x = s / w;
    let log_sum = x.max(0.0) + (-x.abs()).exp().ln_1p();
    (w * log_sum).sqrt()
}

fn sign(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value.signum() }
}

#[derive(Debug, Clone, Copy)]
struct Pose {
    yaw: f64,
    pitch: f64,
    nod: f64,
    turn: f64,
    tilt: f64,
}

impl Pose {
    fn new(yaw: f64, pitch: f64, t: &Tuning) -> Self {
        let r = t.nod_down;
        let nod = f64::midpoint(1.0, r) * pitch + (1.0 - r) / 2.0 * pitch * pitch;
        Self {
            yaw,
            pitch,
            nod,
            turn: t.turn_degrees.to_radians() * yaw,
            tilt: t.nod_degrees.to_radians() * nod,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Surface {
    depth: f64,
    relief: f64,
    nod_relief: f64,
    chin: bool,
    nod_side: f64,
}

impl Surface {
    const fn skin(t: &Tuning) -> Self {
        Self {
            depth: t.skin_depth,
            relief: 0.0,
            nod_relief: 0.0,
            chin: true,
            nod_side: t.nod_side,
        }
    }
}

fn surface(a: &Anchors, p: DVec2, pose: &Pose, t: &Tuning, shape: &Surface) -> DVec2 {
    let x = p.x - a.cx;
    let u = x / a.rx;
    let radius = t.nod_radius * a.ry;
    let y = p.y - (a.cy - t.nod_up * a.ry);
    let w = y / radius;
    let rim = (1.0 - u * u).clamp(0.0, 1.0);
    let chin = if shape.chin {
        t.chin_relief * chin_bump(a, p, u, t)
    } else {
        0.0
    };
    let zt = a.rx * (shape.depth * soft_sqrt(1.0 - u * u, t.rim_soft) + shape.relief * rim + chin);
    let zn = radius
        * soft_sqrt(1.0 - w * w, t.rim_soft)
        * soft_sqrt(1.0 - shape.nod_side * u * u, t.rim_soft)
        + a.rx * (shape.nod_relief + shape.relief);
    let (turn_sin, turn_cos) = pose.turn.sin_cos();
    let (tilt_sin, tilt_cos) = pose.tilt.sin_cos();
    let dx = x * (turn_cos - 1.0) + zt * turn_sin + t.shift_x / 100.0 * a.rx * pose.yaw;
    let dy = y * (tilt_cos - 1.0) - zn * tilt_sin - t.shift_y / 100.0 * a.ry * pose.nod;
    dvec2(dx + cheek_bulge(a, p, u, pose, t), dy) + chin_lift(a, p, pose, t)
}

#[must_use]
pub fn skin(a: &Anchors, p: DVec2, yaw: f64, pitch: f64, t: &Tuning) -> DVec2 {
    surface(a, p, &Pose::new(yaw, pitch, t), t, &Surface::skin(t))
}

fn cheek_bulge(a: &Anchors, p: DVec2, u: f64, pose: &Pose, t: &Tuning) -> f64 {
    let v = (p.y - a.eye_y) / (a.chin_y - a.eye_y).max(1e-6);
    let far = (sign(pose.turn) * u).clamp(0.0, 1.2);
    t.cheek_bulge * a.rx * pose.turn.sin() * far * far * (-((v - 0.55) / 0.25).powi(2)).exp()
}

fn chin_bump(a: &Anchors, p: DVec2, u: f64, t: &Tuning) -> f64 {
    let v = smoothstep((p.y - a.mouth_y) / (a.chin_y - a.mouth_y).max(1e-6));
    v * (-(u / t.chin_width).powi(2)).exp()
}

fn chin_lift(a: &Anchors, p: DVec2, pose: &Pose, t: &Tuning) -> DVec2 {
    let x = p.x - a.cx;
    let hang = (1.0 - (p.y - a.chin_y) / (0.52 * a.ry)).clamp(0.0, 1.0);
    let lead = 0.1 * a.ry;
    let chin = ((p.y - a.mouth_y + lead) / (a.chin_y - a.mouth_y + lead).max(1e-6)).clamp(0.0, 1.0);
    let across = (-(x / a.rx / 1.1).powi(2)).exp();
    let dy = -pose.nod.max(0.0) * a.ry * t.chin_lift / 100.0 * chin * hang * across;
    let v = (p.y - a.eye_y) / (a.chin_y - a.eye_y).max(1e-6);
    let widen = if pose.pitch >= 0.0 {
        t.jaw_up * pose.pitch * smoothstep((v - 0.6) / 0.4)
    } else {
        t.jaw_down * pose.pitch * smoothstep((v - 0.5) / 0.5)
    };
    dvec2(x.clamp(-a.rx, a.rx) * widen * hang, dy)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    Eye,
    Brow,
    Nose,
    Mouth,
}

fn feature_relief(a: &Anchors, kind: Feature, p: DVec2, t: &Tuning) -> f64 {
    t.relief
        + match kind {
            Feature::Eye => 0.0,
            Feature::Brow => t.brow_relief,
            Feature::Mouth => t.mouth_relief,
            Feature::Nose => {
                let tip = a.nose.map_or(a.mouth_y, |nose| nose.y1);
                let down = (p.y - a.eye_y) / (tip - a.eye_y).max(1e-6);
                t.nose_relief * down.clamp(0.0, 1.0)
            }
        }
}

#[must_use]
pub fn feature(a: &Anchors, kind: Feature, p: DVec2, yaw: f64, pitch: f64, t: &Tuning) -> DVec2 {
    let mouth = a.mouth.filter(|_| kind == Feature::Mouth);
    let p = mouth.map_or(p, |mouth| {
        let held = mouth.pad(0.11, 0.0);
        p.clamp(dvec2(held.x0, held.y0), dvec2(held.x1, held.y1))
    });
    let pose = Pose::new(yaw, pitch, t);
    let shape = Surface {
        depth: t.feature_depth,
        relief: feature_relief(a, kind, p, t),
        nod_relief: t.feature_nod,
        chin: false,
        nod_side: if kind == Feature::Eye {
            t.eye_nod_side
        } else {
            t.nod_side
        },
    };
    let shift = mouth.map_or(0.0, |mouth| -0.2 * mouth.w() * pose.turn.sin());
    surface(a, p, &pose, t, &shape) + dvec2(shift, 0.0)
}

const BLUR: [(f64, f64); 5] = [
    (-2.0, 0.135_335_283_236_612_7),
    (-1.0, 0.606_530_659_712_633_4),
    (0.0, 1.0),
    (1.0, 0.606_530_659_712_633_4),
    (2.0, 0.135_335_283_236_612_7),
];

#[must_use]
pub fn hair(a: &Anchors, p: DVec2, yaw: f64, pitch: f64, front: bool, t: &Tuning) -> DVec2 {
    let pose = Pose::new(yaw, pitch, t);
    let sigma = t.hair_blur * a.rx;
    if sigma <= 0.0 {
        return sharp_hair(a, p, &pose, front, t);
    }
    let mut out = DVec2::ZERO;
    let mut total = 0.0;
    for (i, across) in BLUR {
        for (j, down) in BLUR {
            let weight = across * down;
            out += weight * sharp_hair(a, p + dvec2(i, j) * sigma, &pose, front, t);
            total += weight;
        }
    }
    out / total
}

fn sharp_hair(a: &Anchors, p: DVec2, pose: &Pose, front: bool, t: &Tuning) -> DVec2 {
    let (turn_sin, turn_cos) = pose.turn.sin_cos();
    let x = p.x - a.cx;
    let side = smoothstep((x.abs() / a.rx - t.lock_side) / 0.25);
    let hang_y = if front { a.eye_y } else { a.cy };
    let y = p.y - side * fold(p.y - hang_y, 0.3 * a.ry);
    let back = ball_depth(a, x, y, &a.outline);
    let s = if front {
        ball_depth(a, x, y, &a.front_outline)
    } else {
        back
    };
    let unit = t.shift_x / 100.0 * a.rx * pose.yaw;
    let shift = unit * (t.hair_shift + (1.0 - t.hair_shift) * if front { back } else { s });
    let depth = a.rx * s * if front { t.hair_depth } else { -t.back_depth };
    let dx = depth * turn_sin + shift;
    let edge = outline_reach(a, x, y, &a.outline).powi(2).clamp(0.0, 1.0);
    let shell = shell_edge(a, x, y, pose, t);
    let below = smoothstep((p.y - hang_y) / (0.3 * a.ry).max(1.0));
    let edge = edge * dvec2(shell.x * (1.0 - side * below), shell.y);
    let under = dvec2(p.x, y);
    let nodding = Pose::new(0.0, pose.pitch, t);
    let scalp = Surface {
        nod_relief: t.feature_nod,
        ..Surface::skin(t)
    };
    let under_dy = surface(a, under, &nodding, t, &scalp).y - chin_lift(a, under, pose, t).y;
    let under_dy = under_dy * crown_share(a, y, t, x);
    if front {
        let rim = s * (x * (turn_cos - 1.0) + unit) + (1.0 - s) * shift;
        let far = if x * pose.yaw < 0.0 { 1.0 } else { 0.0 };
        let hang = side * down_from_crown(a, p) * far;
        let moved = dvec2(dx * (1.0 - hang) + rim * hang, under_dy) + edge;
        let (w, ear) = ear_columns(a, p, pose, t);
        return moved * (1.0 - w) + ear * w;
    }
    let dy = -depth * pose.tilt.sin() - t.shift_y / 100.0 * a.ry * pose.nod;
    let crown = 1.0 - smoothstep((y - a.face.y0) / (0.5 * a.ry).max(1.0));
    let hang = side * smoothstep((p.y - hang_y) / (0.6 * a.ry).max(1.0));
    let w = (t.back_nod + (1.0 - t.back_nod) * crown).max(hang);
    let dome = 1.0 - smoothstep((y - a.chin_y) / (0.5 * a.ry).max(1.0));
    let shell = a.rx * s * t.back_shell * t.hair_depth * turn_sin + shift;
    let dx = dx * (1.0 - dome) + shell * dome - hang * t.hang_depth * a.rx * turn_sin;
    dvec2(dx, dy * (1.0 - w) + under_dy * w) + edge
}

fn ball_depth(a: &Anchors, x: f64, y: f64, outline: &Outline) -> f64 {
    let left = x < 0.0;
    let share = outline.half(left, y) / outline.half(left, a.eye_y);
    let reach = outline_reach(a, x, y, outline);
    (1.0 - reach * reach).clamp(0.0, 1.0) * share.clamp(0.0, 1.0)
}

fn fold(u: f64, width: f64) -> f64 {
    let u = u.max(0.0);
    if u < width {
        u * u / (2.0 * width)
    } else {
        u - width / 2.0
    }
}

fn stretch(angle: f64, depth: f64) -> f64 {
    let (sin, cos) = angle.sin_cos();
    (cos * cos + (depth * sin).powi(2)).sqrt()
}

fn shell_edge(a: &Anchors, x: f64, y: f64, pose: &Pose, t: &Tuning) -> DVec2 {
    let half = a.outline.half(x < 0.0, y);
    let dx = sign(x) * x.abs().min(half) * (stretch(pose.turn, t.shell_depth) - 1.0);
    let behind = 1.0 - smoothstep((y - a.cy) / (0.3 * a.ry).max(1.0) + 0.5);
    let dy = (y - a.cy).min(0.0) * (stretch(pose.tilt, t.crown_depth) - 1.0)
        + t.crown_back * a.ry * pose.tilt.sin() * behind;
    dvec2(dx, dy)
}

#[must_use]
pub fn face(a: &Anchors, p: DVec2, yaw: f64, pitch: f64, t: &Tuning) -> DVec2 {
    let moved = skin(a, p, yaw, pitch, t);
    if yaw == 0.0 {
        return moved;
    }
    let near = -sign(yaw) * (p.x - a.cx) / near_half(a, p, yaw);
    moved
        + dvec2(
            skull_side(a, p, yaw, t) * smoothstep((near - 0.35) / 0.5),
            0.0,
        )
}

#[must_use]
pub fn skull(a: &Anchors, p: DVec2, yaw: f64, pitch: f64, t: &Tuning) -> DVec2 {
    skin(a, p, yaw, pitch, t) * dvec2(t.headback_follow / 100.0, 1.0)
}

#[must_use]
pub fn ear(a: &Anchors, p: DVec2, yaw: f64, pitch: f64, t: &Tuning) -> DVec2 {
    let tuck = if (p.x - a.cx) * yaw > 0.0 {
        t.ear_tuck
    } else {
        1.0
    };
    skin(a, p, yaw, pitch, t) + dvec2(skull_side(a, p, yaw, t) * tuck, 0.0)
}

#[must_use]
pub fn head_placement(a: &Anchors, p: DVec2, yaw: f64, pitch: f64, t: &Tuning) -> DVec2 {
    let pose = Pose::new(yaw, pitch, t);
    let y = p.y - (a.cy - t.nod_up * a.ry);
    dvec2(
        y * pose.tilt.sin() * pose.turn.sin() * t.nod_shear,
        -t.turn_lift / 100.0 * a.ry * yaw * yaw,
    )
}

fn near_half(a: &Anchors, p: DVec2, yaw: f64) -> f64 {
    a.head_outline.half(yaw > 0.0, p.y).max(1.0)
}

fn skull_side(a: &Anchors, p: DVec2, yaw: f64, t: &Tuning) -> f64 {
    let turn = t.turn_degrees.to_radians() * yaw;
    let widen = stretch(turn, t.head_depth) - turn.cos();
    let ears = a.ears.values().map(|ear| ear.y1).reduce(f64::max);
    let bottom = ears.unwrap_or(a.mouth_y);
    let hold = 1.0 - smoothstep((p.y - bottom) / (a.chin_y - bottom).max(1.0));
    -sign(yaw) * near_half(a, p, yaw) * widen * hold
}

fn down_from_crown(a: &Anchors, p: DVec2) -> f64 {
    smoothstep((p.y - a.crown_y) / (a.eye_y - a.crown_y).max(1.0))
}

fn ear_columns(a: &Anchors, p: DVec2, pose: &Pose, t: &Tuning) -> (f64, DVec2) {
    let brow = down_from_crown(a, p);
    let mut best = (0.0, DVec2::ZERO);
    for ear in a.ears.values() {
        let out = (ear.x0 - p.x).max(p.x - ear.x1).max(0.0);
        let w = smoothstep(1.0 - out / (0.6 * a.rx)) * brow;
        if w > best.0 {
            let level = dvec2(p.x, ear.cy());
            best = (w, surface(a, level, pose, t, &Surface::skin(t)));
        }
    }
    best
}

fn outline_reach(a: &Anchors, x: f64, y: f64, outline: &Outline) -> f64 {
    let up = ((a.face.y0 - y) / (a.face.y0 - a.crown_y).max(1.0)).clamp(0.0, 1.0);
    ((x / outline.half(x < 0.0, y)).powi(2) + up * up).sqrt()
}

fn crown_share(a: &Anchors, y: f64, t: &Tuning, x: f64) -> f64 {
    if y >= a.face.y0 {
        return 1.0;
    }
    let radius = (a.cy - a.crown_y).max(1.0);
    let depth = |y: f64| soft_sqrt(1.0 - ((y - a.cy) / radius).powi(2), 0.02);
    let top = (depth(y) / depth(a.face.y0)).min(1.0);
    let side = soft_sqrt(1.0 - (x / a.outline.half(x < 0.0, y)).powi(2), 0.02);
    let above = smoothstep((a.face.y0 - y) / (0.3 * a.ry).max(1.0));
    let share = top * (1.0 - above * (1.0 - side.min(1.0)));
    1.0 - t.crown_hold * (1.0 - share)
}

#[must_use]
pub fn iris(region: &Rect, p: DVec2, far: bool, yaw: f64, t: &Tuning) -> DVec2 {
    let (keep, shift) = if far {
        (t.iris_keep_width, t.iris_far_shift)
    } else {
        (t.iris_keep_width / 5.0, t.iris_shift)
    };
    let across = p.x - region.x0 - 0.5 * region.w();
    let dx = across * keep * yaw.abs() - region.w() * yaw * shift;
    dvec2(dx / 100.0, 0.0)
}

#[must_use]
pub fn head_roll(
    p: DVec2,
    pivot: DVec2,
    chin_y: f64,
    reach: f64,
    degrees: f64,
    hold: f64,
) -> DVec2 {
    let weight = smoothstep((p.y - chin_y) / reach.max(1.0)) * hold;
    let turn = DVec2::from_angle(-(degrees.to_radians() * (1.0 - weight)));
    pivot + turn.rotate(p - pivot)
}

#[must_use]
pub fn neck_lean(p: DVec2, pivot: DVec2, jaw_y: f64, join_y: f64, degrees: f64) -> DVec2 {
    let top = dvec2(p.x, p.y.min(jaw_y));
    let turn = DVec2::from_angle(-degrees.to_radians());
    let moved = pivot + turn.rotate(top - pivot) - top;
    p + moved * smoothstep((join_y - p.y) / (join_y - jaw_y).max(1.0))
}

#[must_use]
pub fn breath(
    p: DVec2,
    a: &Anchors,
    centre_x: f64,
    half_width: f64,
    amount: f64,
    t: &Tuning,
) -> DVec2 {
    let length = a.waist_y - a.shoulder_y;
    let rise = smoothstep((a.waist_y - p.y) / length);
    let chest_y = a.shoulder_y + length * 0.3;
    let chest = rise * (-((p.y - chest_y) / (length * 0.45)).powi(2)).exp();
    let across = (p.x - centre_x).clamp(-half_width, half_width);
    p + amount / 100.0
        * dvec2(
            across * t.breath_widen * chest,
            -t.breath_lift * length * rise,
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::frame::{measure, tests::portrait};

    fn close(a: DVec2, b: DVec2) {
        assert!((a - b).length() < 1e-9, "{a} != {b}");
    }

    fn mirrored(a: &Anchors, p: DVec2) -> DVec2 {
        dvec2(2.0 * a.cx - p.x, p.y)
    }

    #[test]
    fn nothing_moves_at_rest() {
        let a = measure(&portrait()).unwrap();
        let t = single_image_tuning(&a);
        for p in [dvec2(130.0, 60.0), dvec2(180.0, 140.0), dvec2(90.0, 170.0)] {
            for moved in [
                skin(&a, p, 0.0, 0.0, &t),
                face(&a, p, 0.0, 0.0, &t),
                skull(&a, p, 0.0, 0.0, &t),
                ear(&a, p, 0.0, 0.0, &t),
                hair(&a, p, 0.0, 0.0, true, &t),
                hair(&a, p, 0.0, 0.0, false, &t),
                feature(&a, Feature::Mouth, p, 0.0, 0.0, &t),
                head_placement(&a, p, 0.0, 0.0, &t),
                iris(&a.face, p, true, 0.0, &t),
                breath(p, &a, 150.0, 40.0, 0.0, &t) - p,
                head_roll(p, dvec2(150.0, 160.0), 160.0, 30.0, 0.0, 0.8) - p,
                neck_lean(p, dvec2(150.0, 160.0), 160.0, 180.0, 0.0) - p,
            ] {
                close(moved, DVec2::ZERO);
            }
        }
    }

    #[test]
    fn a_turn_to_either_side_is_a_mirror_image() {
        let mut a = measure(&portrait()).unwrap();
        let t = single_image_tuning(&a);
        a.ears.clear();
        for p in [dvec2(130.0, 60.0), dvec2(180.0, 140.0), dvec2(90.0, 170.0)] {
            let q = mirrored(&a, p);
            for field in [
                skin,
                face,
                skull,
                ear,
                |a: &Anchors, p, yaw, pitch, t: &Tuning| hair(a, p, yaw, pitch, true, t),
                |a: &Anchors, p, yaw, pitch, t: &Tuning| hair(a, p, yaw, pitch, false, t),
                |a: &Anchors, p, yaw, pitch, t: &Tuning| {
                    feature(a, Feature::Nose, p, yaw, pitch, t)
                },
            ] {
                let moved = field(&a, p, 0.7, 0.4, &t);
                let other = field(&a, q, -0.7, 0.4, &t);
                close(moved, dvec2(-other.x, other.y));
                assert!(moved.length() > 0.1);
            }
        }
    }

    #[test]
    fn a_head_rolls_about_its_chin_and_the_neck_follows() {
        let pivot = dvec2(10.0, 20.0);
        let up = dvec2(10.0, 0.0);
        close(
            head_roll(up, pivot, 20.0, 5.0, 90.0, 0.8),
            dvec2(-10.0, 20.0),
        );
        let down = dvec2(10.0, 40.0);
        let held = head_roll(down, pivot, 20.0, 5.0, 90.0, 1.0);
        close(held, down);
        close(neck_lean(down, pivot, 20.0, 30.0, 90.0), down);
        close(neck_lean(up, pivot, 20.0, 30.0, 90.0), dvec2(-10.0, 20.0));
    }

    #[test]
    fn a_wide_nose_stands_out_further() {
        let mut a = measure(&portrait()).unwrap();
        let mut relief = |width| {
            a.nose_width = width;
            single_image_tuning(&a).nose_relief
        };
        assert_eq!(relief(None), 0.3);
        assert!((relief(Some(0.0)) - 0.2).abs() < 1e-12);
        assert!((relief(Some(1e6)) - 0.4).abs() < 1e-12);
    }
}

#[cfg(test)]
mod model_tuning_tests {
    use super::*;

    #[test]
    fn default_overrides_change_nothing() {
        let mut t = Tuning::default();
        ModelTuning::default().apply(&mut t);
        assert_eq!(t, Tuning::default());
    }

    #[test]
    fn set_reads_and_bounds_pairs() {
        let mut m = ModelTuning::default();
        m.set("hood-follow=0.5").unwrap();
        m.set("gaze-x=0.25").unwrap();
        assert_eq!(m.hood_follow, Some(0.5));
        assert_eq!(m.gaze_x, Some(0.25));
        assert!(m.set("hood-follow=7").is_err());
        assert!(m.set("nope=1").is_err());
        assert!(m.set("gaze-y").is_err());
        let mut t = Tuning::default();
        m.apply(&mut t);
        assert_eq!((t.hood_follow, t.gaze_x, t.gaze_y), (Some(0.5), 0.25, 0.1));
    }
}
