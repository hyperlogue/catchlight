use glam::{DVec2, dvec2};

use super::frame::{Anchors, Outline};
use super::layers::Rect;
use crate::grid::Grid;
use crate::ops::math::smoothstep;
use crate::ops::par;
use crate::ops::sample::Cubic;

macro_rules! tuning {
    ($($(#[doc = $doc:literal])* $field:ident: $default:expr,)*) => {
        /// The numbers that shape a rig's motion. Each one can be overridden
        /// by name, as `--tune <name>=<value>` on the command line.
        #[derive(Debug, Clone, PartialEq)]
        pub struct Tuning {
            $($(#[doc = $doc])* pub $field: f64,)*
        }

        impl Default for Tuning {
            fn default() -> Self {
                Self { $($field: $default,)* }
            }
        }

        impl Tuning {
            pub const KEYS: &[&str] = &[$(stringify!($field)),*];

            /// Every key with its default, its accepted range and what it
            /// means, for a person choosing overrides.
            #[must_use]
            pub fn described() -> Vec<TuningKey> {
                vec![$(TuningKey {
                    key: stringify!($field),
                    default: $default,
                    range: range(stringify!($field)),
                    doc: concat!($($doc),*).trim(),
                },)*]
            }

            pub(crate) fn slot(&mut self, key: &str) -> Option<&mut f64> {
                match key {
                    $(stringify!($field) => Some(&mut self.$field),)*
                    _ => None,
                }
            }

            pub(crate) fn value(&self, key: &str) -> Option<f64> {
                match key {
                    $(stringify!($field) => Some(self.$field),)*
                    _ => None,
                }
            }
        }
    };
}

tuning! {
    /// Head turn in degrees at full yaw. Also limits guided playback unless
    /// overridden or a turn share is set.
    turn_degrees: 21.6,
    /// Head nod in degrees at full pitch. Also limits guided playback unless
    /// it or nod down is overridden or a nod share is set.
    nod_degrees: 9.0,
    nod_down: 1.0,
    /// The share of the head turn that full yaw plays, 0..1. At 0, the
    /// default, a turn fitted to a head graph plays up to 21.6 degrees
    /// unless turn degrees is set, and any other turn plays whole.
    turn_share: 0.0,
    /// The share of the head nod that full pitch plays, 0..1. At 0, the
    /// default, a nod fitted to a head graph plays up to 9 degrees unless
    /// nod degrees or nod down is set, and any other nod plays whole.
    nod_share: 0.0,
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
    nod_shear: 1.0,
    head_depth: 1.3,
    iris_shift: 5.5,
    iris_far_shift: 1.5,
    iris_keep_width: 5.0,
    ear_tuck: 2.0,
    hair_roll_hold: 80.0,
    roll_degrees: 15.0,
    /// Set explicitly to replace automatic chin following with a fixed neck
    /// lean in degrees at a full head turn.
    neck_follow_degrees: 19.0,
    body_roll_degrees: 10.0,
    body_turn_degrees: 30.0,
    torso_depth: 65.0,
    turn_fade: 0.5,
    turn_camera: 2.5,
    breath_lift: 1.6,
    breath_widen: 2.0,
    /// Iris travel sideways, as a share of the room between the iris and
    /// the eye corner it moves toward.
    gaze_x: 0.6,
    /// Iris travel up and down, as a share of the eye opening's height.
    gaze_y: 0.1,
    /// Brow travel up and down, as a share of the face's half height.
    brow_lift: 0.07,
    /// Extra travel at the brow's inner end, as a share of the face's half
    /// height.
    brow_inner: 0.12,
    /// Multiplier on both brow travels.
    brow_scale: 1.0,
    /// The share of the gap between a brow and the eye that a lowered brow
    /// always keeps.
    brow_keep: 0.5,
    /// How far headwear follows the face rather than the front hair, 0..1.
    headwear_follow: 0.5,
    /// How much of the face's motion tracked in a head graph the turn and
    /// nod follow, beyond what the other tunings give them, 0..1.
    head_track: 1.0,
}

/// A tuning key as [`Tuning::described`] lists it. `doc` is empty for a key
/// that is not described.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TuningKey {
    pub key: &'static str,
    pub default: f64,
    pub range: (f64, f64),
    pub doc: &'static str,
}

fn range(key: &str) -> (f64, f64) {
    match key {
        "gaze_x" | "gaze_y" | "headwear_follow" | "brow_keep" | "head_track" | "turn_share"
        | "nod_share" => (0.0, 1.0),
        "brow_scale" => (0.0, 4.0),
        _ => (f64::MIN, f64::MAX),
    }
}

/// One value that replaces the measured tuning, read from `name=value`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Override {
    key: &'static str,
    value: f64,
}

impl std::str::FromStr for Override {
    type Err = String;

    fn from_str(pair: &str) -> Result<Self, String> {
        let (key, value) = pair
            .split_once('=')
            .ok_or_else(|| format!("expected name=value, got {pair:?}"))?;
        let name = key.trim().replace('-', "_");
        let value: f64 = value
            .trim()
            .parse()
            .map_err(|_| format!("{name}: {value:?} is not a number"))?;
        Self::of(&name, value)
    }
}

impl Override {
    pub(crate) const fn new(key: &'static str, value: f64) -> Self {
        Self { key, value }
    }

    /// `value` for the tuning `key`, refused for an unknown key or a value
    /// outside its range.
    pub fn of(key: &str, value: f64) -> Result<Self, String> {
        let key = Tuning::KEYS
            .iter()
            .find(|k| **k == key)
            .ok_or_else(|| format!("no tuning {key:?}; one of {}", Tuning::KEYS.join(", ")))?;
        let (lo, hi) = range(key);
        if !(lo..=hi).contains(&value) {
            return Err(format!("{key}={value} is outside {lo}..={hi}"));
        }
        Ok(Self { key, value })
    }

    #[must_use]
    pub const fn key(&self) -> &'static str {
        self.key
    }

    #[must_use]
    pub const fn value(&self) -> f64 {
        self.value
    }
}

impl Tuning {
    pub fn apply(&mut self, overrides: &[Override]) {
        for o in overrides {
            if let Some(slot) = self.slot(o.key) {
                *slot = o.value;
            }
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
    let x = p.x - a.axis;
    let u = x / a.rx;
    let radius = t.nod_radius * a.ry;
    let y = p.y - (a.cy - t.nod_up * a.ry);
    let w = y / radius;
    let rim = (1.0 - u * u).clamp(0.0, 1.0);
    let chin = if shape.chin {
        t.chin_relief * chin_bump(a, p)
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
    // Eased in from the face's middle and straight out to the cheek, so the
    // jaw takes no bend from it; round over the cheekbone, and closing below
    // it as a parabola that stays concave down to the chin.
    let across = if far < 0.2 {
        far * far / 0.4
    } else {
        far - 0.1
    };
    let rise = (v - 0.55) / 0.4;
    let down = if rise < 0.0 {
        (-rise * rise).exp()
    } else {
        (1.0 - rise * rise / 2.0).max(0.0)
    };
    t.cheek_bulge * a.rx * pose.turn.sin() * across * down
}

/// How far the chin stands out at `p`: fully at its tip, falling straight to
/// nothing at the jaw's widest. Taking the farther of the two ways out keeps
/// any straight line of the jaw straight or bulging as the chin moves, never
/// dented.
fn chin_bump(a: &Anchors, p: DVec2) -> f64 {
    let x = p.x - a.cx;
    let across = x.abs() / a.jaw[usize::from(x >= 0.0)].max(1.0);
    let up = (a.chin_y - p.y) / (a.chin_y - a.jaw_y).max(1e-6);
    (1.0 - across.max(up)).clamp(0.0, 1.0)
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
        t.jaw_down * pose.pitch * smoothstep((v - 0.2) / 0.9)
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

/// [`hair`] at many points. Its blur leaves nothing finer than itself, so a
/// lattice stands in for points that lie denser, with every `STRIDE`th node
/// a sample of the blur.
#[must_use]
pub fn hair_at(
    a: &Anchors,
    points: &[DVec2],
    yaw: f64,
    pitch: f64,
    front: bool,
    t: &Tuning,
) -> Vec<DVec2> {
    const STRIDE: usize = 4;
    const BLURRED: usize = 2 * STRIDE;
    const MARGIN: usize = BLURRED + 3;
    let step = t.hair_blur * a.rx / STRIDE as f64;
    let bounds = Rect::of(points);
    let nodes = |length: f64| (length / step).ceil() + (2 * MARGIN + 1) as f64;
    let (h, w) = (nodes(bounds.h()), nodes(bounds.w()));
    let samples = (BLUR.len() * BLUR.len() * points.len()) as f64;
    // Never so when nothing is blurred, or a bound is not finite.
    let dense = h * w < samples;
    if !dense {
        return par::map(points, |&p| hair(a, p, yaw, pitch, front, t));
    }
    let pose = Pose::new(yaw, pitch, t);
    let origin = dvec2(bounds.x0, bounds.y0) - step * MARGIN as f64;
    let sharp = Grid::par_from_fn(h as usize, w as usize, |y, x| {
        sharp_hair(
            a,
            origin + dvec2(x as f64, y as f64) * step,
            &pose,
            front,
            t,
        )
    });
    let total: f64 = BLUR.iter().map(|(_, weight)| weight).sum();
    let blurred = |at: &dyn Fn(usize) -> DVec2| {
        let samples = (0..).step_by(STRIDE).zip(BLUR);
        samples
            .map(|(i, (_, weight))| at(i) * weight)
            .sum::<DVec2>()
            / total
    };
    let (rows, columns) = (sharp.h() - 2 * BLURRED, sharp.w() - 2 * BLURRED);
    let across = Grid::from_fn(sharp.h(), columns, |y, x| blurred(&|i| sharp[(y, x + i)]));
    let down = Grid::from_fn(rows, columns, |y, x| blurred(&|i| across[(y + i, x)]));
    let [dx, dy] = [0, 1].map(|axis| Cubic::new(&down.map(|shift| shift[axis])));
    par::range(points.len(), |i| {
        let at = (points[i] - origin) / step - BLURRED as f64;
        dvec2(dx.at(at.y, at.x), dy.at(at.y, at.x))
    })
}

fn sharp_hair(a: &Anchors, p: DVec2, pose: &Pose, front: bool, t: &Tuning) -> DVec2 {
    let (turn_sin, turn_cos) = pose.turn.sin_cos();
    let x = p.x - a.axis;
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
    let wide = |turn| stretch(turn, t.shell_depth);
    let widen = wide(a.facing + pose.turn) / wide(a.facing) - 1.0;
    let dx = sign(x) * x.abs().min(half) * widen;
    let behind = 1.0 - smoothstep((y - a.cy) / (0.3 * a.ry).max(1.0) + 0.5);
    let dy = (y - a.cy).min(0.0) * (stretch(pose.tilt, t.crown_depth) - 1.0)
        + t.crown_back * a.ry * pose.tilt.sin() * behind;
    dvec2(dx, dy)
}

#[must_use]
pub fn face(a: &Anchors, p: DVec2, yaw: f64, pitch: f64, t: &Tuning) -> DVec2 {
    skin(a, p, yaw, pitch, t) + dvec2(side_shift(a, p, yaw, t), 0.0)
}

fn side_shift(a: &Anchors, p: DVec2, yaw: f64, t: &Tuning) -> f64 {
    let x = p.x - a.axis;
    let half = a.head_outline.half(x < 0.0, p.y).max(1.0);
    let swing = sign(x) * half * Turned::new(a, x, yaw, t).near(t);
    swing * skull_hold(a, p) * smoothstep((x.abs() / half - 0.35) / 0.5)
}

/// The back of the head seen as a ball on each side: the rest skull above
/// its widest row, straight down to the ears' middle, then a quarter ellipse
/// closing a little below their lobes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cranium {
    /// The widest row of the skull above the ears.
    pub equator: f64,
    /// How far the ball reaches from the face's middle at the equator, on
    /// the left then the right.
    pub width: [f64; 2],
    /// Where the ball starts to close, and where the ears end.
    pub waist: f64,
    pub lobe: f64,
    /// Where the ball closes.
    pub bottom: f64,
}

/// How far below the ears' lobes the ball closes, as a share of the way
/// from their middle down to the lobes.
const BALL_BELOW: f64 = 0.5;

impl Cranium {
    #[must_use]
    pub fn of(a: &Anchors) -> Self {
        let ears = &a.ears;
        let (top, lobe) = if ears.is_empty() {
            (a.eye_y, a.eye_y + 0.5 * (a.mouth_y - a.eye_y))
        } else {
            let count = ears.len() as f64;
            (
                ears.values().map(|ear| ear.y0).sum::<f64>() / count,
                ears.values().map(|ear| ear.y1).sum::<f64>() / count,
            )
        };
        let widest = |left: bool| {
            let outline = &a.head_outline;
            let widths = if left { &outline.left } else { &outline.right };
            outline
                .ys
                .iter()
                .copied()
                .zip(widths.iter().copied())
                .filter(|&(y, _)| y <= top && y >= a.face.y0)
                .fold((top, outline.half(left, top)), |best, row| {
                    if row.1 > best.1 { row } else { best }
                })
        };
        let (left, right) = (widest(true), widest(false));
        let equator = left.0.max(right.0);
        let waist = f64::midpoint(top, lobe).max(equator);
        Self {
            equator,
            width: [left.1, right.1],
            waist,
            lobe,
            bottom: lobe + BALL_BELOW * (lobe - waist).max(0.0),
        }
    }

    // Meet the jaw with a common tangent so a cell spanning the join
    // cannot pull a second stroke out from behind the face.
    pub(super) fn above_lobe(&self, y: f64) -> f64 {
        1.0 - smoothstep((y - self.waist) / (self.lobe - self.waist).max(1.0))
    }

    /// How far the ball reaches from the face's middle at row `y`; past the
    /// equator upward it is unbounded, the rest skull bounding it there.
    #[must_use]
    pub fn half(&self, left: bool, y: f64) -> f64 {
        if y <= self.equator {
            return f64::INFINITY;
        }
        let width = self.width[usize::from(!left)];
        if y <= self.waist {
            return width;
        }
        let down = (y - self.waist) / (self.bottom - self.waist).max(1.0);
        width * (1.0 - down * down).max(0.0).sqrt()
    }

    /// Whether the ball, cut from the face at rest, holds `p` on the face.
    #[must_use]
    pub fn holds(&self, a: &Anchors, p: DVec2) -> bool {
        p.y <= self.lobe || (p.x - a.axis).abs() <= self.half(p.x < a.axis, p.y)
    }
}

/// The back of the head: the face's side swung out, and on the side the
/// head turns from, filled out to the ball where the face narrows inside it.
#[must_use]
pub fn ball(a: &Anchors, p: DVec2, yaw: f64, pitch: f64, t: &Tuning) -> DVec2 {
    skin(a, p, yaw, pitch, t) + dvec2(ball_shift(a, p, yaw, t), 0.0)
}

fn ball_shift(a: &Anchors, p: DVec2, yaw: f64, t: &Tuning) -> f64 {
    let x = p.x - a.axis;
    let turned = Turned::new(a, x, yaw, t);
    let shown = turned.shown();
    if shown == 0.0 {
        return 0.0;
    }
    let shift = side_shift(a, p, yaw, t);
    let cranium = Cranium::of(a);
    if p.y <= cranium.equator {
        return shift;
    }
    let left = x < 0.0;
    let rest = a.head_outline.half(left, p.y).max(1.0);
    let full = (cranium.half(left, p.y) / rest).clamp(1.0, 2.0);
    let swell = x * (full - 1.0) * shown * smoothstep((x.abs() / rest - 0.35) / 0.5);
    let hidden = shift * on_ball(a, p);
    hidden + (shift + swell - hidden) * cranium.above_lobe(p.y)
}

/// How far the face at `p` rides the ball rather than the skin: its top
/// does, down to the brows.
#[must_use]
pub fn on_ball(a: &Anchors, p: DVec2) -> f64 {
    on_ball_between(crown_rows(a), p.y)
}

/// The rows between which the face leaves the ball for the skin.
#[must_use]
pub fn crown_rows(a: &Anchors) -> (f64, f64) {
    let brows = a
        .brows
        .values()
        .map(|brow| brow.y0)
        .reduce(f64::min)
        .unwrap_or(a.eye_y - 0.3 * (a.eye_y - a.face.y0));
    (a.face.y0 + 0.35 * (brows - a.face.y0), brows)
}

#[must_use]
pub fn on_ball_between((top, brows): (f64, f64), y: f64) -> f64 {
    1.0 - smoothstep((y - top) / (brows - top).max(1.0))
}

/// The face: its top on the ball, the rest on the skin.
#[must_use]
pub fn crowned(a: &Anchors, p: DVec2, yaw: f64, pitch: f64, t: &Tuning) -> DVec2 {
    let skin = skin(a, p, yaw, pitch, t);
    let on = on_ball(a, p);
    if on == 0.0 {
        return skin;
    }
    skin + dvec2(ball_shift(a, p, yaw, t) * on, 0.0)
}

/// The share of the head side's swing the ear the head turns from follows:
/// it sits nearer the turn's axis than the back of the head, which shows
/// past it.
pub const EAR_SWING: f64 = 0.4;

/// The ear the head turns toward tucks behind the face; the other keeps
/// between the face and the head's side.
#[must_use]
pub fn ear(a: &Anchors, p: DVec2, yaw: f64, pitch: f64, t: &Tuning) -> DVec2 {
    let x = p.x - a.axis;
    let half = |left| a.head_outline.half(left, p.y).max(1.0);
    let turned = Turned::new(a, x, yaw, t);
    let swing = EAR_SWING * half(x < 0.0) * turned.near(t);
    let tuck = t.ear_tuck * half(x >= 0.0) * turned.far(t);
    let out = sign(x) * (swing - tuck) * skull_hold(a, p);
    skin(a, p, yaw, pitch, t) + dvec2(out, 0.0)
}

/// Carry the helix, concha and lobe as one plane attached to the cheek.
/// Applying the skin field to each ear vertex pinches the cartilage where
/// the depth of the face changes rapidly near its silhouette.
pub(super) fn ear_frame(
    a: &Anchors,
    ear: &Rect,
    yaw: f64,
    tuning: &Tuning,
    follow: impl Fn(DVec2) -> DVec2,
) -> glam::DAffine2 {
    let left = ear.cx() < a.axis;
    let sign = if left { -1.0 } else { 1.0 };
    let root = |y| {
        dvec2(
            (a.axis + sign * a.head_outline.half(left, y)).clamp(ear.x0, ear.x1),
            y,
        )
    };
    let joint = dvec2(ear.cx() - sign * 0.12 * ear.w(), ear.cy());
    let upper = root(ear.cy() - 0.35 * ear.h());
    let lower = root(ear.cy() + 0.35 * ear.h());
    let chord = lower - upper;
    let posed = chord + (follow(lower) - follow(upper));
    let tilt = chord
        .perp_dot(posed)
        .atan2(chord.dot(posed))
        .clamp(-0.30, 0.30);
    let turn = tuning.turn_degrees.to_radians() * yaw;
    let shown = |turn: f64| (turn.cos() - sign * 0.30 * turn.sin()).clamp(0.45, 1.25);
    let width = shown(a.facing + turn) / shown(a.facing);
    let linear = glam::DMat2::from_angle(tilt) * glam::DMat2::from_diagonal(dvec2(width, 1.0));
    glam::DAffine2::from_mat2_translation(linear, joint + follow(joint) - linear * joint)
}

/// Seat the medial edge against the posed cheek. Its two ends also give the
/// tangent needed when an ear and a sloping cheek move different distances
/// vertically during a nod.
pub(super) fn seat_ear(
    a: &Anchors,
    ear: &Rect,
    mut frame: glam::DAffine2,
    face: impl Fn(DVec2) -> DVec2,
) -> glam::DAffine2 {
    let left = ear.cx() < a.axis;
    let side = if left { -1.0 } else { 1.0 };
    let root = [0.24, 0.5, 0.76].map(|t| {
        let y = ear.y0 + t * ear.h();
        dvec2(a.axis + side * a.head_outline.half(left, y), y)
    });
    let contact = root
        .iter()
        .filter(|p| (ear.x0..=ear.x1).contains(&p.x))
        .count();
    if contact < 2 || side * (ear.cx() - root[1].x) < -0.12 * ear.w() {
        return frame;
    }
    let cheek = root.map(|p| p + face(p));
    let chord = cheek[2] - cheek[0];
    if chord.y <= 0.0 {
        return frame;
    }
    let mut drifts = [0, 1, 2].map(|i| {
        let delta = frame.transform_point2(root[i]) - cheek[i];
        side * (delta.x - delta.y * chord.x / chord.y)
    });
    drifts.sort_by(f64::total_cmp);
    let insert = f64::midpoint(drifts[1], drifts[2]).clamp(0.0, 0.15 * ear.h());
    frame.translation.x -= side * insert;
    frame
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

/// How far the head shows one of its sides before and after a turn. The
/// drawing may already turn it.
struct Turned {
    side: f64,
    /// Radians, to the viewer's right.
    from: f64,
    to: f64,
    full: f64,
}

impl Turned {
    /// The side at `x` from the axis.
    fn new(a: &Anchors, x: f64, yaw: f64, t: &Tuning) -> Self {
        let full = t.turn_degrees.to_radians();
        Self {
            side: sign(x),
            from: a.facing,
            to: a.facing + full * yaw,
            full,
        }
    }

    fn change(&self, side: f64, of: impl Fn(f64) -> f64) -> f64 {
        let at = |turn: f64| if side * turn < 0.0 { of(turn) } else { 0.0 };
        at(self.to) - at(self.from)
    }

    /// How much more of the head's depth comes out on this side, in half
    /// widths of the head.
    fn near(&self, t: &Tuning) -> f64 {
        self.change(self.side, |turn| stretch(turn, t.head_depth) - turn.cos())
    }

    /// How much more of it this side hides.
    fn far(&self, t: &Tuning) -> f64 {
        self.change(-self.side, |turn| stretch(turn, t.head_depth) - turn.cos())
    }

    /// How much farther the head turns this side to the viewer, in full
    /// turns.
    fn shown(&self) -> f64 {
        self.change(self.side, f64::abs) / self.full.max(f64::MIN_POSITIVE)
    }
}

/// The skull's side stays with the jaw below the ears.
fn skull_hold(a: &Anchors, p: DVec2) -> f64 {
    let ears = a.ears.values().map(|ear| ear.y1).reduce(f64::max);
    let bottom = ears.unwrap_or(a.mouth_y);
    1.0 - smoothstep((p.y - bottom) / (a.chin_y - bottom).max(1.0))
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

/// `p` on the neck sheared `degrees` toward +x going up from `base_y`.
#[must_use]
pub fn neck_follow(p: DVec2, base_y: f64, degrees: f64) -> DVec2 {
    p + dvec2(degrees.to_radians().tan() * (base_y - p.y).max(0.0), 0.0)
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
    let lateral = smoothstep(across.abs() / half_width.max(1.0));
    let shoulder = lateral * (-((p.y - a.shoulder_y) / (length * 0.32)).powi(2)).exp();
    p + amount / 100.0
        * dvec2(
            across * t.breath_widen * chest,
            -t.breath_lift * length * (rise + 0.25 * shoulder),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_replace_named_values_within_bounds() {
        let parse = |pair: &str| pair.parse::<Override>();
        let overrides = [
            parse("gaze-x=0.25").unwrap(),
            parse("turn_degrees = 18").unwrap(),
        ];
        let mut tuning = Tuning::default();
        tuning.apply(&overrides);
        assert_eq!((tuning.gaze_x, tuning.turn_degrees), (0.25, 18.0));
        assert_eq!(tuning.gaze_y, Tuning::default().gaze_y);
        assert!(parse("headwear-follow=7").is_err());
        assert!(parse("nope=1").is_err());
        assert!(parse("gaze-y").is_err());
        assert!(parse("turn_degrees=nan").is_err());
    }
    use crate::rig::frame::{measure, tests::portrait};

    fn close(a: DVec2, b: DVec2) {
        assert!((a - b).length() < 1e-9, "{a} != {b}");
    }

    fn mirrored(a: &Anchors, p: DVec2) -> DVec2 {
        dvec2(2.0 * a.cx - p.x, p.y)
    }

    #[test]
    fn a_lattice_of_hair_stands_in_for_dense_points() {
        let a = measure(&portrait()).unwrap();
        let t = Tuning::default();
        let points: Vec<DVec2> = (0..60 * 60)
            .map(|i| dvec2(f64::from(i % 60), f64::from(i / 60)) / 59.0 * 4.0 - 2.0)
            .map(|p| dvec2(a.axis + p.x * a.rx, a.eye_y + p.y * a.rx))
            .collect();
        for (yaw, pitch) in [(1.0, 0.0), (-0.7, 1.0), (0.4, -1.0)] {
            let found = hair_at(&a, &points, yaw, pitch, false, &t);
            for (&p, found) in points.iter().zip(found) {
                let away = found.distance(hair(&a, p, yaw, pitch, false, &t));
                assert!(away < 0.01 * a.rx, "{away} at {p}");
            }
        }
        let still = hair_at(&a, &points, 0.0, 0.0, false, &t);
        assert!(still.iter().all(|shift| shift.length() < 1e-9));
    }

    #[test]
    fn nothing_moves_at_rest() {
        let a = measure(&portrait()).unwrap();
        let t = single_image_tuning(&a);
        for p in [dvec2(130.0, 60.0), dvec2(180.0, 140.0), dvec2(90.0, 170.0)] {
            for moved in [
                skin(&a, p, 0.0, 0.0, &t),
                face(&a, p, 0.0, 0.0, &t),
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
    fn the_neck_leans_after_a_turn_as_one_column_from_its_base() {
        let base = 50.0;
        let at = |y: f64, degrees| neck_follow(dvec2(7.0, y), base, degrees) - dvec2(7.0, y);
        let slope = 20f64.to_radians().tan();
        for y in [0.0, 20.0, 35.0, 50.0, 70.0] {
            close(at(y, 0.0), DVec2::ZERO);
            close(at(y, -20.0), -at(y, 20.0));
            close(at(y, 20.0), dvec2(slope * (base - y).max(0.0), 0.0));
        }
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

    #[test]
    fn an_ear_follows_its_joint_without_pinching_the_lobe() {
        let a = measure(&portrait()).unwrap();
        let t = Tuning::default();
        for left in [false, true] {
            let sign = if left { -1.0 } else { 1.0 };
            let x = a.axis + sign * a.rx;
            let shape = Rect::new(x - 8.0, a.eye_y - 8.0, x + 8.0, a.eye_y + 14.0);
            let joint = dvec2(shape.cx() - sign * 0.12 * shape.w(), shape.cy());
            for yaw in [-1.0, 0.0, 1.0] {
                let follow = |p| ear(&a, p, yaw, yaw, &t);
                let frame = ear_frame(&a, &shape, yaw, &t, follow);
                close(frame.transform_point2(joint), joint + follow(joint));
                let vertical = frame.transform_vector2(DVec2::Y);
                let across = frame.transform_vector2(DVec2::X);
                assert!((vertical.length() - 1.0).abs() < 1e-9);
                assert!(across.perp_dot(vertical) > 0.5);
                if yaw == 0.0 {
                    close(
                        frame.transform_point2(shape.corners()[0]),
                        shape.corners()[0],
                    );
                }
            }
        }
    }

    #[test]
    fn the_near_ear_root_stays_with_its_cheek_while_the_far_ear_can_tuck_under() {
        let mut a = measure(&portrait()).unwrap();
        a.head_outline = Outline {
            ys: vec![a.cy - 30.0, a.cy + 30.0],
            left: vec![40.0; 2],
            right: vec![40.0; 2],
        };
        for side in [-1.0, 1.0] {
            let cx = a.cx + side * 45.0;
            let shape = Rect::new(cx - 8.0, a.cy - 15.0, cx + 8.0, a.cy + 15.0);
            let face = |_| dvec2(0.0, 1.5);
            let frame = |dx| glam::DAffine2::from_translation(dvec2(side * dx, 1.5));
            close(
                seat_ear(&a, &shape, frame(3.0), face).translation,
                face(DVec2::ZERO),
            );
            assert_eq!(seat_ear(&a, &shape, frame(-3.0), face), frame(-3.0));
            let detached = Rect::new(cx + 80.0, a.cy, cx + 96.0, a.cy + 30.0);
            assert_eq!(seat_ear(&a, &detached, frame(3.0), face), frame(3.0));
        }
    }

    #[test]
    fn the_ear_the_head_turns_from_keeps_between_the_face_and_the_head_side() {
        let a = measure(&portrait()).unwrap();
        let t = Tuning::default();
        let ear = |x: f64, yaw: f64| {
            let p = dvec2(x, a.eye_y);
            (ear(&a, p, yaw, 0.0, &t) - skin(&a, p, yaw, 0.0, &t)).x
        };
        let (left, right) = (a.axis - a.rx, a.axis + a.rx);
        let side = side_shift(&a, dvec2(left, a.eye_y), 1.0, &t);
        assert!(side < -1e-3);
        assert!((ear(left, 1.0) - EAR_SWING * side).abs() < 1e-9);
        assert!((ear(right, 1.0) - t.ear_tuck * side).abs() < 1e-9);
        assert!(ear(left, 0.0).abs() < 1e-9);
    }

    #[test]
    fn an_ear_turned_to_the_viewer_tucks_only_once_the_head_turns_past_the_front() {
        let mut a = measure(&portrait()).unwrap();
        let t = Tuning::default();
        let p = dvec2(a.axis + a.rx, a.eye_y);
        let tuck = |a: &Anchors, yaw: f64| (ear(a, p, yaw, 0.0, &t) - skin(a, p, yaw, 0.0, &t)).x;
        let whole = tuck(&a, 1.0);
        a.facing = -t.turn_degrees.to_radians();
        assert_eq!(tuck(&a, 0.0), 0.0);
        // Turned back to the front, it loses only the swing it was drawn with.
        assert!((0.0..0.3).contains(&(tuck(&a, 1.0) / whole)));
        assert!(tuck(&a, 2.0) / whole > 1.0);
    }

    #[test]
    fn the_chin_bump_is_continuous_across_the_middle_of_a_lopsided_face() {
        let mut a = measure(&portrait()).unwrap();
        a.jaw = [0.6 * a.rx, 1.1 * a.rx];
        let y = 0.5 * (a.jaw_y + a.chin_y);
        let step = 1e-6 * a.rx;
        let [left, right] = [-step, step].map(|dx| chin_bump(&a, dvec2(a.cx + dx, y)));
        assert!(left > 0.0);
        assert!((left - right).abs() < 1e-5);
    }

    #[test]
    fn the_chin_bump_never_dents_a_straight_jaw() {
        let a = measure(&portrait()).unwrap();
        let tip = dvec2(a.cx, a.chin_y);
        for (side, sign) in [(0, -1.0), (1, 1.0)] {
            for reach in [0.4, 0.7, 1.0] {
                let corner = dvec2(a.cx + sign * reach * a.jaw[side], a.jaw_y);
                let at = |s: f64| chin_bump(&a, tip.lerp(corner, s));
                for i in 1..40 {
                    let (s, h) = (f64::from(i) / 40.0, 1.0 / 40.0);
                    assert!(
                        at(s) + 1e-9 >= 0.5 * (at(s - h) + at(s + h)),
                        "{side} {reach} {s}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_ball_closes_smoothly_below_the_ears() {
        let a = measure(&portrait()).unwrap();
        let ball = Cranium::of(&a);
        assert!(ball.equator < ball.waist && ball.waist < ball.lobe && ball.lobe < ball.bottom);
        assert!(ball.half(true, ball.equator - 1.0).is_infinite());
        let width = ball.half(true, ball.waist);
        let steps: Vec<f64> = (0..=20)
            .map(|i| ball.waist + (ball.bottom - ball.waist) * f64::from(i) / 20.0)
            .map(|y| ball.half(true, y))
            .collect();
        assert!(steps.windows(2).all(|pair| pair[1] <= pair[0] + 1e-9));
        assert!((steps[0] - width).abs() < 1e-9 && steps[20] < 1e-6);
        assert!(ball.holds(&a, dvec2(a.face.x0, ball.lobe - 1.0)));
        assert!(!ball.holds(&a, dvec2(a.axis - width, ball.bottom - 1.0)));
    }

    #[test]
    fn the_ball_fills_out_only_on_the_side_the_head_turns_from() {
        let a = measure(&portrait()).unwrap();
        let t = Tuning::default();
        let ball_at = Cranium::of(&a);
        let y = ball_at.waist;
        let (left, right) = (
            dvec2(a.axis - 0.95 * a.head_outline.half(true, y), y),
            dvec2(a.axis + 0.95 * a.head_outline.half(false, y), y),
        );
        let swell = |p: DVec2, yaw: f64| (ball(&a, p, yaw, 0.0, &t) - face(&a, p, yaw, 0.0, &t)).x;
        assert!(swell(left, 1.0) <= 0.0);
        assert!((ball(&a, right, 1.0, 0.0, &t) - skin(&a, right, 1.0, 0.0, &t)).length() < 1e-12);
        assert!(swell(right, -1.0) >= 0.0);
        assert!(swell(left, 0.0).abs() < 1e-12);
        let miss = |distance: f64| {
            let y = ball_at.lobe - distance * (ball_at.lobe - ball_at.waist);
            let p = dvec2(a.axis - a.head_outline.half(true, y), y);
            ball(&a, p, 1.0, 0.0, &t).distance(skin(&a, p, 1.0, 0.0, &t))
        };
        // Halving the distance to a tangent join closes more than half
        // the remaining gap between the two outlines.
        assert!(miss(0.04) < 0.5 * miss(0.08));
        let top = dvec2(a.axis - 0.5 * a.rx, ball_at.equator - 1.0);
        assert!(swell(top, 1.0).abs() < 1e-12);
        let jaw = dvec2(
            a.axis - 0.9 * a.head_outline.half(true, ball_at.bottom),
            ball_at.bottom,
        );
        assert!((ball(&a, jaw, 1.0, 0.0, &t) - skin(&a, jaw, 1.0, 0.0, &t)).length() < 1e-12);
    }
}
