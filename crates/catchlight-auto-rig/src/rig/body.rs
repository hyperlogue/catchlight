use std::collections::BTreeMap;

use glam::{DMat3, DVec2, DVec3, dvec2, dvec3};

use super::fields::{self, Tuning};
use super::frame::{Anchors, SIDES, mean};
use super::layers::{Rect, SOLID, Stack};
use super::pitch::Fit;
use super::posture::Spine;
use super::seam::Seam;
use crate::ops::math::{interp, linspace, percentile, smoothstep};

/// How far the body leans, in degrees: its turn, its nod and its tilt.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Lean {
    pub yaw: f64,
    pub pitch: f64,
    pub roll: f64,
}

impl Lean {
    fn rotation(self) -> DMat3 {
        let (sy, cy) = self.yaw.to_radians().sin_cos();
        let (sp, cp) = self.pitch.to_radians().sin_cos();
        let (sr, cr) = self.roll.to_radians().sin_cos();
        DMat3::from_cols(
            dvec3(cy * cr + sy * sp * sr, -cp * sr, -sy * cr + cy * sp * sr),
            dvec3(cy * sr - sy * sp * cr, cp * cr, -sy * sr - cy * sp * cr),
            dvec3(sy * cp, sp, cy * cp),
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Arm {
    pub root: DVec2,
    pub length: f64,
    pub seam: Option<Seam>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Role<'a> {
    Torso,
    Head,
    Arm(&'a Arm),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Body {
    a: Anchors,
    pub centre: f64,
    pub half: f64,
    pub shoulder_y: f64,
    pub ankle_y: f64,
    pub arms: BTreeMap<&'static str, Arm>,
    tuning: Tuning,
    pub pitch_fit: Option<Fit>,
    /// How far the drawing turns the chest, in radians to the viewer's right.
    facing: f64,
    /// What a body drawn in one piece bends along. Its lap is part of the
    /// torso's drawing and holds still while the chest moves over it.
    spine: Option<Spine>,
}

/// How far a shoulder rises and drops, in face heights.
pub const SHOULDER_RISES: f64 = 0.16;
pub const SHOULDER_DROPS: f64 = 0.08;
/// How far a raised shoulder comes toward the neck, as a share of its rise.
const LEANS_IN: f64 = 0.2;

/// A chest turns farther from the viewer than the face above it, which
/// looks back.
const BODY_LEADS: f64 = 1.2;
/// Radians within which a head says nothing about the chest.
const HEAD_ON: f64 = 0.1;
/// The turn of a seated figure whose thighs reach 0.7 face heights past its
/// chest.
const LAP_TURN: f64 = 0.45;
const MOST_TURNED: f64 = 0.55;

/// Where the torso's drawing begins and ends on the row at `y`.
fn span(stack: &Stack, y: f64) -> Option<(f64, f64)> {
    let layers: Vec<_> = stack.layers.iter().filter(|l| l.tag == "topwear").collect();
    let Rect { x0, x1, .. } = stack.bbox(&["topwear"])?;
    let xs = linspace(x0, x1, 257);
    let drawn = |x: &f64| layers.iter().any(|l| l.sample(dvec2(*x, y)) >= 0.5);
    let mut inside = xs.into_iter().filter(drawn);
    let first = inside.next()?;
    Some((first, inside.next_back().unwrap_or(first)))
}

fn chest_span(stack: &Stack, top: f64, bottom: f64) -> Option<(f64, f64)> {
    let rows = linspace(top, bottom, 9);
    let (left, right): (Vec<_>, Vec<_>) = rows.into_iter().filter_map(|y| span(stack, y)).unzip();
    (!left.is_empty()).then(|| (percentile(&left, 50.0), percentile(&right, 50.0)))
}

/// How far the lap reaches past the chest, more to the right than to the left.
fn lap_reach(stack: &Stack, chest: (f64, f64), top: f64, bottom: f64) -> f64 {
    let rows = linspace(top, bottom, 7).into_iter();
    let reaches: Vec<_> = rows
        .filter_map(|y| span(stack, y))
        .map(|(x0, x1)| (x1 - chest.1).max(0.0) - (chest.0 - x0).max(0.0))
        .collect();
    reaches.iter().sum::<f64>() / (reaches.len() as f64).max(1.0)
}

/// Turns and scales by `turn` about `anchor`, which goes to `target`.
#[derive(Debug, Clone, Copy)]
pub struct Rigid {
    pub anchor: DVec2,
    pub target: DVec2,
    pub turn: DVec2,
}

impl Rigid {
    #[must_use]
    pub const fn at_rest() -> Self {
        Self {
            anchor: DVec2::ZERO,
            target: DVec2::ZERO,
            turn: DVec2::X,
        }
    }

    #[must_use]
    pub fn at(&self, p: DVec2) -> DVec2 {
        self.target + self.turn.rotate(p - self.anchor)
    }
}

struct Bent<'a> {
    body: &'a Body,
    lean: Lean,
    root: DVec3,
    rows: Vec<f64>,
    spine: [Vec<f64>; 3],
    up: DVec3,
    low: DMat3,
}

impl<'a> Bent<'a> {
    fn new(body: &'a Body, lean: Lean) -> Self {
        let roll = lean.roll / body.tuning.body_roll_degrees.max(1.0);
        let root = match body.spine {
            Some(spine) => spine.base.extend(0.0),
            None => dvec3(
                body.centre - 0.06 * body.length() * roll,
                body.pelvis_y() + 0.01 * body.length() * roll * roll,
                -0.15 * body.length() * lean.pitch.to_radians().sin(),
            ),
        };
        let frame = |y| body.lean_at(y, lean).rotation();
        let mut rows = linspace(body.pelvis_y(), body.a.chin_y, 65);
        let mut spine = vec![root];
        for pair in rows.windows(2) {
            let across = body.middle(pair[1]) - body.middle(pair[0]);
            let step = dvec3(across, pair[1] - pair[0], 0.0);
            let turned = frame(f64::midpoint(pair[0], pair[1])) * step;
            spine.push(spine[spine.len() - 1] + turned);
        }
        rows.reverse();
        spine.reverse();
        Self {
            body,
            lean,
            root,
            rows,
            spine: [0, 1, 2].map(|axis| spine.iter().map(|p| p[axis]).collect()),
            up: frame(body.a.chin_y).y_axis,
            low: frame(body.pelvis_y()),
        }
    }

    fn surface(&self, p: DVec2, depth: f64, radius: f64) -> DVec3 {
        let body = self.body;
        let lean = body.lean_at(p.y, self.lean);
        let turn = lean.yaw.to_radians();
        let (sin, cos) = turn.sin_cos();
        let wide = |turn: f64| {
            turn.cos()
                .hypot(body.tuning.torso_depth / 100.0 * turn.sin())
        };
        let width = wide(body.facing + turn) / wide(body.facing) + body.facing.tan() * sin;
        let x = p.x - body.middle(p.y);
        let x = x + x.clamp(-radius, radius) * (width / cos.max(0.1) - 1.0);
        let pelvis = body.pelvis_y();
        if p.y >= pelvis && body.spine.is_some() {
            return p.extend(depth);
        }
        if p.y >= pelvis {
            let lower = self.root + self.low * dvec3(x, p.y - pelvis, depth);
            let planted = body.ground(p.y);
            return lower * planted + p.extend(depth) * (1.0 - planted);
        }
        let [cx, cy, cz] = &self.spine;
        let centre = dvec3(
            interp(p.y, &self.rows, cx),
            interp(p.y, &self.rows, cy),
            interp(p.y, &self.rows, cz),
        );
        centre + self.up * (p.y - self.rows[0]).min(0.0) + lean.rotation() * dvec3(x, 0.0, depth)
    }

    fn project(&self, p: DVec2) -> (DVec2, f64) {
        self.project_from(p, self.body.section(p))
    }

    /// Hair hanging along the body, which moves with the body's outline.
    fn hung(&self, p: DVec2) -> DVec2 {
        let (radius, _) = self.body.section(p);
        self.project_from(p, (radius, self.body.nearer(p))).0
    }

    fn project_from(&self, p: DVec2, (radius, depth): (f64, f64)) -> (DVec2, f64) {
        let body = self.body;
        let surface = self.surface(p, depth, radius);
        let camera = dvec2(body.centre, body.shoulder_y - 0.7 * body.length());
        let distance = body.length() * body.tuning.turn_camera;
        let scale = (distance - depth) / (distance - surface.z).max(0.35 * distance);
        let mut at = camera + (surface.truncate() - camera) * scale;
        if let Some(spine) = &body.spine {
            at.y = p.y + (at.y - p.y) * spine.lifts(p.y);
        }
        (at, scale)
    }

    fn rigid(&self, anchor: DVec2, swing: f64) -> Rigid {
        let (target, scale) = self.project(anchor);
        Rigid {
            anchor,
            target,
            turn: DVec2::from_angle(-(self.lean.roll * swing).to_radians()) * scale,
        }
    }
}

impl Body {
    #[cfg(test)]
    pub fn measure(a: &Anchors, stack: &Stack, tuning: &Tuning) -> Self {
        Self::posed_as(a, stack, tuning, None)
    }

    /// `drawn` is the spine of a body that does not stand upright.
    pub(super) fn posed_as(
        a: &Anchors,
        stack: &Stack,
        tuning: &Tuning,
        drawn: Option<Spine>,
    ) -> Self {
        let mut centre = a.torso.map_or(a.cx, |torso| torso.cx());
        let length = a.waist_y - a.shoulder_y;
        let (low, high) = (a.shoulder_y + length * 0.3, a.waist_y - length * 0.1);
        let mut inner = Vec::new();
        let mut arms = BTreeMap::new();
        for side in SIDES {
            let points: Vec<_> = stack
                .layers
                .iter()
                .filter(|layer| layer.arm_side() == Some(side) && layer.tag == layer.motion_tag())
                .flat_map(|layer| layer.solid_points(SOLID))
                .collect();
            if points.is_empty() {
                continue;
            }
            let Rect { y0, y1, .. } = Rect::of(&points);
            let shoulder = points.iter().filter(|p| p.y <= y0 + 0.05 * (y1 - y0));
            let root = stack
                .piece(&format!("upper-arm-{side}"))
                .and_then(|l| l.pivot)
                .unwrap_or_else(|| mean(shoulder.copied()));
            let length = (y1 - root.y).max(1.0);
            let seam = stack
                .piece(&format!("upper-arm-{side}"))
                .and_then(|sleeve| {
                    let elbow = stack
                        .piece(&format!("forearm-{side}"))
                        .and_then(|l| l.pivot);
                    let elbow =
                        elbow.or_else(|| sleeve.bbox(SOLID).map(|b| dvec2(b.cx(), b.y1)))?;
                    Seam::measure(sleeve, stack.piece("torso")?, sleeve.pivot?, elbow)
                });
            arms.insert(side, Arm { root, length, seam });
            let chest: Vec<f64> = points
                .iter()
                .filter(|p| low < p.y && p.y < high)
                .map(|p| (p.x - centre).abs())
                .collect();
            if !chest.is_empty() {
                inner.push(percentile(&chest, 5.0));
            }
        }
        let average = |values: &[f64]| values.iter().sum::<f64>() / values.len() as f64;
        let mut half = a.torso.map_or(a.rx, |torso| torso.w() * 0.45);
        let lower = [
            "bottomwear",
            "legwear-r",
            "legwear-l",
            "footwear-r",
            "footwear-l",
        ];
        let whole = arms.is_empty() && (drawn.is_some() || stack.bbox(&lower).is_none());
        let mut facing = BODY_LEADS * a.facing;
        if whole && let Some((x0, x1)) = chest_span(stack, low, high) {
            centre = f64::midpoint(x0, x1);
            // The sleeves are about a quarter of it.
            half = 0.36 * (x1 - x0);
            let hips = a.waist_y + 0.25 * length;
            let reach = lap_reach(stack, (x0, x1), hips, hips + 0.6 * a.face.h()) / a.face.h();
            let lap = (reach / 0.7).clamp(-1.0, 1.0) * LAP_TURN;
            if a.facing.abs() < HEAD_ON || lap * a.facing > 0.0 && lap.abs() > facing.abs() {
                facing = lap;
            }
        }
        if !inner.is_empty() {
            half = half.min(average(&inner));
        }
        let roots: Vec<f64> = arms.values().map(|arm: &Arm| arm.root.y).collect();
        let shoulder = if roots.is_empty() {
            a.shoulder_y + 0.15 * length
        } else {
            average(&roots)
        };
        let shoulder_y = shoulder.min(a.waist_y - (a.face.h() * 0.2).max(1.0));
        let ankles: Vec<_> = SIDES
            .iter()
            .filter_map(|side| Some(stack.piece(&format!("foot-{side}"))?.pivot?.y))
            .collect();
        let ankle_y = if ankles.is_empty() {
            stack
                .bbox(&["footwear-r", "footwear-l"])
                .map_or(a.waist_y + 1.5 * (a.waist_y - shoulder_y), |feet| feet.y0)
        } else {
            average(&ankles)
        };
        Self {
            a: a.clone(),
            centre,
            half,
            shoulder_y,
            ankle_y,
            arms,
            tuning: tuning.clone(),
            pitch_fit: Fit::from_garments(a.torso, stack.bbox(&["bottomwear"]), ankle_y),
            facing: facing.clamp(-MOST_TURNED, MOST_TURNED),
            spine: a.torso.filter(|_| whole).map(|torso| {
                drawn.unwrap_or_else(|| Spine::guess(centre, a.chin_y, a.face.h(), torso.y1))
            }),
        }
    }

    #[must_use]
    pub fn length(&self) -> f64 {
        (self.a.waist_y - self.shoulder_y).max(1.0)
    }

    #[must_use]
    pub fn pelvis_y(&self) -> f64 {
        self.spine.map_or_else(
            || self.a.waist_y + 0.25 * self.length(),
            |spine| spine.base.y,
        )
    }

    /// Where the body's middle line crosses the row at `y`.
    fn middle(&self, y: f64) -> f64 {
        self.spine.map_or(self.centre, |spine| spine.middle(y))
    }

    #[must_use]
    pub fn rib_y(&self) -> f64 {
        self.shoulder_y + 0.5 * self.length()
    }

    #[must_use]
    pub fn guide_rows(&self) -> [f64; 9] {
        [
            self.a.chin_y,
            self.a.shoulder_y,
            self.a.chin_y + 0.15 * self.length(),
            self.shoulder_y,
            self.rib_y(),
            self.a.waist_y,
            self.pelvis_y(),
            f64::midpoint(self.pelvis_y(), self.ankle_y),
            self.ankle_y,
        ]
    }

    fn lean_at(&self, y: f64, lean: Lean) -> Lean {
        if let Some(spine) = &self.spine {
            let share = spine.share(y);
            return Lean {
                yaw: lean.yaw * share,
                pitch: lean.pitch * share,
                roll: lean.roll * share,
            };
        }
        let pelvis = self.pelvis_y();
        let chest = smoothstep((pelvis - y) / (pelvis - self.rib_y()));
        Lean {
            yaw: lean.yaw * (0.65 + 0.35 * chest),
            pitch: lean.pitch * (0.25 + 0.75 * chest),
            roll: lean.roll * (-0.35 + 1.35 * chest),
        }
    }

    fn ground(&self, y: f64) -> f64 {
        if let Some(spine) = &self.spine {
            return smoothstep(1.2 * spine.share(y));
        }
        let span = (self.ankle_y - self.pelvis_y()) * 2.0 * self.tuning.turn_fade;
        smoothstep((self.ankle_y - y) / span.max(1.0))
    }

    fn section(&self, p: DVec2) -> (f64, f64) {
        let chin = self.a.chin_y;
        let neck = smoothstep((p.y - chin) / (self.shoulder_y - chin).max(1.0));
        let radius = self.half * (0.4 + 0.6 * neck);
        // Carry the centre seam around the rib cage while easing into the
        // side seams with a flat tangent, where the sleeves take over.
        let across = (p.x - self.middle(p.y)).abs() / radius.max(1.0);
        let chest = smoothstep((p.y - chin) / (self.rib_y() - chin).max(1.0));
        let bulge = (1.0 + 0.4 * chest) * smoothstep(1.0 - across);
        let depth = radius * self.tuning.torso_depth / 100.0 * bulge;
        (radius, depth * self.ground(p.y) + self.nearer(p))
    }

    /// How much nearer to the viewer a turned chest holds this side of it.
    fn nearer(&self, p: DVec2) -> f64 {
        let wide = 1.4 * self.half;
        let chin = self.a.chin_y;
        let neck = smoothstep((p.y - chin) / (self.shoulder_y - chin).max(1.0));
        let across = (self.middle(p.y) - p.x).clamp(-wide, wide);
        across * self.facing.tan() * neck * self.ground(p.y)
    }

    /// 0 for the head and the hair on it, 1 for hair hanging along the body.
    #[must_use]
    pub fn hangs(&self, y: f64) -> f64 {
        smoothstep((y - self.a.chin_y) / (0.5 * self.a.face.h()))
    }

    /// The rows where hanging hair leaves the head's motion for the body's.
    #[must_use]
    pub fn hanging_rows(&self) -> Vec<f64> {
        let steps = [0.0, 0.125, 0.25, 0.375, 0.5].map(|t| self.a.chin_y + t * self.a.face.h());
        let rows = [self.rib_y(), self.a.waist_y, self.pelvis_y(), self.ankle_y];
        steps.into_iter().chain(rows).collect()
    }

    const fn chin(&self) -> DVec2 {
        dvec2(self.a.cx, self.a.chin_y)
    }

    fn neck_weight(&self, p: DVec2) -> f64 {
        let full = self.a.chin_y - 0.25 * self.length();
        smoothstep((self.shoulder_y - p.y) / (self.shoulder_y - full).max(1.0))
    }

    #[must_use]
    pub fn posed(&self, points: &[DVec2], lean: Lean, role: Role<'_>) -> Vec<DVec2> {
        if lean == Lean::default() {
            return points.to_vec();
        }
        if lean.pitch != 0.0
            && let Some(fit) = &self.pitch_fit
        {
            let carried = self.posed(points, Lean { pitch: 0.0, ..lean }, role);
            let posed = fit.posed(&carried, lean.pitch, role);
            if role != Role::Head {
                return posed;
            }
            let hung = fit.posed(&carried, lean.pitch, Role::Torso);
            let pairs = points.iter().zip(posed).zip(hung);
            return pairs
                .map(|((p, head), hung)| head.lerp(hung, self.hangs(p.y)))
                .collect();
        }
        let bent = Bent::new(self, lean);
        let head = bent.rigid(self.chin(), 0.82);
        let torso = |p: DVec2| {
            let neck = self.neck_weight(p);
            bent.project(p).0 * (1.0 - neck) + head.at(p) * neck
        };
        let points = points.iter().copied();
        match role {
            Role::Head => points
                .map(|p| match self.hangs(p.y) {
                    0.0 => head.at(p),
                    hangs => head.at(p).lerp(bent.hung(p), hangs),
                })
                .collect(),
            Role::Torso => points.map(torso).collect(),
            Role::Arm(arm) => {
                let hanging = Rigid {
                    target: torso(arm.root),
                    ..bent.rigid(arm.root, 0.18)
                };
                points
                    .map(|p| torso(p).lerp(hanging.at(p), arm.free(p, 0.18)))
                    .collect()
            }
        }
    }

    #[must_use]
    pub fn turn(&self, points: &[DVec2], yaw: f64, role: Role<'_>) -> Vec<DVec2> {
        let lean = Lean {
            yaw,
            ..Lean::default()
        };
        let waist = self.a.waist_y;
        let reach = (waist - self.rib_y()).max(1.0);
        let posed = self.posed(points, lean, role);
        if self.spine.is_some() {
            return posed;
        }
        // The waist pins the shirt, but a hanging hand still follows its
        // shoulder. Fade the attachment at the shoulder, never at the cuff.
        if let Role::Arm(arm) = role {
            let shoulder = smoothstep((waist - arm.root.y) / reach);
            return points
                .iter()
                .zip(posed)
                .map(|(p, q)| {
                    let local = smoothstep((waist - p.y) / reach);
                    p.lerp(q, local + arm.free(*p, 0.18) * (shoulder - local))
                })
                .collect();
        }
        let pairs = points.iter().zip(posed);
        pairs
            .map(|(p, posed)| *p + (posed - *p) * smoothstep((waist - p.y) / reach))
            .collect()
    }

    #[must_use]
    pub fn breathing(&self, points: &[DVec2], amount: f64, role: Role<'_>) -> Vec<DVec2> {
        if amount == 0.0 {
            return points.to_vec();
        }
        let skin = |p| fields::breath(p, &self.a, self.centre, self.half, amount, &self.tuning);
        let rise = (skin(self.chin()) - self.chin()) * 0.65;
        let torso = |p: DVec2| skin(p).lerp(p + rise, self.neck_weight(p));
        let breathe = |p: &DVec2| match role {
            Role::Head => (*p + rise).lerp(skin(*p), self.hangs(p.y)),
            Role::Torso => torso(*p),
            Role::Arm(arm) => {
                let hanging = *p + torso(arm.root) - arm.root;
                torso(*p).lerp(hanging, arm.free(*p, 0.18))
            }
        };
        points.iter().map(breathe).collect()
    }

    /// The shoulder of one `side`. A body drawn with its arms on it is widest at
    /// its sleeves, a little outside of the joint.
    fn shoulder(&self, side: &str) -> DVec2 {
        if let Some(arm) = self.arms.get(side) {
            return arm.root;
        }
        let out = if side == "l" { 1.0 } else { -1.0 };
        let y = self.shoulder_y;
        dvec2(self.middle(y) + out * 1.15 * self.half, y)
    }

    /// Lifts the shoulder of one `side` by `amount`, from -1 dropped to 1 raised.
    /// The arm hangs from it, the slope up to the neck goes along less and
    /// less, the waist stays, and a raised shoulder comes a little toward the neck.
    #[must_use]
    pub fn lifted(&self, points: &[DVec2], side: &str, amount: f64, role: Role<'_>) -> Vec<DVec2> {
        let ends = if amount < 0.0 {
            SHOULDER_DROPS
        } else {
            SHOULDER_RISES
        };
        let rise = amount * ends * self.a.face.h();
        let joint = self.shoulder(side);
        // An arm drawn over the middle still leaves a slope to climb.
        let across = joint.x - self.middle(joint.y);
        let reach = across.abs().max(0.5 * self.half).max(1.0) * across.signum();
        let by = dvec2(-LEANS_IN * rise.max(0.0) * reach.signum(), -rise);
        let waist = self.a.waist_y;
        let torso = |p: DVec2| {
            let out = (p.x - self.middle(p.y)) / reach;
            let down = (waist - p.y) / (waist - joint.y).max(1.0);
            by * smoothstep(out) * smoothstep(down)
        };
        // Hair lies on the shoulder from a little below the chin, and gives way
        // to it from a little above.
        let lies = |y: f64| smoothstep((y - self.a.chin_y) / (0.25 * self.a.face.h()) + 0.5);
        let points = points.iter();
        points
            .map(|&p| match role {
                Role::Head => p + torso(p) * lies(p.y),
                Role::Torso => p + torso(p),
                Role::Arm(arm) => p + torso(p).lerp(torso(arm.root), arm.free(p, 0.18)),
            })
            .collect()
    }

    /// How far a full breath lifts the shoulders.
    #[must_use]
    pub fn breath_lift(&self) -> f64 {
        let at = self.shoulder("l");
        at.y - self.breathing(&[at], 1.0, Role::Torso)[0].y
    }

    #[must_use]
    pub fn translation(&self, amount: f64) -> DVec2 {
        dvec2(amount * self.length() * 0.06, 0.0)
    }

    #[must_use]
    pub fn ground_correction(&self, p: DVec2, amount: f64) -> DVec2 {
        p + self.translation(amount) * (self.ground(p.y) - 1.0)
    }
}

impl Arm {
    /// 0 where the arm moves with the torso, 1 where it hangs from the
    /// shoulder. Without a seam the first `share` of the arm blends.
    #[must_use]
    pub fn free(&self, p: DVec2, share: f64) -> f64 {
        match &self.seam {
            Some(seam) => seam.free(p),
            None => smoothstep((p.y - self.root.y) / (self.length * share).max(1.0)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::frame::{measure, tests::portrait};
    use crate::rig::layers::Layer;

    fn body() -> Body {
        let mut stack = portrait();
        for (name, x) in [("handwear-r", 70.0), ("handwear-l", 206.0)] {
            let image = Rgba8::new(120, 24, [9, 9, 9, 255]);
            let sleeve = Layer::new(name, [x, 190.0, 24.0, 120.0], image);
            stack.layers.push(sleeve);
        }
        let a = measure(&stack).unwrap();
        Body::measure(&a, &stack, &Tuning::default())
    }

    #[test]
    fn split_sleeves_hang_from_the_shoulder_and_leave_the_torso_in_place() {
        let mut parts = portrait().layers;
        for (name, tag, x, y, h) in [
            ("collar-back", "topwear", 135.0, 164.0, 10),
            ("hand-r", "handwear-r", 70.0, 290.0, 20),
            ("forearm-r", "topwear", 70.0, 240.0, 50),
            ("upper-arm-r", "topwear", 70.0, 190.0, 50),
        ] {
            let mut piece = Layer::new(
                name,
                [x, y, 24.0, h as f64],
                Rgba8::new(h, 24, [9, 9, 9, 255]),
            );
            piece.tag = tag.into();
            parts.insert(0, piece);
        }
        let stack = Stack::new(dvec2(300.0, 400.0), parts);
        let anchors = measure(&stack).unwrap();
        let split = Body::measure(&anchors, &stack, &Tuning::default());
        assert_eq!(split.centre, 150.0);
        assert_eq!(anchors.shoulder_y, 180.0);
        assert_eq!(split.arms["r"], body().arms["r"]);
    }

    fn close(a: DVec2, b: DVec2) {
        assert!((a - b).length() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn a_body_is_measured_from_its_garments() {
        let body = body();
        assert_eq!((body.centre, body.arms["r"].root.x), (150.0, 82.0));
        assert!((body.arms["l"].length - 116.5).abs() < 1.0);
        assert!((body.half - 54.0).abs() < 1e-9);
        assert_eq!(body.ankle_y, 270.0 + 1.5 * (270.0 - body.shoulder_y));
        assert!(body.pitch_fit.is_some());
        assert!(body.guide_rows().is_sorted() || body.guide_rows()[1] > body.guide_rows()[2]);
    }

    #[test]
    fn leaning_moves_everything_above_the_feet() {
        let mut body = body();
        let feet = dvec2(150.0, body.ankle_y + 5.0);
        let chin = body.chin();
        for fitted in [true, false] {
            if !fitted {
                body.pitch_fit = None;
            }
            for lean in [(5.0, 0.0, 0.0), (0.0, 2.0, 0.0), (0.0, -2.0, 5.0)] {
                let (yaw, pitch, roll) = lean;
                let lean = Lean { yaw, pitch, roll };
                let torso = body.posed(&[feet, chin], lean, Role::Torso);
                close(torso[0], feet);
                assert!((torso[1] - chin).length() > 0.1, "{lean:?}");
            }
        }
        let still = body.posed(&[chin], Lean::default(), Role::Head);
        close(still[0], chin);
    }

    #[test]
    fn an_arm_hangs_from_its_shoulder() {
        let body = body();
        let arm = &body.arms["l"];
        let lean = Lean {
            roll: 8.0,
            ..Lean::default()
        };
        let points = [arm.root, arm.root + dvec2(0.0, arm.length)];
        let torso = body.posed(&points, lean, Role::Torso);
        let posed = body.posed(&points, lean, Role::Arm(arm));
        close(posed[0], torso[0]);
        let turn = (posed[1] - posed[0]).angle_to(DVec2::Y).to_degrees();
        assert!((turn - 8.0 * 0.18).abs() < 1e-6, "{turn}");
        let breath = body.breathing(&points, 1.0, Role::Arm(arm));
        close(breath[1] - points[1], breath[0] - points[0]);
    }

    #[test]
    fn a_turned_sleeve_stays_attached_and_keeps_its_scale_past_the_belt() {
        let body = body();
        let arm = &body.arms["l"];
        let points = [0.0, 0.5, 0.75, 1.0].map(|t| arm.root + dvec2(0.0, t * arm.length));
        for yaw in [-7.5, 7.5] {
            let turned = body.turn(&points, yaw, Role::Arm(arm));
            close(turned[0], body.turn(&points, yaw, Role::Torso)[0]);
            close(turned[2], turned[1].midpoint(turned[3]));
            assert!(turned[3].distance(points[3]) > 0.1);
        }
    }

    #[test]
    fn breathing_lifts_the_shoulders_more_than_the_head_and_pins_the_waist() {
        let body = body();
        let arm = &body.arms["l"];
        let points = [body.chin(), arm.root, dvec2(body.centre, body.a.waist_y)];
        let lifted = body.breathing(&points, 1.0, Role::Torso);
        let head = body.breathing(&points, 1.0, Role::Head);
        assert!(points[1].y - lifted[1].y > points[0].y - head[0].y);
        close(lifted[1], body.breathing(&points, 1.0, Role::Arm(arm))[1]);
        close(lifted[2], points[2]);
    }

    #[test]
    fn a_shoulder_lifts_its_arm_and_leaves_the_other_side_and_the_waist() {
        let body = body();
        let [left, right] = ["l", "r"].map(|side| &body.arms[side]);
        let hand = |arm: &Arm| arm.root + dvec2(0.0, arm.length);
        let waist = dvec2(left.root.x, body.a.waist_y);
        for (amount, rise) in [(1.0, SHOULDER_RISES), (-1.0, -SHOULDER_DROPS)] {
            let lift = |p, role| body.lifted(&[p], "l", amount, role)[0] - p;
            let rise = rise * body.a.face.h();
            let raised = lift(left.root, Role::Torso);
            assert!(
                (raised.y + rise).abs() < 1e-9 && raised.x <= 0.0,
                "{raised}"
            );
            close(lift(left.root, Role::Arm(left)), raised);
            close(lift(hand(left), Role::Arm(left)), raised);
            for (p, role) in [
                (right.root, Role::Torso),
                (hand(right), Role::Arm(right)),
                (waist, Role::Torso),
                (body.chin(), Role::Torso),
                (
                    body.chin() + dvec2(60.0, -0.2 * body.a.face.h()),
                    Role::Head,
                ),
            ] {
                close(lift(p, role), DVec2::ZERO);
            }
        }
    }

    #[test]
    fn a_shoulder_on_the_middle_of_the_body_still_rests_as_drawn() {
        let mut body = body();
        let root = dvec2(body.middle(body.shoulder_y), body.shoulder_y);
        body.arms.get_mut("l").unwrap().root = root;
        let points = [root, root + dvec2(0.0, 40.0), root + dvec2(30.0, 0.0)];
        for role in [Role::Torso, Role::Head, Role::Arm(&body.arms["l"])] {
            assert_eq!(body.lifted(&points, "l", 0.0, role), points);
            let raised = body.lifted(&points, "l", 1.0, role);
            assert!(raised.iter().all(|p| p.is_finite()), "{raised:?}");
        }
    }

    #[test]
    fn breath_lifts_the_head_whole_and_turns_stop_at_the_waist() {
        let body = body();
        let points = [body.chin(), dvec2(150.0, 60.0), dvec2(150.0, 275.0)];
        let head = body.breathing(&points, 1.0, Role::Head);
        close(head[0] - points[0], head[1] - points[1]);
        assert!(head[0].y < points[0].y);
        let turned = body.turn(&points, 7.0, Role::Torso);
        close(turned[2], points[2]);
        assert!((turned[0] - points[0]).length() > 0.1);
        let feet = dvec2(100.0, body.ankle_y);
        let shifted = feet + body.translation(1.0);
        close(body.ground_correction(shifted, 1.0), feet);
    }

    /// A seated figure in one piece, its thighs reaching to `side`.
    fn seated(side: f64) -> Body {
        let image = Rgba8::from_fn(330, 300, |y, x| {
            let (x, y) = (x as f64 - 150.0, y as f64);
            let chest = x.abs() < 60.0 && y < 210.0;
            let lap = (170.0..240.0).contains(&y) && (-60.0..140.0).contains(&(x * side));
            let shin = y >= 210.0 && (80.0..140.0).contains(&(x * side));
            [9, 9, 9, if chest || lap || shin { 255 } else { 0 }]
        });
        let mut stack = portrait();
        stack
            .layers
            .retain(|layer| !matches!(&*layer.tag, "topwear" | "bottomwear"));
        stack
            .layers
            .push(Layer::new("torso", [0.0, 180.0, 300.0, 330.0], image));
        let a = measure(&stack).unwrap();
        Body::measure(&a, &stack, &Tuning::default())
    }

    #[test]
    fn a_figure_in_one_piece_leans_over_its_lap() {
        for side in [-1.0, 1.0] {
            let body = seated(side);
            assert!((body.centre - 150.0).abs() < 2.0, "{}", body.centre);
            assert!(body.facing * side > 0.2, "{}", body.facing);
            assert!((body.pelvis_y() - (160.0 + 2.0 * 120.0)).abs() < 15.0);
            let points = [dvec2(150.0 + side * 120.0, 410.0), dvec2(150.0, 430.0)];
            let shoulder = [dvec2(150.0, 200.0)];
            for lean in [(6.0, 0.0, 0.0), (0.0, 3.0, 0.0), (0.0, 0.0, 8.0)] {
                let (yaw, pitch, roll) = lean;
                let lean = Lean { yaw, pitch, roll };
                let posed = body.posed(&points, lean, Role::Torso);
                posed.iter().zip(points).for_each(|(p, q)| close(*p, q));
                let moved = body.posed(&shoulder, lean, Role::Torso)[0];
                assert!(moved.distance(shoulder[0]) > 0.1, "{lean:?}");
            }
        }
    }

    #[test]
    fn a_turned_chest_narrows_as_it_turns_on_and_widens_as_it_turns_back() {
        let body = seated(1.0);
        let sides = [90.0, 210.0].map(|x| dvec2(x, 260.0));
        let width = |yaw| {
            let turned = body.turn(&sides, yaw, Role::Torso);
            turned[1].x - turned[0].x
        };
        assert!(width(7.5) < width(0.0) && width(0.0) < width(-7.5));
    }

    #[test]
    fn hair_leaves_the_head_for_the_shoulders_it_rests_on() {
        let body = body();
        let chin = body.a.chin_y;
        let points = [
            chin - 40.0,
            chin,
            chin + 0.5 * body.a.face.h(),
            body.a.waist_y,
        ]
        .map(|y| dvec2(80.0, y));
        let lean = Lean {
            roll: 8.0,
            ..Lean::default()
        };
        let hair = body.posed(&points, lean, Role::Head);
        // The head stays rigid, so its two points turn together.
        let turn = (hair[1] - hair[0])
            .angle_to(points[1] - points[0])
            .to_degrees();
        assert!((turn.abs() - 8.0 * 0.82).abs() < 1e-6, "{turn}");
        let side = [dvec2(80.0, points[2].y), points[3]];
        let along = body.posed(&side, lean, Role::Torso);
        assert!(hair[2].distance(along[0]) < 6.0, "{} {}", hair[2], along[0]);
        assert!(hair[3].distance(along[1]) < 1.0, "{} {}", hair[3], along[1]);
    }
}
