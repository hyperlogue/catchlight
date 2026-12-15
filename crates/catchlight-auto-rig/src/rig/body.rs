use std::collections::BTreeMap;

use glam::{DMat3, DVec2, DVec3, dvec2, dvec3};

use super::fields::{self, Tuning};
use super::frame::{Anchors, SIDES, mean};
use super::layers::{Rect, SOLID, Stack};
use super::pitch::Fit;
use super::seam::Seam;
use crate::ops::math::{interp, linspace, percentile, smoothstep};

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
}

struct Rigid {
    anchor: DVec2,
    target: DVec2,
    turn: DVec2,
}

impl Rigid {
    fn at(&self, p: DVec2) -> DVec2 {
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
        let root = dvec3(
            body.centre - 0.06 * body.length() * roll,
            body.pelvis_y() + 0.01 * body.length() * roll * roll,
            -0.15 * body.length() * lean.pitch.to_radians().sin(),
        );
        let frame = |y| body.lean_at(y, lean).rotation();
        let mut rows = linspace(body.pelvis_y(), body.a.chin_y, 65);
        let mut spine = vec![root];
        for pair in rows.windows(2) {
            let step = frame(f64::midpoint(pair[0], pair[1])).y_axis * (pair[1] - pair[0]);
            spine.push(spine[spine.len() - 1] + step);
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
        let (sin, cos) = lean.yaw.to_radians().sin_cos();
        let width = cos.hypot(body.tuning.torso_depth / 100.0 * sin);
        let x = p.x - body.centre;
        let x = x + x.clamp(-radius, radius) * (width / cos.max(0.1) - 1.0);
        let pelvis = body.pelvis_y();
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
        let body = self.body;
        let (radius, depth) = body.section(p);
        let surface = self.surface(p, depth, radius);
        let camera = dvec2(body.centre, body.shoulder_y - 0.7 * body.length());
        let distance = body.length() * body.tuning.turn_camera;
        let scale = (distance - depth) / (distance - surface.z).max(0.35 * distance);
        (camera + (surface.truncate() - camera) * scale, scale)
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
    #[must_use]
    pub fn measure(a: &Anchors, stack: &Stack, tuning: &Tuning) -> Self {
        let centre = a.torso.map_or(a.cx, |torso| torso.cx());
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
        }
    }

    #[must_use]
    pub fn length(&self) -> f64 {
        (self.a.waist_y - self.shoulder_y).max(1.0)
    }

    #[must_use]
    pub fn pelvis_y(&self) -> f64 {
        self.a.waist_y + 0.25 * self.length()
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
        let pelvis = self.pelvis_y();
        let chest = smoothstep((pelvis - y) / (pelvis - self.rib_y()));
        Lean {
            yaw: lean.yaw * (0.65 + 0.35 * chest),
            pitch: lean.pitch * (0.25 + 0.75 * chest),
            roll: lean.roll * (-0.35 + 1.35 * chest),
        }
    }

    fn ground(&self, y: f64) -> f64 {
        let span = (self.ankle_y - self.pelvis_y()) * 2.0 * self.tuning.turn_fade;
        smoothstep((self.ankle_y - y) / span.max(1.0))
    }

    fn section(&self, p: DVec2) -> (f64, f64) {
        let chin = self.a.chin_y;
        let neck = smoothstep((p.y - chin) / (self.shoulder_y - chin).max(1.0));
        let radius = self.half * (0.4 + 0.6 * neck);
        // Carry the centre seam around the rib cage while easing into the
        // side seams with a flat tangent, where the sleeves take over.
        let across = (p.x - self.centre).abs() / radius.max(1.0);
        let chest = smoothstep((p.y - chin) / (self.rib_y() - chin).max(1.0));
        let bulge = (1.0 + 0.4 * chest) * smoothstep(1.0 - across);
        let depth = radius * self.tuning.torso_depth / 100.0 * bulge;
        (radius, depth * self.ground(p.y))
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
            return fit.posed(&carried, lean.pitch, role);
        }
        let bent = Bent::new(self, lean);
        let head = bent.rigid(self.chin(), 0.82);
        let torso = |p: DVec2| {
            let neck = self.neck_weight(p);
            bent.project(p).0 * (1.0 - neck) + head.at(p) * neck
        };
        let points = points.iter().copied();
        match role {
            Role::Head => points.map(|p| head.at(p)).collect(),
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
            Role::Head => *p + rise,
            Role::Torso => torso(*p),
            Role::Arm(arm) => {
                let hanging = *p + torso(arm.root) - arm.root;
                torso(*p).lerp(hanging, arm.free(*p, 0.18))
            }
        };
        points.iter().map(breathe).collect()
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
}
