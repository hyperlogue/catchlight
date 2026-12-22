use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;
use std::sync::Arc;

use catchlight_core::MaskMode;
use catchlight_core::formats::clm::ClmFile;
use glam::{DVec2, dvec2};

use super::body::{Body, Lean, Role};
use super::expr::{self, Closure, Profile, mouth_expression_strength};
use super::expression_guides::{Contour, ExpressionGuides};
use super::fields::{self, Feature, Override, Tuning};
use super::frame::{self, Anchors, Roll, SIDES};
use super::gaze_rotation::{self, Gaze, Travel};
use super::hair_behind::Behind;
use super::head_track::{Follow, Track};
use super::layers::{
    FACE_COVER, FACE_LINE, FACE_OUT, FEATURES, HEADBACK, HairPiece, Layer, REST_BLUSH, Rect, SOLID,
    Stack, rest_blush,
};
use super::mouth::{self, Mouth};
use super::mouth_art::is_mouth;
use super::parts::{
    COVER, Detail, PartMesh, band_mesh, cut_mesh, mesh, painted_grid, split_at_row,
};
use super::pitch::CONTROL as BODY_PITCH;
use super::sheet::Blend;
use super::tree::{Axis, Deform, Fade, Group, Model, Node, Param, Part, Sensor, Weld, flatten};
use super::{
    arm_front, compact, expression_art, eyelid, limbs, motion_response, mouth_draw, sheet, strand,
};
use crate::clm::{self, NodeKind};
use crate::error::{Result, RigError};
use crate::grid::Mask;
use crate::ops::math::{arange, interp, linspace, median, smoothstep};
use crate::ops::par;

const HEIGHT_M: f64 = 1.7;

const HEAD_YAW: Param = Param::new("head_yaw", -30.0, 30.0, 0.0);
const HEAD_PITCH: Param = Param::new("head_pitch", -30.0, 30.0, 0.0);
const HEAD_ROLL: Param = Param::new("head_roll", -30.0, 30.0, 0.0);
const BODY_MOVE_X: Param = Param::new("body_move_x", -10.0, 10.0, 0.0);
const BODY_ROLL: Param = Param::new("body_roll", -10.0, 10.0, 0.0);
const BODY_YAW: Param = Param::new("body_yaw", -7.5, 7.5, 0.0);
const BODY_MOVE_Y: Param = Param::new("body_move_y", 0.0, 1.0, 0.0);
const FACE_BLUSH: Param = Param::new("blush", 0.0, 1.0, REST_BLUSH);

/// The inner keys sit nearer the front, where the far ear's path bends most.
const YAW_KEYS: [f64; 5] = [-30.0, -13.0, 0.0, 13.0, 30.0];
const PITCH_KEYS: [f64; 5] = [-30.0, -15.0, 0.0, 15.0, 30.0];
const NECK_RESPONSE: f64 = 0.5;
/// The share of the chin's rise on a nod up that the chin gives back.
const SEAT: f64 = 0.5;
/// How much more the neck leans after a turn with the head lowered, and
/// less with it raised, at a full nod.
const NECK_NOD: f64 = 0.25;
const ROLL_KEYS: [f64; 3] = [-30.0, 0.0, 30.0];
const MOVE_KEYS: [f64; 3] = [-10.0, 0.0, 10.0];
const UNIT: [f64; 2] = [0.0, 1.0];
const ENDS: [f64; 3] = [-1.0, 0.0, 1.0];
const JAW_DROP: f64 = 0.15;
const LIFT_SENSOR: f64 = 0.15;
const LIFT_SENSOR_LENGTH: f64 = 100.0;
const STRAND_CELLS: f64 = 3.0;

const FACE_TAGS: [&str; 3] = ["face", "face-shadow", "head"];
const FEATURE_TAGS: [&str; 8] = [
    "irides", "eye-", "eyewhite", "eyelash", "eyelid", "eyebrow", "mouth", "nose",
];

fn long(side: &str) -> &'static str {
    if side == "l" { "left" } else { "right" }
}

fn param(id: String, min: f64, max: f64, default: f64) -> Param {
    Param {
        id: id.into(),
        min,
        max,
        default,
    }
}

fn brow_inner(side: &str) -> Param {
    param(format!("brow_{}_inner_height", long(side)), -1.0, 1.0, 0.0)
}

fn cheek_raise(side: &str) -> Param {
    param(format!("cheek_{}_raise", long(side)), 0.0, 1.0, 0.0)
}

fn turn_axes() -> [Axis; 2] {
    [
        Axis::new(&HEAD_YAW, YAW_KEYS),
        Axis::new(&HEAD_PITCH, PITCH_KEYS),
    ]
}

fn halves(param: &Param) -> Axis {
    let Param { min, max, .. } = *param;
    Axis::new(param, [min, min / 2.0, 0.0, max / 2.0, max])
}

// Once the temple separates from the face, only the outer stroke on the
// skull should show. Sample the handoff close to neutral, before the two
// strokes are far enough apart to read as parallel lines.
fn cheek_fade(right: bool, degrees: f64) -> Fade<'static> {
    let direction = if right { 1.0 } else { -1.0 };
    let width = 3.0;
    let key = (HEAD_YAW.max * width / degrees.abs()).clamp(1.0, 15.0);
    let axis = [Axis::new(&HEAD_YAW, [-30.0, -key, 0.0, key, 30.0])];
    Fade::new(axis, move |v| {
        let angle = direction * degrees * v[0] / HEAD_YAW.max;
        1.0 - (angle / width).clamp(0.0, 1.0)
    })
}

fn blush_fade<'a>(layer: &Layer) -> Fade<'a> {
    let rest = REST_BLUSH;
    let at_rest = rest_blush(&layer.tag, &layer.image);
    let through_rest = [Axis::new(&FACE_BLUSH, [0.0, rest, 1.0])];
    if at_rest == 0.0 {
        Fade::new(through_rest, move |v| {
            ((v[0] - rest) / (1.0 - rest)).max(0.0)
        })
    } else if at_rest == rest {
        Fade::new([Axis::new(&FACE_BLUSH, UNIT)], |v| v[0])
    } else {
        Fade::new(through_rest, move |v| (v[0] / rest).min(1.0))
    }
}

/// How much of the head's turn or nod the slider plays, for a share tuning
/// where 0 is unset.
/// Maps -1..1 onto `-low..high`, 0 staying 0. A head drawn turned goes less
/// far on that way: the pace changes gradually over the middle of the range,
/// so it neither jumps at rest nor stalls at the near end.
fn eased(v: f64, [low, high]: [f64; 2]) -> f64 {
    const HALF: f64 = 0.5;
    let more = (high - low) / (1.0 - 0.5 * HALF);
    let slow = low - 0.25 * HALF * more;
    let ramp = (v + HALF).clamp(0.0, 2.0 * HALF);
    let past = (v - HALF).max(0.0);
    slow * v + more * (ramp * ramp / (4.0 * HALF) - 0.25 * HALF + past)
}

fn played(share: f64) -> f64 {
    if share == 0.0 { 1.0 } else { share }
}

#[derive(Debug, Clone)]
pub struct Rig {
    pub stack: Stack,
    pub anchors: Anchors,
    pub body: Body,
    mouth: Option<Mouth>,
    closed_eyes: BTreeMap<&'static str, Contour>,
    tuning: Tuning,
    figure: Rect,
    hair_unit: f64,
    track: Option<Track>,
    travel: DVec2,
    neck_lean_override: bool,
    pub(crate) cast: crate::headgraph::shadow::Cast,
    pub(crate) hair_depth: BTreeMap<String, super::hair_depth::Guide>,
    /// The row below which the back hair lies against the body, in the
    /// head's frame.
    pub(crate) hair_rest: Option<f64>,
    arms: arm_front::Split,
}

impl Rig {
    pub fn new(stack: &Stack, guides: Option<&ExpressionGuides>) -> Result<Self> {
        Self::tuned(stack, guides, &[])
    }

    pub fn tuned(
        stack: &Stack,
        guides: Option<&ExpressionGuides>,
        overrides: &[Override],
    ) -> Result<Self> {
        let anchors = frame::measure(stack)?;
        let tuning = fields::single_image_tuning(&anchors);
        Self::measured(stack, anchors, tuning, guides, overrides)
    }

    pub(crate) fn measured(
        stack: &Stack,
        anchors: Anchors,
        mut tuning: Tuning,
        guides: Option<&ExpressionGuides>,
        overrides: &[Override],
    ) -> Result<Self> {
        let guide = guides.and_then(|guides| guides.mouth.as_ref());
        let eyes = guides.and_then(|guides| guides.closed_eyes.as_ref());
        if let Some(guides) = guides {
            guides.check()?;
        }
        let (stack, outline) = mouth_draw::draw(stack, &anchors, guide)?;
        let refused = |message: &str| Err(RigError::Expression(message.to_owned()));
        if guide.is_some() && outline.is_none() {
            return refused("mouth guidance requires a measured mouth aperture");
        }
        if eyes.is_some_and(|eyes| !eyes.keys().eq(anchors.eyes.keys())) {
            return refused("closed-eye guidance must cover each measured eye and no other");
        }
        let stack = with_eye_art(stack, &anchors, guides)?;
        let chin = anchors.roll.to_canvas(dvec2(anchors.cx, anchors.chin_y));
        let stack = super::collar::with_facing(stack, chin.x);
        tuning.apply(overrides);
        let shown = stack.layers.iter().filter(|layer| layer.opacity > 0.0);
        let figure = Rect::union_all(shown.map(|layer| layer.bbox(SOLID)))
            .ok_or_else(|| RigError::Rig("the rig needs a visible layer".to_owned()))?;
        let roll = anchors.roll;
        let travel = dvec2(played(tuning.turn_share), played(tuning.nod_share));
        let stack = super::legs::underpaint(super::legs::parted(stack));
        let body = Body::measure(&anchors, &stack, &tuning);
        let (stack, arms) = arm_front::split(stack, |side| {
            body.arms.get(side).and_then(|arm| arm.seam.as_ref())
        });
        Ok(Self {
            hair_unit: strand::length_unit(anchors.face.h(), figure.h()),
            body,
            mouth: outline.map(|hole| Mouth::new(roll, hole, guide.cloned())),
            closed_eyes: eyes
                .into_iter()
                .flatten()
                .map(|(&side, eye)| (side, eye.samples))
                .collect(),
            hair_rest: super::hair_backing::lies_below(&stack, &anchors),
            stack,
            anchors,
            tuning,
            figure,
            track: None,
            travel,
            neck_lean_override: overrides.iter().any(|v| v.key() == "neck_follow_degrees"),
            cast: crate::headgraph::shadow::Cast::default(),
            hair_depth: BTreeMap::new(),
            arms,
        })
    }

    /// The rig with the face's parts following `track` as the head turns
    /// and nods.
    #[must_use]
    pub fn with_track(mut self, track: Option<Track>) -> Self {
        self.track = track;
        self
    }

    /// Finds the front hair that hangs behind the head, to turn it with the
    /// back hair.
    pub(crate) fn find_hanging_hair(&mut self) {
        let front = |l: &&Layer| {
            HairPiece::of(l).is_some_and(HairPiece::front) && !l.tag.contains("shadow")
        };
        for layer in self.stack.layers.iter().filter(front) {
            let Some(behind) = Behind::read(&self.stack, &self.anchors, layer) else {
                continue;
            };
            self.hair_depth
                .entry(layer.name.clone())
                .and_modify(|guide| guide.behind = Some(behind.clone()))
                .or_insert_with(|| super::hair_depth::Guide::hanging(behind));
        }
    }

    /// Sample the fitted keyforms within the single-image rig's playback
    /// angles, where no share is set. Calibration still covers the full
    /// poses in the guide.
    pub(crate) fn limit_fitted_travel(&mut self, overrides: &[Override]) {
        let limit = Tuning::default();
        let custom = |key| overrides.iter().any(|v| v.key() == key);
        if self.tuning.turn_share == 0.0 && !custom("turn_degrees") {
            self.travel.x =
                limit.turn_degrees / self.tuning.turn_degrees.abs().max(limit.turn_degrees);
        }
        if self.tuning.nod_share == 0.0 && !custom("nod_degrees") && !custom("nod_down") {
            let ratio = self.tuning.nod_down;
            let degrees = self.tuning.nod_degrees.abs();
            let steep = f64::midpoint(1.0, ratio).abs() * degrees;
            let bend = (1.0 - ratio).abs() * 0.5 * degrees;
            if steep + bend > limit.nod_degrees {
                // The larger of the two nod angles at ±s is steep*s + bend*s².
                self.travel.y = 2.0 * limit.nod_degrees
                    / (steep + (steep * steep + 4.0 * bend * limit.nod_degrees).sqrt());
            }
        }
    }

    #[must_use]
    pub const fn mouth_hole(&self) -> Option<&expr::Hole> {
        match &self.mouth {
            Some(mouth) => Some(&mouth.hole),
            None => None,
        }
    }

    fn jaw_drop(&self, p: DVec2, distance: f64) -> f64 {
        let a = &self.anchors;
        let down = smoothstep((p.y - a.mouth_y) / (a.chin_y - a.mouth_y).max(1e-6));
        distance * down * (-((p.x - a.cx) / (0.9 * a.rx)).powi(2)).exp()
    }

    fn cheek_lift(&self, p: DVec2, sign: f64) -> DVec2 {
        let a = &self.anchors;
        let cheek = dvec2(a.cx + sign * 0.6 * a.rx, a.mouth_y - 0.1 * a.rx);
        let d = (p - cheek) / (0.4 * a.rx);
        (-d.length_squared()).exp() * dvec2(sign * 0.015 * a.rx, -0.025 * a.rx)
    }

    fn chin(&self) -> DVec2 {
        let a = &self.anchors;
        a.roll.to_canvas(dvec2(a.cx, a.chin_y))
    }

    fn neck_join(&self, chin_y: f64) -> f64 {
        let stack = &self.stack;
        let found = stack.get("neck").and_then(|neck| neck.bbox(SOLID));
        let Some(neck) = found.filter(|neck| neck.y1 > chin_y) else {
            return self.anchors.shoulder_y;
        };
        let Some(top) = stack.get("topwear") else {
            return self.anchors.shoulder_y.min(neck.y1);
        };
        let columns = linspace(-0.2, 0.2, 9);
        let rows = arange(chin_y.floor(), neck.y1, 1.0);
        let covered = |y: &f64| {
            let hits = columns
                .iter()
                .filter(|&&x| top.sample(dvec2(neck.cx() + x * neck.w(), y + 0.5)) >= SOLID);
            2 * hits.count() >= columns.len()
        };
        let covered: Vec<bool> = rows.iter().map(covered).collect();
        let run = (0.05 * neck.h()).round_ties_even().max(3.0) as usize;
        let start = covered.windows(run).position(|run| !run.contains(&false));
        start.map_or(neck.y1, |start| rows[start])
    }

    fn neck_jaw(&self, chin_y: f64) -> f64 {
        let stack = &self.stack;
        let found = stack.get("neck").and_then(|neck| neck.bbox(SOLID));
        let (Some(neck), Some(face)) = (found, stack.get("face")) else {
            return chin_y;
        };
        if neck.y0 >= chin_y {
            return chin_y;
        }
        // The layer can include shoulders wider than the face. Probe the
        // throat just above the chin so the contacts stay on the jaw.
        let start = chin_y - 0.1 * self.anchors.face.h();
        let (_, radius) = self.neck_span(start, chin_y + 1.0);
        let x = self.chin().x;
        let rows = arange(neck.y0.floor(), chin_y.ceil(), 1.0);
        let meets = [x - 0.7 * radius, x + 0.7 * radius].map(|x| {
            let covered = |y: &&f64| face.sample(dvec2(x, **y + 0.5)) >= SOLID;
            rows.iter().rfind(covered).map_or(chin_y, |y| y + 0.5)
        });
        f64::midpoint(meets[0], meets[1]).min(chin_y)
    }

    // The collar stays vertical while the upper vertebrae carry the skull.
    // The effective centre of rotation is halfway along that bend.
    fn neck_bend(&self) -> Option<(f64, f64)> {
        self.track.as_ref()?;
        self.stack.get("neck")?;
        let chin = self.chin().y;
        let reach = 0.12 * self.anchors.face.h();
        let top = self.neck_jaw(chin) - reach;
        let root = self.neck_join(chin).min(chin + reach);
        (root > top + 1.0).then_some((top, root))
    }

    fn neck_roll<'a>(&self) -> Deform<'a> {
        let pivot = self.chin();
        let bend = self.neck_bend();
        let jaw = self.neck_jaw(pivot.y);
        let (join, radius) = self.neck_span(jaw, self.neck_join(pivot.y));
        let height = self.anchors.face.h();
        let degrees = self.tuning.roll_degrees;
        let socket = self.neck_socket(jaw);
        Deform::each([Axis::new(&HEAD_ROLL, ROLL_KEYS)], move |p, v| {
            if let Some((top, root)) = bend {
                let angle = v[0] / 30.0 * degrees.to_radians();
                let share = ((root - p.y) / (root - top)).clamp(0.0, 1.0);
                // Integrate a linearly growing tilt along the centre line.
                // Above the bend this agrees with the rigid head rotation.
                let arm = if p.y < top {
                    f64::midpoint(root, top) - p.y
                } else {
                    0.5 * share * (root - p.y)
                };
                let axis = dvec2(pivot.x, p.y) + arm * dvec2(-angle.sin(), 1.0 - angle.cos());
                let rise = (pivot.y - p.y) / height;
                // Keep the outside of the bend from following the axis
                // inwards under the ear. The inside is already opening.
                let lateral = p.x - pivot.x;
                let outer = (lateral * angle.signum()).clamp(0.0, radius);
                let flare = 0.19
                    * smoothstep((rise + 0.04) / 0.38)
                    * smoothstep((0.46 - rise) / 0.20)
                    * (v[0] / 30.0).abs();
                let width = lateral + outer * flare * angle.signum();
                return axis + DVec2::from_angle(-angle * share) * width;
            }
            let share = NECK_RESPONSE + (1.0 - NECK_RESPONSE) * socket(p);
            p.lerp(
                fields::neck_lean(p, pivot, jaw, join, v[0] / 30.0 * degrees),
                share,
            )
        })
    }

    // The paint hidden behind the cheeks must move with the skull. Otherwise
    // the top edge of a broad neck swings out from under the ear on a tilt.
    fn neck_socket(&self, jaw: f64) -> impl Fn(DVec2) -> f64 + use<> {
        let rise = (0.30 * self.anchors.face.h()).max(1.0);
        move |p| smoothstep((jaw - p.y) / rise)
    }

    /// Base row and half-width of the throat, excluding flared shoulders.
    fn neck_span(&self, jaw_y: f64, join_y: f64) -> (f64, f64) {
        let Some(neck) = self.stack.get("neck") else {
            return (join_y, 0.0);
        };
        let x = self.chin().x;
        let solid = |x: f64, y: f64| neck.sample(dvec2(x, y + 0.5)) >= SOLID;
        let width = |y: f64| {
            if !solid(x, y) {
                return None;
            }
            let reach = |step: f64| {
                let mut at = x;
                while solid(at + step, y) && (at - x).abs() < 4.0 * self.anchors.rx {
                    at += step;
                }
                at
            };
            Some(reach(1.0) - reach(-1.0))
        };
        let rows = arange(jaw_y.ceil(), join_y, 1.0);
        let mut rows = rows.into_iter();
        let Some(first) = rows.find_map(width) else {
            return (join_y, 0.0);
        };
        let base = rows.find(|&y| width(y).is_none_or(|w| w > 1.3 * first));
        (base.unwrap_or(join_y), 0.5 * first)
    }

    /// The turn and nod that sliders at `keys` play, in shares of the full
    /// ones.
    fn angles(&self, keys: &[f64]) -> (f64, f64) {
        let [turn, nod] = self.track.as_ref().map_or([[1.0; 2]; 2], Track::reach);
        (
            self.travel.x * eased(keys[0] / HEAD_YAW.max, turn),
            self.travel.y * eased(keys[1] / HEAD_PITCH.max, nod),
        )
    }

    // A finishing stroke on the silhouette, after the guide fit. Leave the
    // eye in its fitted position so the turning temple passes in front of it.
    fn temple(&self, p: DVec2, yaw: f64) -> f64 {
        let a = &self.anchors;
        let turn = self.tuning.turn_degrees.to_radians() * yaw;
        let side = (p.x - a.axis).signum();
        let across = (p.x - a.axis).abs() / a.rx;
        if turn == 0.0 || across <= 0.35 || self.stack.get(FACE_OUT).is_none() {
            return 0.0;
        }
        // A hidden eye leaves its temple to be shaped by the other one.
        let own = a.eyes.get(if side > 0.0 { "l" } else { "r" });
        let Some(eye) = own.or_else(|| a.eyes.values().next()) else {
            return 0.0;
        };
        let hidden = |turn: f64| {
            let far = if side * turn > 0.0 {
                1.0 - turn.cos()
            } else {
                0.0
            };
            (a.rx * far).min(0.14 * eye.opening.w()).min(0.08 * a.rx)
        };
        let depth = hidden(a.facing + turn) - hidden(a.facing);
        let height = (0.7 * eye.opening.w()).clamp(0.26 * a.rx, 0.36 * a.rx);
        let row = (p.y - eye.opening.cy()) / height;
        -side * depth * smoothstep((across - 0.35) / 0.55) * (-row * row).exp()
    }

    fn correction(&self, follow: Follow, p: DVec2, yaw: f64, pitch: f64) -> DVec2 {
        let mut offset = self.track.as_ref().map_or(DVec2::ZERO, |track| {
            track.at(follow, p, yaw, pitch) * self.tuning.head_track
        });
        if matches!(follow, Follow::Shell | Follow::Ball) {
            offset.x += self.temple(p, yaw);
        }
        offset
    }

    /// Where the chin goes as the head turns and nods, before the seat.
    fn chin_placed(&self, yaw: f64, pitch: f64) -> DVec2 {
        let (a, t) = (&self.anchors, &self.tuning);
        let chin = dvec2(a.cx, a.chin_y);
        let turned = chin + self.shell(chin, yaw, pitch);
        turned + fields::head_placement(a, turned, yaw, pitch, t)
    }

    /// How far the head at `p` settles back down as it nods up: a share of
    /// how far the chin rises at the chin, and all of it at the crown, so
    /// the head tips back on the neck rather than lifting off it.
    fn seat(&self, p: DVec2, yaw: f64, pitch: f64) -> DVec2 {
        // A fitted guide already includes the lift of the chin and crown.
        if self.track.is_some() || pitch <= 0.0 {
            return DVec2::ZERO;
        }
        let a = &self.anchors;
        let rise = (a.chin_y - self.chin_placed(yaw, pitch).y).max(0.0);
        let up = ((a.chin_y - p.y) / (a.chin_y - a.crown_y).max(1.0)).clamp(0.0, 1.0);
        dvec2(0.0, rise * (SEAT + (1.0 - SEAT) * up))
    }

    fn shell(&self, p: DVec2, yaw: f64, pitch: f64) -> DVec2 {
        fields::crowned(&self.anchors, p, yaw, pitch, &self.tuning)
            + self.correction(Follow::Shell, p, yaw, pitch)
    }

    // The forehead fit moves the seam between the traced skin and the
    // ball of the skull. Sample that same surface under the hair roots.
    fn scalp(&self) -> impl Fn(DVec2, f64, f64) -> DVec2 + '_ {
        let a = &self.anchors;
        let (top, brow) = fields::crown_rows(a);
        let seam = self.track.as_ref().map_or(top, |track| {
            top + track.forehead.offset(a, dvec2(a.axis, top)).y * self.tuning.head_track
        });
        move |p, yaw, pitch| {
            let shell = self.shell(p, yaw, pitch);
            if seam <= top || p.y >= brow {
                return shell;
            }
            let ball = fields::ball(a, p, yaw, pitch, &self.tuning)
                + self.correction(Follow::Ball, p, yaw, pitch);
            shell.lerp(ball, fields::on_ball_between((seam, brow), p.y))
        }
    }

    // Project both sheets from the same dome. The brow sets the depth of
    // the fringe. A forehead sample sets the depth farther up, allowing for
    // the stand-off of the hair over the fitted, often recessed, skull.
    fn hair_surface(&self, yaw: f64, pitch: f64) -> impl Fn(DVec2) -> DVec2 + '_ {
        let (a, t) = (&self.anchors, &self.tuning);
        let height = (a.eye_y - a.crown_y).max(1.);
        let forehead = dvec2(a.axis, a.eye_y - 0.55 * height);
        let brow = dvec2(a.axis, fields::crown_rows(a).1);
        let turn = (t.turn_degrees * yaw).to_radians();
        let front = fields::feature(a, Feature::Brow, brow, yaw, pitch, t)
            + self.correction(Follow::Feature(Feature::Brow), brow, yaw, pitch)
            + dvec2(
                (t.hair_depth - Tuning::default().hair_depth) * a.rx * turn.sin(),
                0.,
            );
        let scalp = self.scalp()(forehead, yaw, pitch);
        let tracked = self.track.as_ref().map_or(0., |_| t.head_track);
        let root = scalp.lerp(front, 0.56 * tracked);
        let half = [false, true].map(|left| {
            let outer = a.front_outline.half(left, brow.y);
            f64::midpoint(outer, a.rx).clamp(a.rx, 1.35 * a.rx)
        });
        move |p| {
            // A rounded longitudinal section becomes vertical at the eye.
            // Continue its depth down hanging locks, with no change in slope.
            let v = ((a.eye_y - p.y).max(0.) / (a.eye_y - forehead.y)).powi(2);
            let section = front.lerp(root, 2. * v / (1. + v));
            let x = p.x - a.axis;
            let u = x / half[usize::from(x < 0.)];
            let depth = (-1.25 * u * u).exp();
            let shift = t.shift_x / 100. * a.rx * yaw * t.hair_shift;
            let dx = (turn.cos() - 1.) * x * depth + shift * (1. - depth);
            section * depth + dvec2(dx, 0.)
        }
    }

    /// The front hair that hangs behind the head, by the piece it belongs to.
    pub(super) fn cut_hair(&self) -> Vec<(HairPiece, &Behind)> {
        let cut = |layer: &Layer| {
            let behind = self.hair_depth.get(&layer.name)?.behind.as_ref()?;
            Some((HairPiece::of(layer)?, behind))
        };
        self.stack.layers.iter().filter_map(cut).collect()
    }

    fn turned_ear(&self, ear: &Rect, yaw: f64, pitch: f64) -> glam::DAffine2 {
        let (a, t) = (&self.anchors, &self.tuning);
        let mut frame = fields::ear_frame(a, ear, yaw, t, |p| {
            fields::ear(a, p, yaw, pitch, t) + self.correction(Follow::Ear, p, yaw, pitch)
        });
        // Tuck the ear as a unit so its upper rim cannot peek out
        // through the recessed temple.
        frame.translation.x += self.temple(dvec2(ear.cx(), a.eye_y), yaw);
        fields::seat_ear(a, ear, frame, |p| self.shell(p, yaw, pitch))
    }

    fn neck_follow(&self) -> Deform<'_> {
        let pivot = self.chin();
        let jaw = self.neck_jaw(pivot.y);
        let collar = self.neck_join(pivot.y);
        let (base, radius) = self.neck_span(jaw, collar);
        let degrees = self.tuning.neck_follow_degrees;
        if self.neck_lean_override {
            return Deform::each(turn_axes(), move |p, v| {
                let (yaw, pitch) = self.angles(v);
                fields::neck_follow(p, base, yaw * (1.0 - NECK_NOD * pitch) * degrees)
            });
        }
        let (a, t) = (&self.anchors, &self.tuning);
        // A raised lapel or shoulder can reach the cheek beside a long open
        // neckline. Bend down to the measured opening in front of the neck.
        let base = base.max(jaw + 1.0);
        let socket = self.neck_socket(jaw);
        let shade = self.track.as_ref().and_then(|_| {
            if radius < 1.0 || self.stack.get("face-shadow").is_some() {
                return None;
            }
            super::jaw_shadow::Jaw::measure(self.stack.get("face")?, a)
        });
        let root = self
            .stack
            .get("neck")
            .and_then(|neck| neck.bbox(SOLID))
            .map_or(collar, |rect| {
                if self.stack.get("topwear").is_some() {
                    collar
                } else {
                    rect.y1.min(collar + 0.06 * a.face.h())
                }
            });
        Deform::new(turn_axes(), move |points, v| {
            let (yaw, pitch) = self.angles(v);
            let place = |at| {
                let turned = at + self.shell(at, yaw, pitch);
                turned
                    + fields::head_placement(a, turned, yaw, pitch, t)
                    + self.seat(turned, yaw, pitch)
            };
            let shadow = shade.as_ref().map(|shape| {
                let aligned: Vec<_> = points.iter().map(|&p| a.roll.to_aligned(p)).collect();
                shape.project(&aligned, place, self.cast.at(pitch).depth)
            });
            let placed = place(dvec2(a.cx, a.chin_y));
            let chin = a.roll.to_canvas(placed) - pivot;
            let delta = chin * dvec2(0.36, 0.12) * NECK_RESPONSE;
            let drift = |offset: DVec2| {
                dvec2(
                    (0.55 * offset.x).clamp(-0.24 * radius, 0.24 * radius),
                    (0.55 * offset.y).clamp(-0.05 * a.face.h(), 0.24 * (root - pivot.y).max(0.0)),
                )
            };
            let crown = drift(chin);
            let angle = (yaw * t.turn_degrees).to_radians();
            let stretch = (pitch * t.nod_degrees).to_radians();
            let taper = 0.24 * stretch.sin() + 0.35 * (1.0 - angle.cos());
            let twist = 0.12 * angle.sin();
            points
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let side = ((p.x - pivot.x) / radius.max(1.0)).clamp(-1.0, 1.0);
                    if self.track.is_some() && radius >= 1.0 {
                        // The jaw slides over the neck. Move a strip of
                        // skin with the cast, with only a small fraction
                        // of that travel reaching the silhouette.
                        let rise = (pivot.y - p.y) / a.face.h();
                        let travel = smoothstep((root - p.y) / (root - jaw).max(0.75 * radius));
                        let (front, offset) = shadow.as_ref().map_or((1., delta), |cast| {
                            (1.0 - side * side, a.roll.to_canvas(cast[i]) - *p)
                        });
                        let [slide, lift] = drift(offset).to_array();
                        // Widen the upper sides towards the mastoids as
                        // the jaw turns away. Let the cast slide inside.
                        // The far side is covered by the cheek. Leave room
                        // there for the outside of a simultaneous roll.
                        let far = smoothstep(yaw * side / 0.7);
                        let flare = 0.24
                            * smoothstep((rise - 0.04) / 0.32)
                            * yaw.hypot(pitch).min(1.0)
                            * (1.0 - far)
                            - 0.18 * smoothstep((rise + 0.04) / 0.38) * far;
                        let throat = dvec2(
                            (0.04 + 0.96 * front) * slide + radius * side * flare,
                            (0.16 + 0.84 * front) * lift,
                        );
                        // Blend to a single translation up inside the head.
                        // Projecting each hidden texel onto the skull folds
                        // the neck back on itself at the extremes.
                        let cap = smoothstep((rise - 0.25) / 0.32);
                        return *p + travel * throat.lerp(crown, cap);
                    }
                    let follow = smoothstep((base - p.y) / (base - jaw));
                    // Keep both the collar and jaw widths.
                    let span = 4.0 * follow * (1.0 - follow) * radius.min(base - jaw);
                    let throat =
                        *p + follow * delta - dvec2(span * side * (taper + twist * side), 0.0);
                    let contact = socket(*p);
                    if contact == 0.0 {
                        return throat;
                    }
                    let placed = a.roll.to_canvas(place(a.roll.to_aligned(*p)));
                    throat.lerp(placed, contact)
                })
                .collect()
        })
    }
}

fn with_eye_art(
    stack: Stack,
    anchors: &Anchors,
    guides: Option<&ExpressionGuides>,
) -> Result<Stack> {
    match guides.and_then(|guides| guides.closed_eyes.as_ref()) {
        Some(closed) => expression_art::eyes(stack, anchors, closed),
        None => Ok(stack),
    }
}

const LIDS: [(&str, f64, f64, bool); 6] = [
    ("eye-aperture", 0.0, 1.0, false),
    ("eyelash", 0.88, 1.0, false),
    ("eyelash-shadow", 0.88, 1.0, true),
    ("eyelash-bottom", 1.0, 0.6, true),
    ("eyelid-crease", 1.0, 0.35, true),
    ("eye-corner", 0.88, 1.0, true),
];
const CLOSED_ART: [(&str, &str); 2] = [
    ("eyelash", "eyelash-closed"),
    ("eyelid-crease", "eyelid-fold-closed"),
];
const LASH_HANDOFF: f64 = 0.19;
/// The `eye_*_open` value of the widest eye; 1 is the drawing.
const WIDE: f64 = 1.2;
/// How far the upper and lower lids part past the drawing at the widest,
/// at the eye's middle, as shares of the opening's height.
const WIDE_PART: [f64; 2] = [0.22, 0.08];
/// How much of the opening a full squint closes.
const SQUINT: f64 = 0.45;
/// The share of its way to closing that the upper lid's inner end travels
/// with a full inner brow raise or frown.
const LID_FOLLOW: f64 = 0.3;

struct Lids<'a> {
    roll: Roll,
    opening: Rect,
    step: f64,
    closure: Closure,
    stack: &'a Stack,
    side: &'static str,
    open: Param,
    squint: Param,
}

impl<'a> Lids<'a> {
    /// `closing`, partly closed by the squint. Past the drawing the lids part
    /// wider, holding the corners where the lash meets the white's edge.
    fn squinted(&self, closing: Deform<'a>) -> Deform<'a> {
        let open = closing.axes.into_iter().next();
        let mut keys = open.map_or_else(|| UNIT.to_vec(), |axis| axis.keys);
        keys.push(WIDE);
        let axes = [
            Axis::new(&self.open, keys),
            Axis::new(&self.squint, [0.0, 0.5, 1.0]),
        ];
        let field = closing.field;
        let (roll, opening, closure) = (self.roll, self.opening, self.closure.clone());
        Deform::new(axes, move |points, v| {
            let posed = field(points, &[v[0].min(1.0) * (1.0 - SQUINT * v[1])]);
            let wide = ((v[0] - 1.0) / (WIDE - 1.0)).max(0.0);
            if wide == 0.0 {
                return posed;
            }
            let h = opening.h();
            points
                .iter()
                .zip(posed)
                .map(|(&p, q)| {
                    let a = roll.to_aligned(p);
                    let u = (a.x - opening.x0) / opening.w();
                    let middle = (4.0 * u * (1.0 - u)).clamp(0.0, 1.0);
                    let upper = smoothstep((closure.y(a.x) - a.y) / (0.3 * h) + 0.5);
                    let part = WIDE_PART[0] * upper - WIDE_PART[1] * (1.0 - upper);
                    let lifted = dvec2(a.x, a.y - part * h * middle * wide);
                    q + roll.to_canvas(lifted) - p
                })
                .collect()
        })
    }

    fn get(&self, kind: &str) -> Option<&'a Layer> {
        self.stack.get(&format!("{kind}-{}", self.side))
    }

    fn fade(&self) -> Fade<'a> {
        let axis = self.axis(&[0.0, 0.15, 0.3, 0.45, 0.6, 1.0]);
        Fade::new(axis, |v| smoothstep((v[0] - 0.15) / 0.45))
    }

    fn handoff(&self, lash: bool, closed: bool) -> Fade<'a> {
        // A little overlap keeps the ink solid as the stroke narrows. The
        // crease can change later, once there is room above the open lash.
        if lash {
            let axis = self.axis(&[0.0, 0.045, 0.09, 0.14, LASH_HANDOFF, 1.0]);
            Fade::new(axis, move |v| {
                let distance = if closed { LASH_HANDOFF - v[0] } else { v[0] };
                smoothstep(distance / 0.14)
            })
        } else {
            let axis = self.axis(&[0.0, 0.12, 0.18, 0.24, 0.32, 1.0]);
            Fade::new(axis, move |v| {
                let open = smoothstep((v[0] - 0.12) / 0.2);
                if closed { 1.0 - open } else { open }
            })
        }
    }

    fn axis(&self, keys: &[f64]) -> [Axis; 1] {
        [Axis::new(&self.open, keys)]
    }

    fn profile(&self, layer: &Layer) -> Option<Profile> {
        let most = layer.alpha.data().iter().copied().fold(0.0, f32::max);
        let threshold = (f64::from(most) / 2.0).min(0.2);
        if threshold <= 0.01 {
            return None;
        }
        let bounds = self.roll.box_to_aligned(&layer.bbox(threshold.min(0.05))?);
        expr::profile(layer, &self.roll, &bounds, self.step, threshold)
    }

    fn core(&self, stroke: &Profile) -> f64 {
        let inset = 0.2 * self.opening.w();
        let inner = self.opening.x0 + inset..self.opening.x1 - inset;
        let edges = stroke.top.iter().zip(&stroke.bottom);
        let widths = || edges.clone().map(|(top, bottom)| bottom - top);
        let middle = widths().zip(&stroke.xs);
        let middle: Vec<f64> = middle
            .filter(|(_, x)| **x > inner.start && **x < inner.end)
            .map(|(width, _)| width)
            .collect();
        let width = if middle.is_empty() {
            median(&widths().collect::<Vec<_>>())
        } else {
            median(&middle)
        };
        (width / 2.0).max(self.step)
    }

    fn band(
        &self,
        part: &mut Part<'_>,
        columns: usize,
        rows: [usize; 3],
        edges: impl Fn(f64) -> (f64, f64),
    ) {
        let bounds = part.bounds(&self.roll);
        let xs = linspace(bounds.x0, bounds.x1, columns + 1);
        part.mesh = band_mesh(part.layer, &self.roll, &bounds, &xs, edges, rows);
    }

    fn stroke(&self, part: &mut Part<'_>, stroke: &Profile) {
        let core = self.core(stroke);
        self.band(part, 128, [2, 1, 2], |x| {
            let centre = stroke.centre_at(x);
            (centre - core, centre + core)
        });
    }

    fn closing(
        &self,
        drawn: Option<Profile>,
        target: Option<Profile>,
        lash: bool,
        squash: f64,
        share: f64,
    ) -> Deform<'a> {
        let (from, to) = match (drawn, target) {
            (Some(from), Some(to)) => (from, to),
            // Without a second drawing the open lash remains visible. Preserve
            // the stroke weight but tuck the tall outer corner into the blink.
            (Some(stroke), None) if lash => {
                let core = self.core(&stroke);
                let closure = self.closure.clone();
                return aligned(self.roll, self.axis(&UNIT), move |p, v| {
                    let old = stroke.centre_at(p.x);
                    let offset = expr::lash_offset(p.y - old, core, 0.2);
                    let shut = closure.y(p.x) + offset * squash;
                    dvec2(p.x, p.y + (shut - p.y) * (1.0 - v[0]))
                });
            }
            (drawn, _) => {
                let closure = self.closure.clone();
                return Deform::aligned(self.roll, self.axis(&UNIT), move |points, v| {
                    let closed = expr::blink(points, &closure, drawn.as_ref(), squash, share);
                    points
                        .iter()
                        .zip(closed)
                        .map(|(p, shut)| p + (shut - p) * (1.0 - v[0]))
                        .collect()
                });
            }
        };
        let core = self.core(&from);
        let axis = if lash {
            self.axis(&[0.0, 0.05, 0.1, 0.2, 0.35, 1.0])
        } else {
            self.axis(&UNIT)
        };
        aligned(self.roll, axis, move |p, v| {
            let (old, new) = (from.centre_at(p.x), to.centre_at(p.x));
            let (scale, squeeze) = if lash {
                (v[0].max(0.2), 0.25 + 0.75 * smoothstep(v[0] / 0.35))
            } else {
                (1.0, 1.0)
            };
            let offset = expr::lash_offset(p.y - old, core, scale) * squeeze;
            dvec2(p.x, old * v[0] + new * (1.0 - v[0]) + offset)
        })
    }

    fn opening(&self, target: Option<Profile>, centre: Profile, lash: bool) -> Deform<'a> {
        let core = self.core(&centre);
        let axis = if lash {
            self.axis(&[0.0, 0.05, 0.1, 0.35, 1.0])
        } else {
            self.axis(&UNIT)
        };
        aligned(self.roll, axis, move |p, v| {
            let middle = centre.centre_at(p.x);
            let mut y = p.y;
            if lash {
                let squeeze = 1.0 - 0.5 * smoothstep(v[0] / 0.1);
                let scale = 1.0 - 0.5 * (v[0] / LASH_HANDOFF).min(1.0);
                y = middle + expr::lash_offset(p.y - middle, core, scale) * squeeze;
            }
            let shift = target.as_ref().map(|target| target.centre_at(p.x) - middle);
            dvec2(p.x, y + shift.unwrap_or(0.0) * v[0])
        })
    }
}

fn aligned<'a>(
    roll: Roll,
    axes: impl Into<Vec<Axis>>,
    field: impl Fn(DVec2, &[f64]) -> DVec2 + Send + Sync + 'a,
) -> Deform<'a> {
    Deform::aligned(roll, axes, move |points, values| {
        points.iter().map(|&p| field(p, values)).collect()
    })
}

struct Lift {
    run: f64,
    height: f64,
    slope: f64,
}

struct Builder<'a> {
    rig: &'a Rig,
    a: &'a Anchors,
    tuning: &'a Tuning,
    stack: &'a Stack,
    claimed: BTreeSet<&'a str>,
}

impl<'a> Builder<'a> {
    fn part(&mut self, layer: &'a Layer, detail: Detail) -> Part<'a> {
        self.claimed.insert(&layer.name);
        Part::new(layer, Self::part_mesh(layer, detail, self.a.face.h()))
    }

    fn part_mesh(layer: &Layer, detail: Detail, face_height: f64) -> PartMesh {
        if layer.tag == "hair-shadow" {
            return cut_mesh(layer);
        }
        if matches!(layer.tag.as_str(), "eyebrow-l" | "eyebrow-r")
            && let Some(mesh) = super::parts::brow_mesh(layer)
        {
            return mesh;
        }
        // Match cell size across the face and its ink. A contour triangulation
        // can fold thin slivers of paint even when the skin turns smoothly.
        if detail == Detail::Skin {
            let [_, _, w, h] = layer.place;
            let cells = (24.0 * w.max(h) / face_height).ceil().clamp(8.0, 24.0);
            return painted_grid(layer, cells as usize);
        }
        mesh(layer, detail, None)
    }

    fn take_where(&mut self, detail: Detail, wanted: impl Fn(&Layer) -> bool) -> Vec<Part<'a>> {
        let layers = self.stack.layers.iter();
        let layers: Vec<_> = layers
            .filter(|layer| !self.claimed.contains(&*layer.name) && wanted(layer))
            .collect();
        self.claimed.extend(layers.iter().map(|layer| &*layer.name));
        let height = self.a.face.h();
        let meshes = par::map(&layers, |layer| Self::part_mesh(layer, detail, height));
        let parts = layers.into_iter().zip(meshes);
        parts.map(|(layer, mesh)| Part::new(layer, mesh)).collect()
    }

    fn take(&mut self, detail: Detail, tags: &[&str]) -> Vec<Part<'a>> {
        self.take_where(detail, |layer| tags.contains(&layer.motion_tag()))
    }

    fn take_side(&mut self, detail: Detail, kinds: &[&str], side: &str) -> Vec<Part<'a>> {
        let tags: Vec<String> = kinds.iter().map(|kind| format!("{kind}-{side}")).collect();
        self.take_where(detail, |layer| tags.iter().any(|t| t == layer.motion_tag()))
    }

    fn aligned(
        &self,
        axes: impl Into<Vec<Axis>>,
        field: impl Fn(DVec2, &[f64]) -> DVec2 + Send + Sync + 'a,
    ) -> Deform<'a> {
        aligned(self.a.roll, axes, field)
    }

    fn turned(
        &self,
        field: impl Fn(&'a Rig, DVec2, f64, f64) -> DVec2 + Send + Sync + 'a,
    ) -> Deform<'a> {
        let rig = self.rig;
        self.aligned(turn_axes(), move |p, v| {
            let (yaw, pitch) = rig.angles(v);
            p + field(rig, p, yaw, pitch)
        })
    }

    /// [`Self::turned`], with the head graph's tracked motion for `follow`
    /// added where the rig has one.
    fn tracked(
        &self,
        follow: Follow,
        field: impl Fn(&'a Anchors, DVec2, f64, f64, &'a Tuning) -> DVec2 + Send + Sync + 'a,
    ) -> Deform<'a> {
        self.turned(move |rig, p, yaw, pitch| {
            field(&rig.anchors, p, yaw, pitch, &rig.tuning) + rig.correction(follow, p, yaw, pitch)
        })
    }

    fn feature_group(
        &self,
        kind: Feature,
        name: impl Into<String>,
        cells: (usize, usize),
        children: Vec<Node<'a>>,
    ) -> Group<'a> {
        let turned = self.tracked(Follow::Feature(kind), move |a, p, yaw, pitch, tuning| {
            fields::feature(a, kind, p, yaw, pitch, tuning)
        });
        Group::new(name, [turned], cells, children)
    }

    fn eye(&mut self, side: &'static str, skin: &mut [Node<'a>]) -> Result<Option<Group<'a>>> {
        let Some(eye) = self.a.eyes.get(side) else {
            return Ok(self.eye_without_opening(side));
        };
        let opening = eye.opening;
        let closure = Closure::of(eye);
        let lids = Lids {
            roll: self.a.roll,
            opening,
            step: (opening.w() / 90.0).max(0.2),
            closure: match self.rig.closed_eyes.get(side) {
                Some(samples) => closure.with_curve(samples, opening.h()),
                None => closure,
            },
            stack: self.stack,
            side,
            open: param(format!("eye_{}_open", long(side)), 0.0, WIDE, 1.0),
            squint: param(format!("eye_{}_squint", long(side)), 0.0, 1.0, 0.0),
        };
        let mut members = self.lids(&lids)?;
        let closure = lids.closure.clone();
        let axes = [cheek_raise(side), lids.open.clone()].map(|param| Axis::new(&param, UNIT));
        let smile = self.aligned(axes.clone(), move |p, v| {
            let lift = closure.smile_lift(p, opening.h(), v[1]);
            dvec2(p.x, p.y - v[0] * lift)
        });
        // The upper lid follows the inner brow, lowering under a frown and
        // lifting with a worried brow, so the eyes carry the brow's mood even
        // where the fringe hides the brow.
        let closure = lids.closure.clone();
        let inward = if side == "r" { 1.0 } else { -1.0 };
        let followed = [
            Axis::new(&brow_inner(side), ENDS),
            Axis::new(&lids.open, UNIT),
        ];
        let follow = self.aligned(followed, move |p, v| {
            let across = ((p.x - opening.cx()) / (opening.w() / 2.0) * inward).clamp(-1.0, 1.0);
            let inner = if v[0] < 0.0 {
                0.65 + 0.35 * across
            } else {
                smoothstep((across + 0.2) / 1.2)
            };
            let shut = closure.y(p.x) - p.y;
            let above = smoothstep(shut / (0.25 * opening.h()));
            dvec2(p.x, p.y - shut * LID_FOLLOW * v[0] * inner * above * v[1])
        });
        // Move the lid and its clipping mask together. The white underneath
        // extends beyond both corners and would fold under the same bend.
        for part in &mut members {
            if !part.layer.tag.starts_with("eyelid-crease-") {
                part.deforms.push(smile.clone());
            }
            part.deforms.push(follow.clone());
        }
        members.extend(self.take_side(Detail::Feature, &["eyewhite", "eye-close"], side));
        let drawn_shut = lids.get("eyelash-closed").is_some();
        for mut part in self.take_side(Detail::Feature, &["eyelid-top", "eyelid-bottom"], side) {
            // Split lash paint inside the opening would leave a second
            // outline as the lower lid rises.
            let overlaps = part.layer.bbox(SOLID).is_some_and(|bounds| {
                let bounds = lids.roll.box_to_aligned(&bounds);
                bounds.y0 < opening.y1 && bounds.y1 > opening.y0
            });
            if overlaps {
                let bottom = part.layer.tag.starts_with("eyelid-bottom-");
                part.fades.push(Fade::new(axes.clone(), move |v| {
                    if bottom { v[1] * (1.0 - v[0]) } else { v[1] }
                }));
            } else if drawn_shut {
                part.fades.push(lids.fade());
            }
            members.push(part);
        }

        let iris = eye.iris.map(|iris| {
            let irises = self.irises(&lids, &mut members, skin);
            let region = iris.pad(0.14, 0.0);
            let turned = self.turned(move |rig, p, yaw, _| {
                let far = (region.cx() - rig.anchors.cx) * yaw > 0.0;
                fields::iris(&region, p, far, yaw, &rig.tuning)
            });
            let name = format!("Iris {}", side.to_uppercase());
            Group::new(name, [turned], (3, 3), nodes(irises))
        });
        members.sort_by_key(|part| part.layer.rank);
        let mut children = nodes(members);
        children.extend(iris.map(Node::from));
        let name = format!("Eye {}", side.to_uppercase());
        Ok(Some(self.feature_group(
            Feature::Eye,
            name,
            (4, 3),
            children,
        )))
    }

    fn lids(&mut self, lids: &Lids<'a>) -> Result<Vec<Part<'a>>> {
        let side = lids.side;
        let mut members = Vec::new();
        for (kind, squash, share, fades) in LIDS {
            let lash = kind == "eyelash";
            let closed = CLOSED_ART.iter().find(|(open, _)| *open == kind);
            let closed = closed.and_then(|(_, closed)| lids.get(closed));
            for mut part in self.take_side(Detail::Feature, &[kind], side) {
                let drawn = lids.profile(part.layer);
                if let Some(drawn) = &drawn {
                    if kind == "eye-aperture" {
                        lids.band(&mut part, 128, [1, 3, 1], |x| {
                            (drawn.top_at(x), drawn.bottom_at(x))
                        });
                    } else if lash || kind == "eyelash-bottom" {
                        lids.stroke(&mut part, drawn);
                    }
                }
                let target = closed.and_then(|layer| lids.profile(layer));
                let closing = lids.closing(drawn, target, lash, squash, share);
                part.deforms.push(lids.squinted(closing));
                if closed.is_some() {
                    part.fades.push(lids.handoff(lash, false));
                } else if fades {
                    part.fades.push(lids.fade());
                }
                members.push(part);
            }
        }
        for (kind, closed) in CLOSED_ART {
            let Some(layer) = lids.get(closed) else {
                continue;
            };
            let lash = kind == "eyelash";
            let target = lids.get(kind).and_then(|old| lids.profile(old));
            let blank = || RigError::Expression("the closed-eye artwork is blank".to_owned());
            let centre = lids.profile(layer).ok_or_else(blank)?;
            for mut part in self.take_side(Detail::Feature, &[closed], side) {
                if lash {
                    lids.stroke(&mut part, &centre);
                }
                let opening = lids.opening(target.clone(), centre.clone(), lash);
                part.deforms.push(opening);
                part.fades.push(lids.handoff(lash, true));
                members.push(part);
            }
        }
        let aperture = lids.get("eye-aperture");
        if let Some((xs, bottom)) = aperture.and_then(|layer| eyelid::lower_edge(layer, &lids.roll))
        {
            let edge = Arc::new(move |x| interp(x, &xs, &bottom));
            let unit = lids.opening.w() / 50.0;
            for mut part in self.take_side(Detail::Feature, &["eyelid-edge"], side) {
                lids.band(&mut part, 256, [1, 3, 1], |x| {
                    (edge(x) - unit, edge(x) + unit)
                });
                let (edge, closure) = (Arc::clone(&edge), lids.closure.clone());
                let closing = self.aligned(lids.axis(&UNIT), move |p, v| {
                    let shut = closure.y(p.x) - edge(p.x);
                    dvec2(p.x, p.y + shut * (1.0 - v[0]))
                });
                part.deforms.push(lids.squinted(closing));
                let axis = lids.axis(&[0.0, 0.03, 0.06, 1.0]);
                part.fades
                    .push(Fade::new(axis, |v| smoothstep(v[0] / 0.06)));
                members.push(part);
            }
        }
        Ok(members)
    }

    fn irises(
        &mut self,
        lids: &Lids<'a>,
        members: &mut [Part<'a>],
        skin: &mut [Node<'a>],
    ) -> Vec<Part<'a>> {
        let side = lids.side;
        let travel = self.gaze_travel(lids);
        let drivers =
            ["x", "y"].map(|axis| param(format!("eye_{}_gaze_{axis}", long(side)), -1.0, 1.0, 0.0));
        let mut irises = self.take_side(Detail::Feature, &["irides", "eye-gloss"], side);
        let aperture = lids.get("eye-aperture");
        let gaze = aperture.and_then(|layer| Gaze::fit(layer, &irises, &lids.roll, travel));
        let Some(gaze) = gaze else {
            let axes = drivers.each_ref().map(|driver| Axis::new(driver, ENDS));
            for part in &mut irises {
                let share = gaze_rotation::share(part);
                part.deforms.push(self.aligned(axes.clone(), move |p, v| {
                    let shift = travel.at(dvec2(v[0], -v[1])) * share;
                    p + shift
                }));
            }
            return irises;
        };
        let nearby = |part: &&mut Part<'_>| {
            let tag = &*part.layer.tag;
            let own = tag.strip_suffix(side).is_some_and(|t| t.ends_with('-'));
            FACE_TAGS.contains(&tag) || tag == FACE_OUT || own
        };
        let skin = skin.iter_mut().filter_map(|node| match node {
            Node::Part(part) => Some(part),
            Node::Group(_) | Node::Sensor(_) => None,
        });
        for part in members.iter_mut().chain(skin.filter(nearby)) {
            gaze.bind_lid(part, &drivers, &lids.open);
        }
        for part in &mut irises {
            gaze.bind_iris(part, &drivers);
        }
        irises
    }

    /// The vertical gap between the brow and the eye opening below it, per
    /// column both cover, in the roll-aligned frame: column centres and gaps.
    fn brow_room(&self, side: &str) -> Option<(Vec<f64>, Vec<f64>)> {
        let points = |tag: String| {
            let layer = self.stack.get(&tag)?;
            let points = layer.solid_points(SOLID).into_iter();
            Some(
                points
                    .map(|p| self.a.roll.to_aligned(p))
                    .collect::<Vec<_>>(),
            )
        };
        let brow = points(format!("eyebrow-{side}"))?;
        let eye = ["eye-aperture", "eyewhite"]
            .into_iter()
            .find_map(|tag| points(format!("{tag}-{side}")))?;
        let mut bottom: BTreeMap<i64, f64> = BTreeMap::new();
        for p in brow {
            let y = bottom.entry(p.x.floor() as i64).or_insert(p.y);
            *y = y.max(p.y);
        }
        let mut top: BTreeMap<i64, f64> = BTreeMap::new();
        for p in eye {
            let y = top.entry(p.x.floor() as i64).or_insert(p.y);
            *y = y.min(p.y);
        }
        let (xs, mut gaps): (Vec<f64>, Vec<f64>) = bottom
            .iter()
            .filter_map(|(&x, low)| Some((x as f64 + 0.5, (top.get(&x)? - low).max(0.0))))
            .unzip();
        // A tight spot should slow the neighbouring columns too. Limit
        // the slope in both directions without increasing any clearance.
        for i in 1..xs.len() {
            gaps[i] = gaps[i].min(gaps[i - 1] + 0.4 * (xs[i] - xs[i - 1]));
        }
        for i in (1..xs.len()).rev() {
            gaps[i - 1] = gaps[i - 1].min(gaps[i] + 0.4 * (xs[i] - xs[i - 1]));
        }
        (!xs.is_empty()).then_some((xs, gaps))
    }

    /// A share of the room between the iris and each eye corner, so an iris
    /// near one corner travels less toward it. Up and down are a share of
    /// the opening's height, since the lids cover the iris there.
    fn gaze_travel(&self, lids: &Lids<'_>) -> Travel {
        let height = lids.opening.h() * self.tuning.gaze_y;
        let room = self.a.eyes.get(lids.side).and_then(|eye| {
            let iris = eye.iris?;
            let [a, b] = eye.corners;
            Some(dvec2(iris.x0 - a.x.min(b.x), a.x.max(b.x) - iris.x1).max(DVec2::ZERO))
        });
        let room = room.unwrap_or(DVec2::ZERO) * self.tuning.gaze_x;
        Travel {
            low: dvec2(room.x, height),
            high: dvec2(room.y, height),
        }
    }

    fn eye_without_opening(&mut self, side: &str) -> Option<Group<'a>> {
        let members = self.take_where(Detail::Feature, |layer| {
            let kinds = ["irides-", "eye-", "eyelash", "eyelid-"];
            let own = layer.tag.strip_suffix(side);
            own.is_some_and(|t| t.ends_with('-')) && kinds.iter().any(|k| layer.tag.starts_with(k))
        });
        if members.is_empty() {
            return None;
        }
        tracing::warn!("eye {side} has no eyewhite: it follows the head but cannot blink or look");
        let name = format!("Eye {}", side.to_uppercase());
        Some(self.feature_group(Feature::Eye, name, (4, 3), nodes(members)))
    }

    fn brow(&mut self, side: &str) -> Option<Group<'a>> {
        let bounds = *self.a.brows.get(side)?;
        let axes = ["height", "inner_height"].map(|name| {
            let id = format!("brow_{}_{name}", long(side));
            Axis::new(&param(id, -1.0, 1.0, 0.0), ENDS)
        });
        let (t, ry) = (self.tuning, self.a.ry);
        let lift = ry * t.brow_lift * t.brow_scale;
        let inner = ry * t.brow_inner * t.brow_scale;
        let room = self.brow_room(side);
        let keep = t.brow_keep;
        let right = bounds.cx() > self.a.cx;
        let inward = if right { -1.0 } else { 1.0 };
        let pull = (0.35 * inner).clamp(0.0, 0.06 * bounds.w());
        let mut members = self.take_side(Detail::Feature, &["eyebrow"], side);
        for part in &mut members {
            let room = room.clone();
            part.deforms.push(self.aligned(axes.clone(), move |p, v| {
                let along = (p.x - bounds.x0) / bounds.w().max(1e-6);
                let weight = smoothstep(if right { 1.0 - along } else { along });
                let rise = v[0] * lift + v[1] * inner * weight;
                // A lowered brow eases toward, and never reaches, a floor that
                // keeps a share of its gap to the eye below.
                let rise = match &room {
                    Some((xs, gaps)) if rise < 0.0 => {
                        let drop = interp(p.x, xs, gaps) * (1.0 - keep);
                        -drop * (-rise / drop.max(1e-6)).tanh()
                    }
                    _ => rise,
                };
                let gather = inward * pull * weight * (-v[1]).max(0.0);
                dvec2(p.x + gather, p.y - rise)
            }));
        }
        let name = format!("Brow {}", side.to_uppercase());
        Some(self.feature_group(Feature::Brow, name, (3, 3), nodes(members)))
    }

    fn mouth(&mut self) -> Option<Group<'a>> {
        self.a.mouth?;
        let members = self.take_where(Detail::Feature, is_mouth);
        let children = match &self.rig.mouth {
            Some(mouth) => vec![mouth.rig(members).into()],
            None => nodes(members),
        };
        Some(self.feature_group(Feature::Mouth, "Mouth", (4, 3), children))
    }

    fn features(&mut self, skin: &mut [Node<'a>]) -> Result<Vec<Group<'a>>> {
        let mut out = Vec::new();
        for side in ["r", "l"] {
            out.extend(self.eye(side, skin)?);
        }
        for side in ["r", "l"] {
            out.extend(self.brow(side));
        }
        out.extend(self.mouth());
        if self.a.nose.is_some() {
            let nose = nodes(self.take(Detail::Skin, &["nose"]));
            out.push(self.feature_group(Feature::Nose, "Nose", (3, 4), nose));
        }
        let glasses = nodes(self.take(Detail::Feature, &["eyewear"]));
        if !glasses.is_empty() {
            out.push(self.feature_group(Feature::Eye, "Eyewear", (6, 3), glasses));
        }
        let faint = self.take_where(Detail::Feature, |layer| {
            FEATURE_TAGS.iter().any(|tag| layer.tag.starts_with(tag))
        });
        for part in faint {
            let kinds = [
                ("eyebrow", Feature::Brow),
                ("mouth", Feature::Mouth),
                ("nose", Feature::Nose),
            ];
            let kind = kinds.iter().find(|k| part.layer.tag.starts_with(k.0));
            let kind = kind.map_or(Feature::Eye, |k| k.1);
            let name = format!("Faint {}", part.layer.name);
            out.push(self.feature_group(kind, name, (3, 3), vec![part.into()]));
        }
        Ok(out)
    }

    fn ears(&mut self) -> Vec<Group<'a>> {
        let mut out = Vec::new();
        for (side, ear) in &self.a.ears {
            let members = self.take_side(Detail::Skin, &["ears", "earwear"], side);
            let name = format!("Ear {}", side.to_uppercase());
            let rig = self.rig;
            let turned = Deform::aligned(self.a.roll, turn_axes(), move |points, v| {
                let (yaw, pitch) = rig.angles(v);
                let frame = rig.turned_ear(ear, yaw, pitch);
                points.iter().map(|&p| frame.transform_point2(p)).collect()
            });
            out.push(Group::new(name, [turned], (3, 3), nodes(members)));
        }
        out
    }

    fn jaw_shadow(&mut self) -> Option<Group<'a>> {
        let layer = self.stack.get("face-shadow")?;
        if !layer.masks.iter().any(|name| name == "neck") || self.stack.get("neck").is_none() {
            return None;
        }
        let jaw = super::jaw_shadow::Jaw::measure(self.stack.get("face")?, self.a)?;
        let jaw = Arc::new(jaw);
        let rig = self.rig;
        let light = rig.cast;
        let cast_at = move |pitch| light.at(NECK_RESPONSE * pitch);
        let opening = rig.mouth.as_ref().map(|mouth| {
            let jaw = Arc::clone(&jaw);
            let distance = JAW_DROP * mouth.hole.height();
            self.aligned([Axis::new(&mouth::OPEN, UNIT)], move |p, v| {
                let caster = dvec2(p.x, jaw.height(p.x));
                dvec2(p.x, p.y + v[0] * rig.jaw_drop(caster, distance))
            })
        });
        let moved = Deform::aligned(self.a.roll, turn_axes(), move |points, v| {
            let (yaw, pitch) = rig.angles(v);
            if yaw == 0.0 && pitch == 0.0 {
                return points.to_vec();
            }
            let follow = |p| p + rig.shell(p, yaw, pitch);
            jaw.project(points, follow, cast_at(pitch).depth)
        });
        // In a straight neck column the projection is affine in height.
        // Keep enough columns to carry the tip of a sharply inked jaw.
        let [x, y, w, h] = layer.place;
        let (verts, uvs, tris) = super::parts::lattice(&Rect::new(x, y, x + w, y + h), 40, 6, &[]);
        self.claimed.insert(&layer.name);
        let mesh = PartMesh { verts, uvs, tris };
        // The first half of a nod down brings the copy over the chest in.
        let fade = |leaves: bool, enters: bool| {
            Fade::new([Axis::new(&HEAD_PITCH, PITCH_KEYS)], move |v| {
                let down = (-v[0] / PITCH_KEYS[3]).clamp(0.0, 1.0);
                let shown = match (leaves, enters) {
                    (true, _) => 1.0 - down,
                    (_, true) => down,
                    _ => 1.0,
                };
                shown * cast_at(rig.angles(&[0.0, v[0]]).1).opacity
            })
        };
        let chest = self.stack.get(super::jaw_shadow::CHEST).map(|copy| {
            self.claimed.insert(&copy.name);
            let mut part = Part::new(copy, mesh.clone());
            part.deforms.extend(opening.clone());
            part.fades.push(fade(false, true));
            part
        });
        let mut part = Part::new(layer, mesh);
        part.deforms.extend(opening);
        let yields = chest
            .as_ref()
            .is_some_and(|chest| chest.layer.masks.iter().any(|mask| mask == "neck"));
        if yields || cast_at(1.0).opacity < 0.999 || cast_at(-1.0).opacity < 0.999 {
            part.fades.push(fade(yields, false));
        }
        Some(Group::new(
            "Jaw Shadow",
            [moved],
            (40, 6),
            nodes(std::iter::once(part).chain(chest).collect()),
        ))
    }

    // Fit both sides of the skull in their shared rest frame. Fade the
    // compression to zero slope before reaching any of the facial features.
    fn fit_forehead(&self, part: &mut Part<'_>) {
        let Some(track) = &self.rig.track else { return };
        let a = self.a;
        for p in &mut part.mesh.verts {
            let q = a.roll.to_aligned(*p);
            let offset = track.forehead.offset(a, q) * self.tuning.head_track;
            if offset != DVec2::ZERO {
                *p = a.roll.to_canvas(q + offset);
            }
        }
    }

    fn face(&mut self) -> Group<'a> {
        let blushes = ["blush-l", "blush-r", "blush-deep-l", "blush-deep-r"];
        let mut blush = self.take(Detail::Skin, &blushes);
        for part in &mut blush {
            part.fades.push(blush_fade(part.layer));
        }
        let mut lines = self.take_where(Detail::Skin, |layer| layer.tag.starts_with(FACE_LINE));
        for part in &mut lines {
            if part.layer.tag.contains(FACE_COVER) {
                let right = part.layer.tag.ends_with('r');
                let end = if right { HEAD_YAW.max } else { HEAD_YAW.min };
                let turned = self.rig.angles(&[end, 0.0]).0.abs();
                part.fades
                    .push(cheek_fade(right, self.tuning.turn_degrees * turned));
            }
        }
        let mut members = self.take(Detail::Skin, &FACE_TAGS);
        members.append(&mut lines);
        members.append(&mut blush);
        for mut mask in self.take(Detail::Skin, &[FACE_OUT]) {
            // Clip just inside the stroke so the sclera cannot erase its ink.
            let rig = self.rig;
            mask.deforms
                .push(self.aligned([Axis::new(&HEAD_YAW, YAW_KEYS)], move |p, v| {
                    let (yaw, _) = rig.angles(&[v[0], 0.0]);
                    p + dvec2(rig.temple(p, yaw) / 3.0, 0.0)
                }));
            members.push(mask);
        }
        let carried = self.on_skin();
        for part in &mut members {
            self.fit_forehead(part);
            part.deforms.extend(carried.iter().cloned());
        }
        let scalp = self.rig.scalp();
        let turned = self.turned(move |_, p, yaw, pitch| scalp(p, yaw, pitch));
        // Fine enough that the jaw's line bends as smoothly as the field
        // moving it.
        Group::new("Face", [turned], (48, 48), nodes(members))
    }

    fn on_skin(&self) -> Vec<Deform<'a>> {
        let rig = self.rig;
        let mut out = Vec::new();
        if let Some(mouth) = &rig.mouth {
            let drop = JAW_DROP * mouth.hole.height();
            out.push(self.aligned([Axis::new(&mouth::OPEN, UNIT)], move |p, v| {
                dvec2(p.x, p.y + v[0] * rig.jaw_drop(p, drop))
            }));
            let axes = [
                Axis::new(&mouth::FORM, ENDS),
                Axis::new(&mouth::OPEN, [0.0, 0.5, 1.0]),
            ];
            out.push(self.aligned(axes, move |p, v| {
                let lift = rig.cheek_lift(p, -1.0) + rig.cheek_lift(p, 1.0);
                p + v[0].max(0.0) * mouth_expression_strength(v[1]) * lift
            }));
        }
        for &side in self.a.eyes.keys() {
            let sign = if side == "l" { 1.0 } else { -1.0 };
            let axis = [Axis::new(&cheek_raise(side), UNIT)];
            out.push(self.aligned(axis, move |p, v| {
                let a = &rig.anchors;
                let own = smoothstep(sign * (p.x - a.cx) / (0.3 * a.rx));
                p + v[0] * own * rig.cheek_lift(p, sign)
            }));
        }
        out
    }

    fn hair_groups(&mut self) -> Vec<Node<'a>> {
        let layers: Vec<_> = self
            .stack
            .layers
            .iter()
            .filter_map(|layer| {
                let piece = HairPiece::of(layer)?;
                self.claimed.insert(&layer.name).then_some((piece, layer))
            })
            .collect();
        let height = self.a.face.h();
        let meshes = par::map(&layers, |(_, layer)| {
            Self::part_mesh(layer, Detail::Hair, height)
        });
        let mut pieces = BTreeMap::<HairPiece, Vec<_>>::new();
        for ((piece, layer), mesh) in layers.into_iter().zip(meshes) {
            pieces
                .entry(piece)
                .or_default()
                .push(Part::new(layer, mesh));
        }
        HairPiece::ALL
            .into_iter()
            .filter_map(|piece| Some(self.hair(piece, pieces.remove(&piece)?).into()))
            .collect()
    }

    fn hair(&self, piece: HairPiece, members: Vec<Part<'a>>) -> Group<'a> {
        let front = piece.front();
        let name = piece.label();
        let cells = if front { (32, 36) } else { (24, 36) };
        let layers = members.iter().map(|part| part.layer);
        let hanging: Vec<&Layer> = layers.filter(|l| !l.tag.contains("shadow")).collect();
        let (rig, a) = (self.rig, self.a);
        let paint = coverage(&hanging);
        let gap = if piece == HairPiece::Front {
            cheek_locks(&paint, a)
        } else {
            None
        };
        let held =
            move |p: DVec2| gap.map_or(0.0, |(from, to)| smoothstep((p.y - from) / (to - from)));
        let follow = self.hair_follow(piece, held);
        let guided = hanging.iter().any(|l| rig.hair_depth.contains_key(&l.name));
        let (mut children, mut turns) = if guided {
            // Members can share a spring chain, but two overlapping pieces
            // may sit at different depths at the same canvas coordinate.
            let (mut under, members): (Vec<_>, Vec<_>) = members
                .into_iter()
                .partition(|member| member.layer.continued().is_some());
            let by_depth = |member: Part<'a>| {
                let own = |part: &mut Part<'_>| part.layer.continued() == Some(&member.layer.name);
                let below = under.extract_if(.., own).collect();
                self.by_depth(member, below, follow.clone(), cells).into()
            };
            (members.into_iter().map(by_depth).collect(), Vec::new())
        } else {
            (nodes(members), vec![follow])
        };
        if hanging.is_empty() {
            return Group::new(format!("{name} Follow"), turns, cells, children);
        }
        // A cheek lock has no painted connection to the fringe. A spring
        // running down from the crown swings it off the jaw in motion, and
        // hair that was cut along the jaw swings over it.
        let mut cut = rig.cut_hair();
        cut.retain(|(own, _)| *own == piece);
        let free = |deform: Deform<'a>| {
            let cut = cut.clone();
            Deform::new(deform.axes, move |points, v| {
                let mut moved = (deform.field)(points, v);
                for (q, &p) in moved.iter_mut().zip(points) {
                    let down = (a.roll.to_aligned(p).y - a.eye_y) / a.ry;
                    let caught = cut.iter().map(|(_, cut)| cut.still(p));
                    let caught = caught.fold(0.0, f64::max);
                    let free = smoothstep((down + 0.52) / 0.30) * (1.0 - held(p)) * (1.0 - caught);
                    *q = p.lerp(*q, free);
                }
                moved
            })
        };
        let (sensor, lift) = self.lift(piece);
        let lift = free(lift);
        if let Some(strands) = self.strands(piece, &hanging, paint) {
            let cells = (cells.0.max(strands.cells.0), cells.1.max(strands.cells.1));
            let name = format!("{name} Strands");
            let turns = strands.turns.into_iter().map(free).collect::<Vec<_>>();
            children = vec![Group::new(name, turns, cells, children).into()];
            children.extend(strands.sensors.into_iter().map(Node::from));
        }
        children.push(sensor.into());
        let name = format!("{name} Follow");
        turns.push(lift);
        Group::new(name, turns, cells, children)
    }

    /// How a sheet of hair turns with the head. `held` hair rides the skin.
    fn hair_follow(
        &self,
        piece: HairPiece,
        held: impl Fn(DVec2) -> f64 + Send + Sync + 'a,
    ) -> Deform<'a> {
        let front = piece.front();
        let (rig, a) = (self.rig, self.a);
        Deform::aligned(a.roll, turn_axes(), move |points, v| {
            let (yaw, pitch) = rig.angles(v);
            let dome = rig.hair_surface(yaw, pitch);
            let scalp = rig.scalp();
            let far = a
                .ears
                .values()
                .find(|ear| piece == HairPiece::Back && (ear.cx() - a.axis) * yaw > 0.0)
                .map(|ear| (ear, rig.turned_ear(ear, yaw, pitch)));
            // Front hair that hangs behind an ear was cut along it. Nothing
            // is painted where the two would part, so it stays with the ear.
            let cut: Vec<_> = rig.cut_hair().into_iter().map(|(_, cut)| cut).collect();
            let ears: Vec<_> = if piece == HairPiece::Back && !cut.is_empty() {
                let ears = a.ears.values();
                ears.map(|ear| (ear, rig.turned_ear(ear, yaw, pitch)))
                    .collect()
            } else {
                Vec::new()
            };
            let away = |ear: &Rect, p: DVec2| {
                let out = p - p.clamp(dvec2(ear.x0, ear.y0), dvec2(ear.x1, ear.y1));
                (out / dvec2(a.rx, a.ry)).length()
            };
            // Behind the temples the rear sheet peels away from the common
            // crown and descends behind the ears.
            let rear = (!front).then(|| fields::hair_at(a, points, yaw, pitch, false, &rig.tuning));
            par::range(points.len(), |i| {
                let p = points[i];
                let side = (p.x - a.axis).abs() / a.rx;
                let mut hair = dome(p);
                if let Some(rear) = &rear {
                    let height = (a.eye_y - a.crown_y).max(1.);
                    let behind = smoothstep((p.y - a.crown_y) / height - 0.25);
                    hair = hair.lerp(rear[i], behind);
                }
                hair += rig.correction(Follow::Hair, p, yaw, pitch);
                if piece != HairPiece::Back {
                    // The temple of a turning head draws back, and what lies
                    // on it comes along.
                    hair.x += rig.temple(p, yaw) * smoothstep((1.5 - side) / 0.5);
                    let pin = held(a.roll.to_canvas(p));
                    return if pin > 0.0 {
                        p + hair.lerp(rig.shell(p, yaw, pitch), pin)
                    } else {
                        p + hair
                    };
                }
                // A cropped lock behind the ear rides the cheek at its root.
                // Keep some horizontal parallax as the nape comes into view.
                let across = smoothstep((side - 0.3) / 0.4) * smoothstep((1.55 - side) / 0.45);
                let down = smoothstep((p.y - a.eye_y) / a.ry + 0.7)
                    * smoothstep((a.chin_y - p.y) / a.ry + 0.4);
                let moved = if across == 0.0 || down == 0.0 {
                    p + hair
                } else {
                    let root = rig.shell(p, yaw, pitch);
                    p + hair + (root - hair) * dvec2(0.35, 0.8) * across * down
                };
                // A cutout in the rear hair must recede behind the same ear.
                // Spread the ear's retreat across the hidden cheek.
                // A narrow transition inverts the rear mesh on a nod.
                let mut moved = far.as_ref().map_or(moved, |(ear, frame)| {
                    let hold = smoothstep(1.0 - away(ear, p) / 0.75);
                    moved.lerp(frame.transform_point2(p), hold)
                });
                for (ear, frame) in &ears {
                    let hold = smoothstep(1.0 - away(ear, p) / 0.4);
                    if hold > 0.0 {
                        let p = a.roll.to_canvas(p);
                        let share = cut.iter().map(|cut| cut.at(p)).fold(0.0, f64::max);
                        moved = moved.lerp(frame.transform_point2(points[i]), hold * share);
                    }
                }
                let hold = cut.iter().map(|cut| cut.hold(a, a.roll.to_canvas(p)));
                let hold = hold.fold(0.0, f64::max);
                if hold > 0.0 {
                    moved = moved.lerp(p + scalp(p, yaw, pitch), hold);
                }
                // Hair lying on the body stays there.
                let lying = rig
                    .hair_rest
                    .map_or(0.0, |rest| smoothstep((p.y - rest) / (0.5 * a.face.h())));
                moved.lerp(p, lying)
            })
        })
    }

    /// Turns one layer and what carries it on `below` by its depth map, and
    /// by `follow` where the map leaves it open.
    fn by_depth(
        &self,
        member: Part<'a>,
        below: Vec<Part<'a>>,
        follow: Deform<'a>,
        cells: (usize, usize),
    ) -> Group<'a> {
        let (rig, a) = (self.rig, self.a);
        let layer = member.layer;
        let mut turn = follow.clone();
        let mut resolution = cells;
        if let Some(map) = rig.hair_depth.get(&layer.name) {
            let step = |length: f64| {
                (length / a.rx * super::hair_depth::Guide::CELLS_PER_RADIUS)
                    .ceil()
                    .clamp(12., 144.) as usize
            };
            resolution = (step(layer.place[2]), step(layer.place[3]));
            let rear = self.hair_follow(HairPiece::Back, |_| 0.0);
            turn = Deform::new(turn_axes(), move |points, v| {
                let (yaw, pitch) = rig.angles(v);
                let pole = dvec2(a.axis, a.eye_y);
                let shift = rig.hair_surface(yaw, pitch)(pole);
                let front = a.roll.to_canvas(pole + shift) - a.roll.to_canvas(pole);
                let open = (follow.field)(points, v);
                let hanging = || (rear.field)(points, v);
                map.project(points, open, hanging, front, resolution.0)
            });
        }
        Group::new(
            format!("{} Depth", layer.name),
            [turn],
            resolution,
            nodes(below.into_iter().chain([member]).collect()),
        )
    }

    fn strands(
        &self,
        piece: HairPiece,
        hanging: &[&Layer],
        paint: Vec<DVec2>,
    ) -> Option<Strands<'a>> {
        let front = piece.front();
        let name = piece.label();
        let a = self.a;
        let roll = a.roll;
        let top = a.face.y0 - LIFT_SENSOR * a.rx;
        let step = 0.5 * a.rx;
        let paint: Vec<DVec2> = paint.into_iter().map(|p| roll.to_aligned(p)).collect();
        let strands = sheet::layout(&paint, top, step, a.chin_y, self.rig.hair_unit, front);
        let bounds = Rect::union_all(hanging.iter().map(|layer| layer.bbox(SOLID)))?;
        if strands.is_empty() {
            return None;
        }
        let blend = Arc::new(Blend::new(&paint, &strands, step));
        let shares = blend.weights(&paint);
        let key = piece.key();
        let (mut sensors, mut turns) = (Vec::new(), Vec::new());
        for (k, strand) in strands.iter().enumerate() {
            let mut bends = Vec::new();
            for (j, limit) in strand::limits(strand.links(), front, sheet::LIMIT)
                .into_iter()
                .enumerate()
            {
                let limit = limit / 180.0;
                let reach = sheet::reach(&paint, &shares, &strands, k, j);
                let id = format!("{key}_strand_{}_bend_{}", k + 1, j + 1);
                let bend = param(id, -limit, limit, 0.0);
                let (share, own) = (Arc::clone(&blend), strand.clone());
                let axis = [Axis::new(&bend, sheet::keys(limit, reach))];
                turns.push(Deform::aligned(roll, axis, move |points, v| {
                    let weights = share.weights(points);
                    let turn = |(i, &p): (usize, &DVec2)| {
                        p + weights[(i, k)] * sheet::turn(p, &own, j, PI * v[0])
                    };
                    points.iter().enumerate().map(turn).collect()
                }));
                turns.push(self.depth_bend(&strand.joints, j, &bend, &blend, k));
                bends.push(bend);
            }
            sensors.push(Sensor {
                name: format!("{name} Strand {}", k + 1),
                joints: strand.joints.iter().map(|&p| roll.to_canvas(p)).collect(),
                bends,
                layer: piece,
                reach: 0.0,
                lift: false,
            });
        }
        let gaps = strands.windows(2).map(|pair| pair[1].x - pair[0].x);
        let gap = gaps.reduce(f64::min).unwrap_or_else(|| bounds.w());
        let links = strands.iter().flat_map(|strand| strand.joints.windows(2));
        let shortest = links.map(|pair| pair[1].y - pair[0].y);
        let link = shortest.fold(f64::INFINITY, f64::min).max(step / 2.0);
        let count = |length: f64, unit: f64| (STRAND_CELLS * length / unit).ceil() as usize;
        Some(Strands {
            sensors,
            turns,
            cells: (count(bounds.w(), gap), count(bounds.h(), link)),
        })
    }

    fn depth_bend(
        &self,
        joints: &[DVec2],
        link: usize,
        bend: &Param,
        blend: &Arc<Blend>,
        strand: usize,
    ) -> Deform<'a> {
        let depth = motion_response::depth_param(bend, joints.len() - 1);
        let mut arc = vec![0.0];
        for pair in joints.windows(2) {
            arc.push(arc[arc.len() - 1] + pair[0].distance(pair[1]));
        }
        let length = joints[link].distance(joints[link + 1]);
        let direction = (joints[link + 1] - joints[link]) / length;
        let (start, end) = (arc[link], arc[arc.len() - 1]);
        let centre = dvec2(self.a.axis, self.a.eye_y);
        let distance = (5.0 * self.a.rx).max(2.0 * end);
        let rows: Vec<f64> = joints.iter().map(|p| p.y).collect();
        let axis = [Axis::new(&depth, [depth.min, 0.0, depth.max])];
        let blend = Arc::clone(blend);
        Deform::aligned(self.a.roll, axis, move |points, v| {
            let (sin, cos) = (PI * v[0]).sin_cos();
            let weights = blend.weights(points);
            let project = |(i, &p): (usize, &DVec2)| {
                let arm = (interp(p.y, &rows, &arc) - start).clamp(0.0, end - start);
                let arm = arm * smoothstep(arm / (0.5 * length));
                let z = arm * sin;
                let shorten = arm * (cos - 1.0) * direction;
                let shift = shorten + (p + shorten - centre) * (z / (distance - z));
                p + weights[(i, strand)] * shift
            };
            points.iter().enumerate().map(project).collect()
        })
    }

    fn lift(&self, layer: HairPiece) -> (Sensor, Deform<'a>) {
        let (rx, top) = (self.a.rx, self.a.face.y0 - LIFT_SENSOR * self.a.rx);
        let root = self.a.roll.to_canvas(dvec2(self.a.axis, top));
        let limit = strand::LIFT_LIMIT;
        let param = param(format!("{}_lift", layer.key()), -limit, limit, 0.0);
        let shape = if layer.front() {
            Lift {
                run: 1.36,
                height: 0.094,
                slope: 0.018,
            }
        } else {
            Lift {
                run: 1.56,
                height: 0.0,
                slope: 0.016,
            }
        };
        let deform = self.aligned([Axis::new(&param, [-limit, 0.0, limit])], move |p, v| {
            let (d, run) = (p.y - top, shape.run * rx);
            let amount = shape.height * rx * smoothstep(d / run) + shape.slope * (d - run).max(0.0);
            dvec2(p.x, p.y - amount * v[0] / limit)
        });
        let sensor = Sensor {
            name: format!("{} Lift", layer.label()),
            joints: vec![root, root + dvec2(LIFT_SENSOR_LENGTH, 0.0)],
            bends: vec![param],
            layer,
            reach: 1.0,
            lift: true,
        };
        (sensor, deform)
    }

    fn headback(&mut self) -> Option<Group<'a>> {
        let mut part = self.part(self.stack.get(HEADBACK)?, Detail::Skin);
        self.fit_forehead(&mut part);
        let turned = self.tracked(Follow::Ball, fields::ball);
        Some(Group::new(
            "Head Side",
            [turned],
            (24, 24),
            vec![part.into()],
        ))
    }

    fn head(&mut self) -> Result<Group<'a>> {
        let mut children: Vec<Node<'a>> = Vec::new();
        children.extend(self.headback().map(Node::from));
        children.extend(self.hair_groups());
        children.extend(self.jaw_shadow().map(Node::from));
        let mut face = self.face();
        let features = self.features(&mut face.children)?;
        children.push(face.into());
        children.extend(self.ears().into_iter().map(Node::from));
        children.extend(features.into_iter().map(Node::from));
        let headwear = self.take(Detail::Hair, &["headwear"]);
        if !headwear.is_empty() {
            let turned = self.turned(|rig, p, yaw, pitch| {
                let (a, t) = (&rig.anchors, &rig.tuning);
                let hair = fields::hair(a, p, yaw, pitch, true, t);
                hair + (fields::face(a, p, yaw, pitch, t) - hair) * t.headwear_follow
            });
            let mapped = |part: &Part| self.rig.hair_depth.contains_key(&part.layer.name);
            let group = if headwear.iter().any(mapped) {
                let by_depth = |part| self.by_depth(part, vec![], turned.clone(), (8, 10)).into();
                let layers = headwear.into_iter().map(by_depth).collect();
                Group::new("Headwear", Vec::new(), (8, 10), layers)
            } else {
                Group::new("Headwear", [turned], (8, 10), nodes(headwear))
            };
            children.push(group.into());
        }
        let placed = self.turned(|rig, p, yaw, pitch| {
            fields::head_placement(&rig.anchors, p, yaw, pitch, &rig.tuning)
                + rig.seat(p, yaw, pitch)
        });
        let (a, tuning, chin) = (self.a, self.tuning, self.rig.chin());
        let mut head = Group::new("Head", [placed], (4, 5), children);
        if self.rig.track.is_none() {
            head.guide_rows.push(chin.y);
        }
        let pivot = self
            .rig
            .neck_bend()
            .map_or(chin, |(top, root)| dvec2(chin.x, f64::midpoint(top, root)));
        let rests = super::hair_backing::rests_on_body(self.stack, a);
        let reach = if rests { 0.6 } else { 1.3 } * a.face.h();
        let hold = tuning.hair_roll_hold / 100.0;
        let tilted = Deform::each([Axis::new(&HEAD_ROLL, ROLL_KEYS)], move |p, v| {
            let degrees = v[0] / 30.0 * tuning.roll_degrees;
            fields::head_roll(p, pivot, chin.y, reach, degrees, hold)
        });
        // No mesh cell above the jaw should interpolate the hanging
        // hair's resistance to rotation into the face.
        Ok(Group {
            guide_rows: vec![chin.y],
            ..Group::new("Head Roll", [tilted], (6, 10), vec![head.into()])
        })
    }

    /// Give each sleeve and the torso a shared vertex at every stitch of the seam.
    fn welds(&self, parts: &mut [Part<'a>]) -> Vec<Weld> {
        let Some(torso) = parts.iter().position(|part| part.layer.name == "torso") else {
            return Vec::new();
        };
        let mut welds = Vec::new();
        for (side, arm) in &self.rig.body.arms {
            let Some(seam) = &arm.seam else {
                continue;
            };
            let piece = format!("upper-arm-{side}");
            let [front, reach] = arm_front::copies(&piece);
            for name in [piece, front, reach] {
                let Some(sleeve) = parts.iter().position(|part| part.layer.name == name) else {
                    continue;
                };
                let mut pairs = Vec::new();
                for &stitch in &seam.stitches {
                    if let Some(held) = parts[torso].mesh.insert(stitch)
                        && let Some(follows) = parts[sleeve].mesh.insert(stitch)
                    {
                        pairs.push([held, follows]);
                    }
                }
                if !pairs.is_empty() {
                    welds.push(Weld {
                        parts: ["torso".to_owned(), name],
                        pairs,
                    });
                }
            }
        }
        welds
    }

    fn body(mut self) -> Result<(Group<'a>, Vec<Weld>)> {
        let head = self.head()?;
        let mut rest = self.take_where(Detail::Body, |_| true);
        share_meshes(&mut rest);
        for (name, side) in &self.rig.arms.recast {
            if let Some(part) = rest.iter_mut().find(|part| part.layer.name == *name) {
                part.fades.push(limbs::tucked(side));
            }
        }
        let welds = self.welds(&mut rest);
        let mut torso = limbs::legs(&mut rest, self.stack);
        let neck_roll = self.rig.neck_roll();
        let neck_follow = self.rig.neck_follow();
        let motion = &self.rig.body;
        let mut arms = BTreeMap::new();
        for side in SIDES {
            if let Some(arm) = motion.arms.get(side) {
                let seam = arm.seam.as_ref();
                arms.insert(side, limbs::arm(&mut rest, self.stack, side, seam));
            }
        }
        for mut part in rest {
            if part.layer.tag == "neck" {
                super::neck::apply_head_motion(
                    &mut part,
                    self.stack.get("face"),
                    self.rig.chin(),
                    self.a.face.h(),
                    self.rig.track.is_some(),
                    [neck_roll.clone(), neck_follow.clone()],
                );
            }
            let side = part.layer.arm_side();
            match side.filter(|side| motion.arms.contains_key(side)) {
                Some(side) => arms.entry(side).or_default().push(part.into()),
                None => torso.push(part.into()),
            }
        }
        let mut groups = vec![
            self.carried("Torso", Role::Torso, torso),
            self.carried("Head Carriage", Role::Head, vec![head.into()]),
        ];
        for (side, name) in [("l", "Left Arm"), ("r", "Right Arm")] {
            let arm = motion.arms.get(side).zip(arms.remove(side));
            groups.push(arm.and_then(|(arm, parts)| self.carried(name, Role::Arm(arm), parts)));
        }
        let moved = Deform::each([Axis::new(&BODY_MOVE_X, MOVE_KEYS)], |p, v| {
            p + motion.translation(v[0] / 10.0)
        });
        let groups = groups.into_iter().flatten().map(Node::from);
        Ok((Group::new("Body", [moved], (2, 2), groups.collect()), welds))
    }

    fn carried(
        &self,
        name: &str,
        role: Role<'a>,
        mut children: Vec<Node<'a>>,
    ) -> Option<Group<'a>> {
        if children.is_empty() {
            return None;
        }
        let (motion, tuning) = (&self.rig.body, self.tuning);
        let (cells, rows, rib) = match role {
            Role::Head => {
                let rows = motion.hanging_rows();
                ((8, 10), rows.clone(), rows)
            }
            Role::Torso | Role::Arm(_) => {
                let rows = motion.guide_rows().to_vec();
                ((16, 36), rows.clone(), rows)
            }
        };
        let waist = self.a.waist_y;
        let mut below = false;
        // Long hair reaching the waist shares its parent grids with the
        // face. Keep the upper guide so that moving the waist down to the
        // hem does not coarsen interpolation across the jaw.
        if matches!(role, Role::Head)
            && let Some(row) = frame::chest_guide(self.stack, self.a)
        {
            for child in &mut children {
                split_at_height(child, row);
            }
        }
        for child in &mut children {
            below |= split_at_height(child, waist);
        }
        let mut breathing_rows = rib;
        breathing_rows.extend(below.then_some(waist));
        let axes = [halves(&BODY_YAW), Axis::new(&BODY_MOVE_Y, UNIT)];
        let turned = Deform::new(axes, move |points, v| {
            let yaw = v[0] / 30.0 * tuning.body_turn_degrees;
            motion.breathing(&motion.turn(points, yaw, role), v[1], role)
        });
        let turned = Group {
            guide_rows: breathing_rows,
            ..Group::new(format!("{name} Yaw Breath"), [turned], cells, children)
        };
        let axes = [
            Axis::new(&BODY_ROLL, [-10.0, -5.0, 0.0, 5.0, 10.0]),
            halves(&BODY_PITCH),
        ];
        let leaned = Deform::new(axes, move |points, v| {
            let roll = v[0] / 10.0 * tuning.body_roll_degrees;
            let [rolled, pitched] = [(roll, 0.0), (0.0, v[1])].map(|(roll, pitch)| Lean {
                yaw: 0.0,
                pitch,
                roll,
            });
            motion.posed(&motion.posed(points, rolled, role), pitched, role)
        });
        let leaned = Group {
            guide_rows: rows.clone(),
            ..Group::new(
                format!("{name} Roll Pitch"),
                [leaned],
                cells,
                vec![turned.into()],
            )
        };
        if role != Role::Torso {
            return Some(leaned);
        }
        let planted = Deform::each([Axis::new(&BODY_MOVE_X, MOVE_KEYS)], |p, v| {
            motion.ground_correction(p, v[0] / 10.0)
        });
        Some(Group {
            guide_rows: rows,
            ..Group::new("Planted Feet", [planted], cells, vec![leaned.into()])
        })
    }
}

struct Strands<'a> {
    sensors: Vec<Sensor>,
    turns: Vec<Deform<'a>>,
    cells: (usize, usize),
}

/// Give each split arm piece's copies the piece's own mesh, so the three
/// deform as one.
fn share_meshes(parts: &mut [Part<'_>]) {
    for (_, piece) in limbs::arm_pieces() {
        let Some(at) = parts.iter().position(|part| part.layer.name == piece) else {
            continue;
        };
        let mesh = parts[at].mesh.clone();
        for copy in arm_front::copies(&piece) {
            if let Some(part) = parts.iter_mut().find(|part| part.layer.name == copy) {
                part.mesh = mesh.clone();
            }
        }
    }
}

fn nodes(parts: Vec<Part<'_>>) -> Vec<Node<'_>> {
    parts.into_iter().map(Node::from).collect()
}

fn split_at_height(node: &mut Node<'_>, height: f64) -> bool {
    match node {
        Node::Sensor(_) => false,
        Node::Part(part) => {
            let shown = Some(part.layer).filter(|layer| layer.opacity != 0.0);
            let bounds = shown.and_then(|layer| layer.bbox(COVER));
            let below = bounds.is_some_and(|bounds| bounds.y1 > height);
            if below {
                part.mesh = split_at_row(&part.mesh, height);
            }
            below
        }
        Node::Group(group) => {
            let mut below = false;
            for child in &mut group.children {
                below |= split_at_height(child, height);
            }
            group.guide_rows.extend(below.then_some(height));
            below
        }
    }
}

// Some front hair sheets include isolated sideburns under the ears.
// Look for a clear gap across the entire sheet in the row-major coverage.
fn cheek_locks(paint: &[DVec2], a: &Anchors) -> Option<(f64, f64)> {
    let end = paint
        .windows(2)
        .rposition(|row| row[1].y - row[0].y > (0.06 * a.ry).max(1.0))?;
    let on_cheek = |&p: &DVec2| {
        let p = a.roll.to_aligned(p);
        let side = (p.x - a.axis).abs() / a.rx;
        (a.eye_y..a.chin_y).contains(&p.y) && (0.4..1.2).contains(&side)
    };
    paint[end + 1..]
        .iter()
        .all(on_cheek)
        .then(|| (paint[end].y, paint[end + 1].y))
}

fn coverage(layers: &[&Layer]) -> Vec<DVec2> {
    let grids = layers.iter().map(|layer| strand::outline_alpha(layer));
    let grids: Vec<_> = grids
        .map(|(alpha, origin)| {
            let end = origin + dvec2(alpha.w() as f64, alpha.h() as f64);
            (alpha, Rect::new(origin.x, origin.y, end.x, end.y))
        })
        .collect();
    let Some(frame) = Rect::union_all(grids.iter().map(|(_, bounds)| Some(*bounds))) else {
        return Vec::new();
    };
    let mut covered = Mask::new(frame.h() as usize, frame.w() as usize, false);
    for (alpha, bounds) in &grids {
        let top = (bounds.y0 - frame.y0) as usize;
        let left = (bounds.x0 - frame.x0) as usize;
        for (y, x, &alpha) in alpha.cells() {
            covered[(top + y, left + x)] |= alpha >= 0.5;
        }
    }
    let corner = dvec2(frame.x0, frame.y0);
    let points = covered.points().into_iter();
    points
        .map(|(y, x)| dvec2(x as f64, y as f64) + 0.5 + corner)
        .collect()
}

fn masks(model: &mut Model, stack: &Stack) -> Result<()> {
    let mut index: BTreeMap<&str, usize> = BTreeMap::new();
    let names: Vec<String> = model.nodes.iter().map(|node| node.name.clone()).collect();
    for (i, name) in names.iter().enumerate() {
        if matches!(model.nodes[i].kind, NodeKind::Part(_)) {
            index.insert(name, i);
        }
    }
    for layer in &stack.layers {
        let mut sources: Vec<&str> = layer.masks.iter().map(String::as_str).collect();
        if sources.is_empty()
            && let Some((kind, side)) = layer.tag.rsplit_once('-')
            && matches!(kind, "irides" | "eye-gloss")
            && SIDES.contains(&side)
        {
            let opening = ["eye-aperture", "eyewhite"]
                .iter()
                .find_map(|kind| stack.get(&format!("{kind}-{side}")));
            sources.extend(opening.map(|opening| &*opening.name));
        }
        let mut found = Vec::with_capacity(sources.len() + 1);
        for source in sources {
            match index.get(source) {
                Some(&i) if source != layer.name => found.push((i, MaskMode::Mask)),
                _ => {
                    let name = &layer.name;
                    let message = format!("invalid mask source for {name}: {source}");
                    return Err(RigError::Rig(message));
                }
            }
        }
        // The painted face itself occludes an ear stacked behind it. A
        // second, hard stencil there cuts a staircase across the soft joint.
        if matches!(layer.tag.as_str(), "ears-l" | "ears-r")
            && stack.get("face").is_some_and(|face| layer.rank > face.rank)
            && found.is_empty()
            && let Some(&outside) = index.get(FACE_OUT)
        {
            found.push((outside, MaskMode::Mask));
        }
        if let Some(&outside) = index.get(FACE_OUT)
            && FEATURES
                .iter()
                .any(|feature| layer.tag.starts_with(feature))
            && layer.opacity > 0.0
        {
            found.push((outside, MaskMode::DodgeMask));
        }
        let node = index.get(&*layer.name).map(|&i| &mut model.nodes[i].kind);
        let Some(NodeKind::Part(part)) = node else {
            let message = format!("{} has no place in the rig", layer.name);
            return Err(RigError::Rig(message));
        };
        part.masks = found;
    }
    Ok(())
}

fn build_meshes(rig: &Rig) -> Result<Model> {
    let stack = &rig.stack;
    let builder = Builder {
        rig,
        a: &rig.anchors,
        tuning: &rig.tuning,
        stack,
        claimed: BTreeSet::new(),
    };
    let (body, welds) = builder.body()?;
    let mut model = flatten(&body, stack)?;
    model.welds = welds;
    compact::compact_parts(&mut model, stack);
    if model.sensors.iter().any(|(_, sensor)| !sensor.lift) {
        model.params.push(motion_response::ROOT_Z);
    }
    masks(&mut model, stack)?;
    Ok(model)
}

pub fn document(rig: &Rig) -> Result<ClmFile> {
    let stack = &rig.stack;
    let (model, textures) = par::join(
        || {
            let mut timing = crate::Timings::start();
            let model = build_meshes(rig);
            timing.stage("mesh and binding construction");
            model
        },
        || {
            let mut timing = crate::Timings::start();
            let textures = par::map(&stack.layers, |layer| compact::png(&layer.image));
            timing.stage("texture compression");
            textures
        },
    );
    let mut timing = crate::Timings::start();
    let mut model = model?;
    let mut textures = textures.into_iter().collect::<Result<Vec<_>>>()?;
    if let Some(fit) = &rig.body.pitch_fit {
        fit.shade(&mut model, stack, &mut textures)?;
    }
    let mut doc = model.structure()?;
    motion_response::install(&mut doc, &model, stack, rig.figure.h() / HEIGHT_M)?;
    let file = clm::file(doc, textures)?;
    timing.stage("model encoding");
    Ok(file)
}

#[cfg(test)]
mod tests {
    use catchlight_core::formats::clm::ClmNodeKind;
    use catchlight_core::{Model as Loaded, NodeId, ParamId, Puppet};

    use super::*;
    use crate::grid::{Grid, Rgba8};
    use crate::layers::Place;
    use crate::rig::expression_guides::ClosedEye;
    use crate::rig::frame::tests::portrait;

    #[test]
    fn the_inner_cheek_stroke_releases_before_the_first_half_turn() {
        for right in [true, false] {
            let sign = if right { 1.0 } else { -1.0 };
            let fade = cheek_fade(right, 21.6);
            let keys = &fade.axes[0].keys;
            let release = keys[3];
            assert!(0.0 < release && release < 15.0);
            let at = |yaw| (fade.value)(&[sign * yaw]);
            assert_eq!([at(-30.0), at(0.0), at(30.0)], [1.0, 1.0, 0.0]);
            assert!((at(0.5 * release) - 0.5).abs() < 1e-9);
            assert!(at(release) < 1e-9);
            assert_eq!((cheek_fade(right, 0.0).value)(&[sign * 30.0]), 1.0);
        }
    }

    #[test]
    fn fitted_playback_uses_the_default_angles_and_respects_explicit_tuning() {
        let custom = |key, value| Override::of(key, value).unwrap();
        let fit = [
            custom("turn_degrees", 40.0),
            custom("nod_degrees", 25.0),
            custom("nod_down", 1.6),
        ];
        let mut rig = Rig::tuned(&character(), None, &fit).unwrap();
        rig.limit_fitted_travel(&[]);
        let scale = rig.travel;
        assert!((40.0 * scale.x - 21.6).abs() < 1e-8);
        let angle = |p: f64| 25.0 * (1.3 * p - 0.3 * p * p);
        assert!((angle(-scale.y) + 9.0).abs() < 1e-8);
        assert!(angle(scale.y) < 9.0);
        let mut rig = Rig::tuned(&character(), None, &fit).unwrap();
        rig.limit_fitted_travel(&[custom("turn_degrees", 40.0)]);
        assert_eq!(rig.travel, dvec2(1.0, scale.y));
        let mut rig = Rig::tuned(&character(), None, &fit).unwrap();
        rig.limit_fitted_travel(&[custom("nod_degrees", 25.0)]);
        assert_eq!(rig.travel, dvec2(scale.x, 1.0));
    }

    #[test]
    fn a_set_share_is_the_playback_whatever_else_is_set() {
        let custom = |key, value| Override::of(key, value).unwrap();
        let travel = |tuning: &[Override], given: &[Override]| {
            let mut rig = Rig::tuned(&character(), None, tuning).unwrap();
            rig.limit_fitted_travel(given);
            rig.travel
        };
        let fit = [
            custom("turn_degrees", 40.0),
            custom("nod_degrees", 25.0),
            custom("nod_down", 1.6),
        ];
        let capped = travel(&fit, &[]);
        let turn = custom("turn_share", 0.6);
        let shares = [turn, custom("nod_share", 0.7)];
        let fitted = |given: &[Override]| [&fit[..], given].concat();
        assert_eq!(travel(&fitted(&[turn]), &[turn]), dvec2(0.6, capped.y));
        assert_eq!(travel(&fitted(&shares), &fitted(&shares)), dvec2(0.6, 0.7));
        let unfitted = Rig::tuned(&character(), None, &shares).unwrap();
        assert_eq!(unfitted.travel, dvec2(0.6, 0.7));
        assert!(Override::of("nod_share", 1.5).is_err());
    }

    fn ellipse(name: &str, place: Place, colour: [u8; 3]) -> Layer {
        let (h, w) = (place[3] as usize, place[2] as usize);
        let image = Grid::from_fn(h, w, |y, x| {
            let u = (x as f64 + 0.5) / w as f64 * 2.0 - 1.0;
            let v = (y as f64 + 0.5) / h as f64 * 2.0 - 1.0;
            let [r, g, b] = colour;
            [r, g, b, if u * u + v * v < 1.0 { 255 } else { 0 }]
        });
        Layer::new(name, place, image)
    }

    fn solid(name: &str, place: Place) -> Layer {
        let image = Rgba8::new(place[3] as usize, place[2] as usize, [60, 50, 50, 255]);
        Layer::new(name, place, image)
    }

    fn character() -> Stack {
        let mut layers = portrait().layers;
        layers.retain(|layer| layer.tag != "mouth");
        layers.extend([
            ellipse("mouth-cavity", [138.0, 124.0, 24.0, 12.0], [70, 20, 20]),
            ellipse("mouth", [136.0, 122.0, 28.0, 16.0], [90, 30, 30]),
            ellipse("eye-aperture-r", [112.0, 90.0, 24.0, 12.0], [255; 3]),
            ellipse("eye-aperture-l", [164.0, 90.0, 24.0, 12.0], [255; 3]),
            solid("eyelash-r", [110.0, 88.0, 28.0, 3.0]),
            solid("eyelash-l", [162.0, 88.0, 28.0, 3.0]),
            solid("eyebrow-r", [112.0, 78.0, 24.0, 3.0]),
            solid("eyebrow-l", [164.0, 78.0, 24.0, 3.0]),
            solid("front hair", [95.0, 25.0, 110.0, 45.0]),
            solid("neck", [138.0, 150.0, 24.0, 40.0]),
            solid("thigh-l", [150.0, 320.0, 40.0, 70.0]),
            solid("thigh-r", [110.0, 320.0, 40.0, 70.0]),
        ]);
        Stack::new(portrait().world, layers)
    }

    #[test]
    fn speaking_slides_the_tooth_row_as_one_piece_even_when_turned() {
        use crate::rigmeasure::geometry;

        let mut layers = character().layers;
        layers.push(solid("mouth-teeth", [138., 124., 24., 5.]));
        let stack = Stack::new(portrait().world, layers);
        let sheet = crate::mouthsheet::tests::atlas();
        let guides = ExpressionGuides {
            mouth: Some(crate::mouthsheet::read(&sheet).unwrap().mouth),
            closed_eyes: None,
        };
        for guide in [None, Some(&guides)] {
            let rig = Rig::new(&stack, guide).unwrap();
            let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
            let teeth = NodeId::new("mouth-teeth").unwrap();
            let controls = [
                "head_yaw",
                "head_pitch",
                "head_roll",
                "mouth_open",
                "mouth_smile",
                "mouth_width",
                "mouth_funnel",
                "mouth_press",
                "teeth_upper_raise",
                "speech_weight",
            ]
            .map(|name| ParamId::new(name).unwrap());
            let pose = |values: [f64; 10]| {
                let params = controls.iter().zip(values).collect::<Vec<_>>();
                geometry(&model, &params, [&teeth])
                    .unwrap()
                    .remove(&teeth)
                    .unwrap()
            };
            for [y, p, r] in [[0., 0., 0.], [-30., 30., -30.], [30., -25., 20.]] {
                let open = pose([y, p, r, 0.77, 0., 0., 0., 0., 0., 0.]);
                let round = pose([y, p, r, 0.77, 0., 0., 1.78, 0., 0., 0.]);
                assert!(round[0].y > open[0].y + 0.5);
                for moved in [
                    round,
                    pose([y, p, r, 0.3, 1., -1., 2., -0.6, 1., 1.]),
                    pose([y, p, r, 0.5, -1., -0.7, 1.7, 1., 1., 1.]),
                    pose([y, p, r, 0.5, -1., 1., 0.5, 0.5, -0.7, 0.4]),
                ] {
                    let slide = moved[0] - open[0];
                    for (&a, &b) in open.iter().zip(&moved) {
                        assert!(
                            (b - a).distance(slide) < 0.001,
                            "{y} {p} {r} {a} {b} {slide}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_fitted_turn_carries_the_parting_through_to_the_fringe_without_a_kink() {
        use crate::rig::head_fit::tests::{rest, views};
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        let mut stack = character();
        let at = stack.position("front hair").unwrap();
        stack.layers[at] = solid("front hair", [90., 20., 120., 110.]);
        let mut rig = Rig::new(&stack, None).unwrap();
        let marks = rest(&rig.anchors);
        let poses = views(&rig.anchors, &marks, &rig.tuning);
        rig.track = crate::rig::head_track::track(&rig.anchors, &marks, &poses, None, &rig.tuning);
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let front = NodeId::new("front-hair").unwrap();
        let rest = geometry(&model, &[], [&front]).unwrap();
        let tris = mesh(&model, &front).unwrap().tris;
        let yaw = ParamId::new("head_yaw").unwrap();
        let pitch = ParamId::new("head_pitch").unwrap();
        let centre = (0..=12).map(|i| dvec2(0., 175. - f64::from(i) * 8.));
        let points: Vec<_> = centre.chain([dvec2(-45., 95.), dvec2(45., 95.)]).collect();
        let strand = bind(&rest[&front], &tris, &points);
        for sign in [-1., 1.] {
            let pose = geometry(&model, &[(&yaw, sign * 30.)], [&front]).unwrap();
            let dx: Vec<_> = strand
                .evaluate(&pose[&front])
                .into_iter()
                .zip(&points)
                .map(|(p, start)| sign * (p.unwrap().x - start.x))
                .collect();
            // The parting turns with the fringe. The front projects past
            // the temples, and hanging lengths retain their depth.
            assert!(dx[0] > 0.4 * dx[10] && dx[10] > dx[0] + 2., "{dx:?}");
            assert!(dx[10] > dx[13].max(dx[14]) + 3., "{dx:?}");
            assert!((dx[12] - dx[10]).abs() < 1., "{dx:?}");
            for row in dx[..13].windows(3) {
                let kink = (row[0] + row[2] - 2. * row[1]).abs();
                assert!(kink < 1.2, "{dx:?}");
            }
            for nod in [-30., 30.] {
                let pose =
                    geometry(&model, &[(&yaw, sign * 30.), (&pitch, nod)], [&front]).unwrap();
                for &[i, j, k] in &tris {
                    let area = |p: &[DVec2]| (p[j] - p[i]).perp_dot(p[k] - p[i]);
                    assert!(area(&pose[&front]) * area(&rest[&front]) > 0.);
                }
            }
        }
    }

    #[test]
    fn a_slider_reaches_both_ends_at_a_pace_that_only_rises() {
        for ends in [[1.0, 1.0], [0.4, 1.35], [1.35, 0.4]] {
            assert_eq!(eased(0.0, ends), 0.0);
            assert!((eased(-1.0, ends) + ends[0]).abs() < 1e-9);
            assert!((eased(1.0, ends) - ends[1]).abs() < 1e-9);
            let shares: Vec<f64> = (-20..=20)
                .map(|i| eased(f64::from(i) / 20.0, ends))
                .collect();
            let mut pace: Vec<f64> = shares.windows(2).map(|p| 20.0 * (p[1] - p[0])).collect();
            if ends[0] > ends[1] {
                pace.reverse();
            }
            assert!(pace[0] > 0.5 * ends[0].min(ends[1]), "{pace:?}");
            assert!(pace.windows(2).all(|p| p[1] > p[0] - 1e-9), "{pace:?}");
        }
    }

    #[test]
    fn hair_cut_along_an_ear_stays_with_it_as_the_head_turns() {
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        // The lock comes down behind the ear, in the front hair's layer.
        let mut stack = portrait();
        let lock = Rgba8::from_fn(130, 140, |y, x| match (y, x) {
            (0..40, _) | (40..60 | 80..125, 116..140) | (60..80, 126..140) => [45, 30, 25, 255],
            _ => [0; 4],
        });
        stack
            .layers
            .push(Layer::new("front hair", [80., 30., 140., 130.], lock));
        let stack = Stack::new(stack.world, stack.layers);
        let mut rig = Rig::new(&stack, None).unwrap();
        rig.find_hanging_hair();
        assert!(rig.hair_depth["front hair"].behind.is_some());
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let parts = ["ears-l", "front-hair"].map(|id| NodeId::new(id).unwrap());
        let rest = geometry(&model, &[], &parts).unwrap();
        // Either side of the outline between them.
        let probes = [dvec2(54., 98.), dvec2(58., 98.)];
        let yaw = ParamId::new("head_yaw").unwrap();
        for turn in [-30., 30.] {
            let posed = geometry(&model, &[(&yaw, turn)], &parts).unwrap();
            let at = [0, 1].map(|i| {
                let id = &parts[i];
                let track = bind(&rest[id], &mesh(&model, id).unwrap().tris, &probes[i..=i]);
                track.evaluate(&posed[id])[0].unwrap()
            });
            let apart = at[1] - at[0] - (probes[1] - probes[0]);
            // Without the ear's hold they part by almost 10.
            assert!(apart.length() < 3.5, "{turn} {at:?}");
            assert!(at[0].distance(probes[0]) > 1.0, "{turn} {at:?}");
        }
    }

    /// A lock drawn over the face that ends where the jaw covers it.
    fn cut_along_the_jaw() -> Stack {
        let mut stack = portrait();
        let lock = Rgba8::from_fn(130, 140, |y, x| {
            let jaw = dvec2((x as f64 - 69.5) / 50., (y as f64 - 69.5) / 60.);
            match (y, x) {
                (0..40, _) => [45, 30, 25, 255],
                (40..125, 80..140) if jaw.length() >= 1. => [45, 30, 25, 255],
                _ => [0; 4],
            }
        });
        stack
            .layers
            .push(Layer::new("front hair", [80., 30., 140., 130.], lock));
        Stack::new(stack.world, stack.layers)
    }

    #[test]
    fn hair_cut_along_the_jaw_stays_with_it_as_the_head_moves() {
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        let stack = cut_along_the_jaw();
        let mut rig = Rig::new(&stack, None).unwrap();
        rig.find_hanging_hair();
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let parts = ["face", "front-hair"].map(|id| NodeId::new(id).unwrap());
        let rest = geometry(&model, &[], &parts).unwrap();
        // Either side of the outline between them.
        for jaw in [dvec2(38., 62.), dvec2(32., 52.)] {
            let probes = [jaw * 0.98, jaw * 1.02];
            for (param, value) in [
                ("head_yaw", -30.),
                ("head_yaw", 30.),
                ("head_pitch", -30.),
                ("head_pitch", 30.),
            ] {
                let id = ParamId::new(param).unwrap();
                let posed = geometry(&model, &[(&id, value)], &parts).unwrap();
                let at = [0, 1].map(|i| {
                    let part = &parts[i];
                    let tris = mesh(&model, part).unwrap().tris;
                    let track = bind(&rest[part], &tris, &probes[i..=i]);
                    track.evaluate(&posed[part])[0].unwrap()
                });
                let apart = at[1] - at[0] - (probes[1] - probes[0]);
                // Without the jaw's hold they slide by almost 9 on a turn and
                // by over 7 on a nod.
                assert!(apart.length() < 1.5, "{param} {value} {at:?}");
                assert!(at[0].distance(probes[0]) > 1.0, "{param} {value} {at:?}");
            }
        }
    }

    #[test]
    fn hair_cut_along_the_jaw_does_not_swing_over_it() {
        use crate::rig::hair_sway::install;
        use crate::rig::material::bind;
        use crate::rig::sway_map::Maps;
        use crate::rigmeasure::{geometry, hair_responses, mesh};

        let stack = cut_along_the_jaw();
        let mut rig = Rig::new(&stack, None).unwrap();
        rig.find_hanging_hair();
        let file = document(&rig).unwrap();
        let part = NodeId::new("front-hair").unwrap();
        // On the jaw, and out at the other side of the lock.
        let probes = [dvec2(38., 62.) * 1.02, dvec2(68., 50.)];
        let swung = |maps: &Maps| {
            let mut model = Loaded::from_clm_file(&file).unwrap();
            install(&mut model, 1., 1., maps).unwrap();
            let rest = geometry(&model, &[], [&part]).unwrap();
            let track = bind(&rest[&part], &mesh(&model, &part).unwrap().tris, &probes);
            let springs = hair_responses(&model);
            let pose: Vec<_> = springs.iter().map(|(_, id, _)| (id, 1.)).collect();
            let posed = geometry(&model, &pose, [&part]).unwrap();
            let at = track.evaluate(&posed[&part]);
            [0, 1].map(|i| at[i].unwrap().distance(probes[i]))
        };
        let free = swung(&Maps::default());
        let held = swung(&Maps::resolve(&BTreeMap::new(), &rig, &file));
        assert!(free[0] > 10.0 && held[0] < 1.0, "{free:?} {held:?}");
        assert!(held[1] > 0.6 * free[1], "{free:?} {held:?}");
    }

    #[test]
    fn hair_carried_on_out_of_sight_turns_with_its_lock() {
        use crate::rig::layers::UNDER;
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        let mut stack = portrait();
        let lock = Rgba8::from_fn(130, 140, |y, x| match (y, x) {
            (0..40, _) | (40..125, 116..140) => [45, 30, 25, 255],
            _ => [0; 4],
        });
        let mut under = solid(&format!("front hair{UNDER}"), [180., 130., 60., 60.]);
        under.tag = "hair-shadow".into();
        stack.layers.push(under);
        stack
            .layers
            .push(Layer::new("front hair", [80., 30., 140., 130.], lock));
        let stack = Stack::new(stack.world, stack.layers);
        let mut rig = Rig::new(&stack, None).unwrap();
        rig.find_hanging_hair();
        assert!(rig.hair_depth.contains_key("front hair"));
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let parts = ["front-hair", "front-hair-under"].map(|id| NodeId::new(id).unwrap());
        let rest = geometry(&model, &[], &parts).unwrap();
        let yaw = ParamId::new("head_yaw").unwrap();
        let ends = [-30., 30.].map(|turn| {
            let posed = geometry(&model, &[(&yaw, turn)], &parts).unwrap();
            let [lock, under] = parts.each_ref().map(|id| {
                let tris = mesh(&model, id).unwrap().tris;
                bind(&rest[id], &tris, &[dvec2(55., 55.)]).evaluate(&posed[id])[0].unwrap()
            });
            assert!(lock.distance(under) < 0.3, "{lock} {under}");
            lock
        });
        assert!(ends[0].distance(ends[1]) > 1.0, "{ends:?}");
    }

    #[test]
    fn back_hair_that_lies_on_the_body_stays_there_as_the_head_turns() {
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        let moved = |torso: Place| {
            let mut stack = portrait();
            for layer in &mut stack.layers {
                match layer.tag.as_str() {
                    "back hair" => *layer = solid("back hair", [80., 20., 140., 260.]),
                    "topwear" => *layer = solid("torso", torso),
                    _ => {}
                }
            }
            let stack = Stack::new(stack.world, stack.layers);
            let rig = Rig::new(&stack, None).unwrap();
            let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
            let hair = NodeId::new("back-hair").unwrap();
            let rest = geometry(&model, &[], [&hair]).unwrap();
            let probes = [dvec2(60., 60.), dvec2(60., -65.)];
            let track = bind(&rest[&hair], &mesh(&model, &hair).unwrap().tris, &probes);
            let yaw = ParamId::new("head_yaw").unwrap();
            let posed = geometry(&model, &[(&yaw, 30.)], [&hair]).unwrap();
            let at = track.evaluate(&posed[&hair]);
            [0, 1].map(|i| at[i].unwrap().distance(probes[i]))
        };
        let hidden = moved([60., 170., 180., 130.]);
        assert!(hidden[0] > 1.0 && hidden[1] < 0.2, "{hidden:?}");
        let clear = moved([110., 170., 80., 130.]);
        assert!(clear[1] > 1.0, "{clear:?}");
    }

    #[test]
    fn single_hair_sheets_share_the_scalp_but_leave_the_fringe_free() {
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, hair_responses, mesh};

        let mut stack = character();
        let front = stack.position("front hair").unwrap();
        stack.layers[front] = solid("front hair", [90., 20., 120., 90.]);
        let rig = Rig::new(&stack, None).unwrap();
        let mut model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        crate::rig::hair_sway::install(&mut model, 1., 1., &Default::default()).unwrap();
        let parts = ["face", "front-hair", "back-hair"].map(|id| NodeId::new(id).unwrap());
        let rest = geometry(&model, &[], &parts).unwrap();
        let probes = [dvec2(0., 145.), dvec2(-20., 97.), dvec2(20., 97.)];
        let tracks = parts
            .each_ref()
            .map(|id| bind(&rest[id], &mesh(&model, id).unwrap().tris, &probes));
        let hair = hair_responses(&model);
        let [yaw, pitch, roll] =
            ["head_yaw", "head_pitch", "head_roll"].map(|name| ParamId::new(name).unwrap());
        for sign in [-1., 1.] {
            let mut pose = vec![(&yaw, sign * 30.), (&pitch, 30.), (&roll, -sign * 30.)];
            let still = geometry(&model, &pose, &parts).unwrap();
            pose.extend(hair.iter().map(|(_, id, _)| (id, 0.5)));
            let swing = geometry(&model, &pose, &parts).unwrap();
            let head = tracks[0].evaluate(&swing[&parts[0]])[0].unwrap();
            for i in 1..3 {
                let root = tracks[i].evaluate(&swing[&parts[i]])[0].unwrap();
                assert!(head.distance(root) < 1., "{i} {head} {root}");
            }
            let before = tracks[1].evaluate(&still[&parts[1]]);
            let after = tracks[1].evaluate(&swing[&parts[1]]);
            for i in [1, 2] {
                assert!(before[i].unwrap().distance(after[i].unwrap()) > 1.);
            }
        }
    }

    #[test]
    fn the_fringe_can_swing_without_lifting_isolated_sideburns_off_the_jaw() {
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        let mut stack = character();
        let at = stack.position("front hair").unwrap();
        let hair = Rgba8::from_fn(120, 120, |y, x| match (y, x) {
            (0..70, _) | (100..120, 17..23 | 97..103) => [45, 30, 25, 255],
            _ => [0; 4],
        });
        stack.layers[at] = Layer::new("front hair", [90., 20., 120., 120.], hair);
        let rig = Rig::new(&stack, None).unwrap();
        let mut model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let part = NodeId::new("front-hair").unwrap();
        let rest = geometry(&model, &[], [&part]).unwrap();
        let probes = [dvec2(-40., 72.), dvec2(40., 72.), dvec2(0., 120.)];
        let track = bind(&rest[&part], &mesh(&model, &part).unwrap().tris, &probes);
        let [yaw, lift, bend] = ["head_yaw", "front_hair_lift", "front_hair_strand_1_bend_1"]
            .map(|name| ParamId::new(name).unwrap());
        for turn in [-30., 30.] {
            let still = geometry(&model, &[(&yaw, turn)], [&part]).unwrap();
            let pose = [(&yaw, turn), (&lift, 0.018), (&bend, 0.03)];
            let swing = geometry(&model, &pose, [&part]).unwrap();
            let before = track.evaluate(&still[&part]);
            let after = track.evaluate(&swing[&part]);
            let drift = |i: usize| before[i].unwrap().distance(after[i].unwrap());
            assert!(
                drift(0) < 1.0 && drift(1) < 1.0 && drift(2) > 2.0,
                "{:?}",
                [0, 1, 2].map(drift)
            );
        }

        // The painted chain fit replaces the strand responses, but the
        // cheek locks must stay planted even as the new springs settle.
        crate::rig::hair_sway::install(&mut model, 1., 1., &Default::default()).unwrap();
        let responses = crate::rigmeasure::hair_responses(&model);
        let swing = responses
            .iter()
            .map(|(_, id, _)| (id, 0.5))
            .collect::<Vec<_>>();
        let moving = geometry(&model, &swing, [&part]).unwrap();
        let moved = track.evaluate(&moving[&part]);
        let drift = |i: usize| moved[i].unwrap().distance(probes[i]);
        assert!(
            drift(0) < 0.5 && drift(1) < 0.5 && drift(2) > 0.5,
            "{moved:?}"
        );
    }

    #[test]
    fn the_middle_drawing_fits_both_skull_surfaces_without_scaling_the_hair_or_features() {
        use crate::headgraph::Silhouette;
        use crate::rig::head_fit::tests::{rest, views};
        use crate::rig::layers::with_side_face;
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        let mut stack = character();
        let fringe = stack.position("front hair").unwrap();
        stack.layers[fringe].opacity = 0.95;
        let stack = with_side_face(stack);
        let fitted = |crop: usize| {
            let rig = Rig::new(&stack, None).unwrap();
            let marks = rest(&rig.anchors);
            let poses = views(&rig.anchors, &marks, &rig.tuning);
            let mask = Grid::from_fn(200, 300, |y, x| {
                let u = (x as f64 + 0.5 - 150.) / 45.;
                let v = ((y + crop) as f64 + 0.5 - 105.) / 55.;
                u * u + v * v < 1.
            });
            let front = Silhouette::new(&mask, DVec2::X, dvec2(0., -(crop as f64)));
            let mut track = crate::rig::head_track::track(
                &rig.anchors,
                &marks,
                &poses,
                Some(&front),
                &rig.tuning,
            )
            .unwrap();
            track.fit_forehead(&rig.anchors, stack.get("face").unwrap(), &front);
            Loaded::from_clm_file(&document(&rig.with_track(Some(track))).unwrap()).unwrap()
        };
        let (whole, clipped) = (fitted(0), fitted(50));
        let parts = ["face", "headback", "eyebrow-r", "irides-l", "front-hair"]
            .map(|s| NodeId::new(s).unwrap());
        let before = geometry(&clipped, &[], &parts).unwrap();
        let after = geometry(&whole, &[], &parts).unwrap();
        for part in &parts[..2] {
            let tip = dvec2(0., 159.);
            let temple = dvec2(29., 148.);
            let probe = bind(
                &before[part],
                &mesh(&clipped, part).unwrap().tris,
                &[tip, temple],
            );
            let p = probe.evaluate(&after[part]);
            assert!((p[0].unwrap().y - 150.).abs() < 1.5, "{part} {p:?}");
            assert!((22.0..27.5).contains(&p[1].unwrap().x), "{part} {p:?}");
        }
        for part in &parts[2..] {
            assert_eq!(before[part], after[part]);
        }
    }

    #[test]
    fn a_fitted_turn_slides_the_painted_cast_between_stable_neck_contours() {
        use crate::rig::head_fit::tests::{rest, views};
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        let mut stack = character();
        let index = stack.position("neck").unwrap();
        // Below the painted shadow the skin matches the cheeks. The
        // light edge of the cast must remain mobile on a bare neck.
        let painted = Rgba8::from_fn(65, 40, |y, _| {
            if y < 29 {
                [149, 91, 70, 255]
            } else {
                [230, 190, 170, 255]
            }
        });
        stack.layers[index] = Layer::new("neck", [130., 130., 40., 65.], painted);
        let mut rig = Rig::new(&stack, None).unwrap();
        let marks = rest(&rig.anchors);
        let poses = views(&rig.anchors, &marks, &rig.tuning);
        rig.track = crate::rig::head_track::track(&rig.anchors, &marks, &poses, None, &rig.tuning);
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let neck = NodeId::new("neck").unwrap();
        let neutral = geometry(&model, &[], [&neck]).unwrap();
        let at = [
            dvec2(-19.9, 37.),
            dvec2(0., 37.),
            dvec2(19.9, 37.),
            dvec2(0., 12.),
            dvec2(-19.9, 60.),
            dvec2(19.9, 60.),
        ];
        let tracked = bind(&neutral[&neck], &mesh(&model, &neck).unwrap().tris, &at);
        let [yaw, pitch, roll] =
            ["head_yaw", "head_pitch", "head_roll"].map(|name| ParamId::new(name).unwrap());
        // Compare actual playback against the upper middle drawing,
        // including the head placement applied outside the fitted surface.
        let face = NodeId::new("face").unwrap();
        let tip = dvec2(0., 40.);
        let neutral = geometry(&model, &[], [&face]).unwrap();
        let probe = bind(&neutral[&face], &mesh(&model, &face).unwrap().tris, &[tip]);
        let raised = geometry(&model, &[(&pitch, 30.)], [&face]).unwrap();
        let lift = probe.evaluate(&raised[&face])[0].unwrap().y - tip.y;
        let drawn = poses
            .iter()
            .find(|view| view.node.yaw == 0. && view.node.pitch == 1.)
            .unwrap();
        let rise = marks[2].y - drawn.points[2].unwrap().0.y;
        assert!((lift - rise).abs() < 1.0, "{lift} vs {rise}");
        for degrees in [-30., 30.] {
            for axis in [&yaw, &pitch, &roll] {
                let posed = geometry(&model, &[(axis, degrees)], [&neck]).unwrap();
                let probes = tracked.evaluate(&posed[&neck]);
                let d = std::array::from_fn::<_, 6, _>(|i| probes[i].unwrap() - at[i]);
                assert!(d[3].length() < 1.0, "{axis:?} {degrees} {d:?}");
                if axis == &yaw {
                    assert!(d[4].x.abs() < 2. && d[5].x.abs() < 2., "{degrees} {d:?}");
                    // The visible side flares towards the ear. The other
                    // side tucks in behind the cheek.
                    for (upper, lower) in [(4, 0), (5, 2)] {
                        let swing = (d[upper].x - d[lower].x) * degrees.signum();
                        assert!(swing < -0.5, "{degrees} {d:?}");
                    }
                    // The painted shadow can travel with the chin without
                    // crushing the narrow half of the throat.
                    for edge in [0, 2] {
                        let width = probes[edge].unwrap().distance(probes[1].unwrap());
                        assert!((15.0..25.0).contains(&width), "{degrees} {width}");
                    }
                }
                if axis == &roll {
                    assert!(d[0].y * d[2].y < 0.0);
                    assert!(d[1].x * degrees.signum() < -0.1);
                } else {
                    assert!(
                        d[0].length() < 2.0 && d[2].length() < 2.0,
                        "{axis:?} {degrees} {d:?}"
                    );
                    let swing = if axis == &yaw { d[1].x } else { d[1].y };
                    assert!(swing * degrees.signum() > 3.0);
                }
            }
        }
    }

    #[test]
    fn a_collar_painted_on_the_neck_moves_with_the_body_and_not_the_head() {
        use crate::rig::head_fit::tests::{rest, views};
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        let [yaw, pitch, roll, body] = ["head_yaw", "head_pitch", "head_roll", "body_move_x"]
            .map(|name| ParamId::new(name).unwrap());
        let neck = NodeId::new("neck").unwrap();
        // The first two collars cut into the throat without changing
        // the silhouette. The last is indistinguishable by colour.
        let light = [220, 170, 136, 255];
        let dark = [75, 48, 38, 255];
        for (skin, cloth, panel, edge) in [
            (light, [22, 20, 31, 255], 16..25, 16.5),
            (dark, [223, 225, 234, 255], 16..25, 16.5),
            (light, light, 25..50, 25.5),
        ] {
            let image = Rgba8::from_fn(105, 100, |y, x| {
                let side = (2 * x + 1).abs_diff(100) / 2;
                if y >= 68 && panel.contains(&side) {
                    cloth
                } else if side < 25 {
                    skin
                } else {
                    [0; 4]
                }
            });
            let mut stack = character();
            let at = stack.position("neck").unwrap();
            stack.layers[at] = Layer::new("neck", [100., 85., 100., 105.], image);
            let mut rig = Rig::new(&stack, None).unwrap();
            let marks = rest(&rig.anchors);
            let poses = views(&rig.anchors, &marks, &rig.tuning);
            rig.track =
                crate::rig::head_track::track(&rig.anchors, &marks, &poses, None, &rig.tuning);
            let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
            let neutral = geometry(&model, &[], [&neck]).unwrap();
            let points = [dvec2(-edge, 46.5), dvec2(edge, 46.5), dvec2(0., 49.)];
            let probes = bind(&neutral[&neck], &mesh(&model, &neck).unwrap().tris, &points);
            let pose = |keys: &[(&ParamId, f64)]| {
                let posed = geometry(&model, keys, [&neck]).unwrap();
                probes
                    .evaluate(&posed[&neck])
                    .into_iter()
                    .map(|p| p.unwrap())
                    .collect::<Vec<_>>()
            };
            for turn in [-30., 30.] {
                for tilt in [-30., 30.] {
                    let turned = pose(&[(&yaw, turn), (&roll, tilt), (&pitch, -turn)]);
                    for i in 0..2 {
                        assert!(
                            turned[i].distance(points[i]) < 0.01,
                            "{cloth:?} {turn} {tilt} {turned:?}"
                        );
                    }
                }
            }
            assert!(pose(&[(&yaw, 30.)])[2].distance(points[2]) > 1.);
            let moved = pose(&[(&body, 10.)]);
            let tilted = pose(&[(&body, 10.), (&yaw, -30.), (&roll, 30.)]);
            for i in 0..2 {
                assert!(moved[i].distance(points[i]) > 1.);
                assert!(tilted[i].distance(moved[i]) < 0.01);
            }
        }
    }

    #[test]
    fn a_short_neck_without_shoulders_bends_without_folding_or_dragging_its_base() {
        use crate::rig::head_fit::tests::{rest, views};
        use crate::rig::layers::with_neck_under_face;
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        let [yaw, pitch, roll] =
            ["head_yaw", "head_pitch", "head_roll"].map(|name| ParamId::new(name).unwrap());
        let neck = NodeId::new("neck").unwrap();
        for (guided, separate) in [(true, false), (true, true), (false, false)] {
            let mut layers = portrait().layers;
            layers.retain(|l| !matches!(l.name.as_str(), "torso" | "pelvis" | "mouth"));
            layers.insert(1, solid("neck", [130., 125., 40., 47.]));
            if separate {
                let mut cast = solid("neck-shadow", [130., 140., 40., 25.]);
                cast.masks.push("neck".into());
                layers.insert(2, cast);
            }
            let stack = with_neck_under_face(Stack::new(portrait().world, layers));
            let mut rig = Rig::new(&stack, None).unwrap();
            if guided {
                let marks = rest(&rig.anchors);
                let poses = views(&rig.anchors, &marks, &rig.tuning);
                rig.track =
                    crate::rig::head_track::track(&rig.anchors, &marks, &poses, None, &rig.tuning);
            }
            let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
            let neutral = geometry(&model, &[], [&neck]).unwrap();
            let tris = mesh(&model, &neck).unwrap().tris;
            let base = [dvec2(-15., 28.5), dvec2(15., 28.5)];
            let anchor = bind(&neutral[&neck], &tris, &base);
            for turn in [-30., 30.] {
                for nod in [-30., 30.] {
                    for tilt in [-30., 30.] {
                        let pose = [(&yaw, turn), (&pitch, nod), (&roll, tilt)];
                        let posed = geometry(&model, &pose, [&neck]).unwrap();
                        let moved = anchor.evaluate(&posed[&neck]);
                        for (at, to) in base.iter().zip(moved) {
                            assert!(
                                at.distance(to.unwrap()) < 1.,
                                "{guided} {separate} {pose:?} {at:?} {to:?}"
                            );
                        }
                        for &[i, j, k] in &tris {
                            let area = |points: &[DVec2]| {
                                (points[j] - points[i]).perp_dot(points[k] - points[i])
                            };
                            let ratio = area(&posed[&neck]) / area(&neutral[&neck]);
                            assert!(
                                ratio > 0.,
                                "{guided} {separate} {pose:?} {ratio} {:?}",
                                neutral[&neck][i]
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_neck_turn_carries_whole_rows_and_holds_the_collar() {
        let stack = character();
        let rig = Rig::new(&stack, None).unwrap();
        let pivot = rig.chin();
        let jaw = rig.neck_jaw(pivot.y);
        let collar = rig.neck_join(pivot.y);
        let at = [
            dvec2(pivot.x - 8.0, jaw),
            dvec2(pivot.x + 8.0, jaw),
            dvec2(pivot.x, collar),
        ];
        let follow = rig.neck_follow();
        assert_eq!((follow.field)(&at, &[0.0, 0.0]), at);
        for yaw in [-30.0, 30.0] {
            let posed = (follow.field)(&at, &[yaw, 15.0]);
            assert!((posed[0].x - at[0].x).abs() > 0.1);
            assert!((posed[1] - posed[0]).distance(at[1] - at[0]) < 1e-9);
            assert_eq!(posed[2], at[2]);
        }
        let tune = Override::of("neck_follow_degrees", 11.0).unwrap();
        let manual = Rig::tuned(&stack, None, &[tune]).unwrap();
        let (base, _) = manual.neck_span(jaw, collar);
        let posed = (manual.neck_follow().field)(&at, &[30.0, 0.0]);
        assert_eq!(posed, at.map(|p| fields::neck_follow(p, base, 11.0)));
    }

    #[test]
    fn the_throat_tapers_between_the_jaw_and_collar_on_a_nod() {
        let rig = Rig::new(&character(), None).unwrap();
        let chin = rig.chin();
        let jaw = rig.neck_jaw(chin.y);
        let (base, radius) = rig.neck_span(jaw, rig.neck_join(chin.y));
        let turn = rig.neck_follow();
        let row = |y| [chin.x - radius, chin.x + radius].map(|x| dvec2(x, y));
        let width = |y, pitch| {
            let posed = (turn.field)(&row(y), &[0.0, pitch]);
            posed[1].x - posed[0].x
        };
        let throat = f64::midpoint(jaw, base);
        assert!(width(throat, 30.0) < width(throat, 0.0));
        assert!(width(throat, 0.0) < width(throat, -30.0));
        assert_eq!(width(jaw, 30.0), width(jaw, 0.0));
        assert_eq!((turn.field)(&row(base), &[30.0, -30.0]), row(base));
    }

    #[test]
    fn neck_tilt_carries_half_the_head_displacement_at_the_jaw() {
        let stack = character();
        let rig = Rig::new(&stack, None).unwrap();
        let pivot = rig.chin();
        let jaw = rig.neck_jaw(pivot.y);
        let collar = rig.neck_join(pivot.y);
        let points = [dvec2(pivot.x + 8.0, jaw), dvec2(pivot.x + 8.0, collar)];
        let tilt = rig.neck_roll();
        for roll in [-30.0, 0.0, 30.0] {
            let degrees = rig.tuning.roll_degrees * roll / 30.0;
            let head = fields::head_roll(points[0], pivot, jaw, 1.0, degrees, 0.0);
            let posed = (tilt.field)(&points, &[roll]);
            assert!((posed[0] - points[0]).distance((head - points[0]) * 0.5) < 1e-9);
            assert_eq!(posed[1], points[1]);
        }
    }

    #[test]
    fn raised_lapels_leave_the_exposed_throat_free_to_bend() {
        let mut stack = character();
        stack.layers.retain(|l| l.tag != "topwear");
        let collar = Rgba8::from_fn(80, 110, |y, x| {
            [
                66,
                60,
                62,
                if y >= 41 || !(20..90).contains(&x) {
                    255
                } else {
                    0
                },
            ]
        });
        stack
            .layers
            .push(Layer::new("topwear", [95., 145., 110., 80.], collar));
        let rig = Rig::new(&stack, None).unwrap();
        let pivot = rig.chin();
        let jaw = rig.neck_jaw(pivot.y);
        let (base, _) = rig.neck_span(jaw, rig.neck_join(pivot.y));
        assert!(rig.anchors.shoulder_y < jaw && base > jaw + 5.0);
        let rows = [jaw, f64::midpoint(jaw, base), base].map(|y| dvec2(pivot.x, y));
        let posed = (rig.neck_follow().field)(&rows, &[30.0, 0.0]);
        let travel = posed[0] - rows[0];
        assert!(travel.length() > 0.1);
        assert!((posed[1] - rows[1]).distance(0.5 * travel) < 1e-9);
        assert_eq!(posed[2], rows[2]);
    }

    #[test]
    fn the_neck_cast_follows_the_speaking_jaw_at_each_column() {
        let mut stack = character();
        let mut shadow = solid("face-shadow", [132.0, 145.0, 36.0, 28.0]);
        shadow.blend = crate::layers::Blend::Multiply;
        shadow.masks.push("neck".to_owned());
        stack.layers.push(shadow);
        let stack = Stack::new(stack.world, stack.layers);
        let rig = Rig::new(&stack, None).unwrap();
        let mut builder = Builder {
            rig: &rig,
            a: &rig.anchors,
            tuning: &rig.tuning,
            stack: &rig.stack,
            claimed: BTreeSet::new(),
        };
        let cast = builder.jaw_shadow().unwrap();
        let Node::Part(part) = &cast.children[0] else {
            unreachable!()
        };
        let speech = &part.deforms[0];
        let at = [
            dvec2(150.0, 152.0),
            dvec2(150.0, 171.0),
            dvec2(172.0, 152.0),
        ];
        assert_eq!((speech.field)(&at, &[0.0]), at);
        let open = (speech.field)(&at, &[1.0]);
        let drop = open[0].y - at[0].y;
        assert!(drop > 0.5);
        assert!((open[1].y - at[1].y - drop).abs() < 1e-9);
        assert!(open[2].y - at[2].y < drop);
    }

    #[test]
    fn a_blink_without_closed_art_keeps_the_stroke_and_tucks_its_tail() {
        let rig = Rig::new(&character(), None).unwrap();
        let eye = &rig.anchors.eyes["r"];
        let lids = Lids {
            roll: rig.anchors.roll,
            opening: eye.opening,
            step: 0.25,
            closure: Closure::of(eye),
            stack: &rig.stack,
            side: "r",
            open: Param::new("eye_right_open", 0.0, 1.0, 1.0),
            squint: Param::new("eye_right_squint", 0.0, 1.0, 0.0),
        };
        let stroke = lids.profile(lids.get("eyelash").unwrap()).unwrap();
        let x = eye.opening.x0;
        let core = lids.core(&stroke);
        let points = [0.0, 1.0, 5.0].map(|d| dvec2(x, stroke.centre_at(x) + d * core));
        let close = lids.closing(Some(stroke), None, true, 0.88, 1.0);
        assert_eq!((close.field)(&points, &[1.0]), points);
        let shut = (close.field)(&points, &[0.0]);
        let weight = shut[1].y - shut[0].y;
        assert!((weight - 0.88 * core).abs() < 1e-9);
        assert!(shut[1].y < shut[2].y && shut[2].y - shut[1].y < weight);
    }

    fn lash_height(model: &Loaded, puppet: &mut Puppet, open: f32) -> f32 {
        puppet.set_param_value(&ParamId::new("eye_right_open").unwrap(), open);
        puppet.tick(model, 1.0 / 60.0);
        let lash = puppet.node_idx(&NodeId::new("eyelash-r").unwrap()).unwrap();
        let offsets = puppet.combined_deform(lash).unwrap();
        offsets.iter().map(|offset| offset.y).sum::<f32>() / offsets.len() as f32
    }

    #[test]
    fn a_drawn_character_becomes_a_model_that_loads_and_blinks() {
        let rig = Rig::new(&character(), None).unwrap();
        assert!(rig.mouth_hole().is_some());
        let file = document(&rig).unwrap();
        for layer in &rig.stack.layers {
            assert!(file.doc.nodes.iter().any(|node| node.name == layer.name));
        }
        let responses = file.doc.nodes.iter();
        let responses = responses.filter(|n| matches!(n.kind, ClmNodeKind::MotionResponse(_)));
        assert!(responses.count() > 2);

        for side in SIDES {
            let iris = NodeId::new(format!("irides-{side}")).unwrap();
            let node = file.doc.nodes.iter().find(|n| n.id == iris).unwrap();
            let ClmNodeKind::Part(part) = &node.kind else {
                unreachable!()
            };
            let masks: Vec<_> = part.masks.iter().map(|mask| mask.source.as_str()).collect();
            assert_eq!(masks, [format!("eye-aperture-{side}")]);
        }

        let model = Loaded::from_clm_bytes(&file.encode().unwrap()).unwrap();
        let mut puppet = Puppet::new(&model);
        puppet.set_motion_responses_enabled(false);
        assert!(lash_height(&model, &mut puppet, 1.0).abs() < 1e-3);
        assert!(lash_height(&model, &mut puppet, 0.0) < -5.0);
        for id in ["head_yaw", "body_roll", "mouth_open", "leg_left_swing"] {
            assert!(
                puppet.param_limits(&ParamId::new(id).unwrap()).is_some(),
                "{id}"
            );
        }
    }

    #[test]
    fn the_lid_opens_wide_squints_and_follows_a_frowning_brow() {
        let rig = Rig::new(&character(), None).unwrap();
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let id = |name: &str| ParamId::new(name).unwrap();
        let (open, squint, frown) = (
            id("eye_right_open"),
            id("eye_right_squint"),
            id("brow_right_inner_height"),
        );
        let parts = ["eyelash-r", "eyelash-l"].map(|name| NodeId::new(name).unwrap());
        let [lash, other] = &parts;
        let pose = |values: &[(&ParamId, f64)]| {
            crate::rigmeasure::geometry(&model, values, &parts).unwrap()
        };
        let rest = pose(&[]);
        // Model space points up: a positive rise lifts the lash.
        let rise = |posed: &crate::rigmeasure::Geometry| -> Vec<f64> {
            posed[lash]
                .iter()
                .zip(&rest[lash])
                .map(|(a, b)| a.y - b.y)
                .collect()
        };
        let mean = |values: &[f64]| values.iter().sum::<f64>() / values.len() as f64;

        let xs: Vec<f64> = rest[lash].iter().map(|p| p.x).collect();
        let (lo, hi) = xs
            .iter()
            .fold((f64::MAX, f64::MIN), |(lo, hi), &x| (lo.min(x), hi.max(x)));
        let wide = rise(&pose(&[(&open, WIDE)]));
        let band = |from: f64, to: f64| -> Vec<f64> {
            let span = from * (hi - lo) + lo..to * (hi - lo) + lo;
            xs.iter()
                .zip(&wide)
                .filter(|(x, _)| span.contains(x))
                .map(|(_, r)| *r)
                .collect()
        };
        let middle = mean(&band(0.4, 0.6));
        assert!(middle > 1.0, "{middle}");
        for corner in [band(0.0, 0.03), band(0.97, 1.01)] {
            assert!(mean(&corner).abs() < 0.2 * middle);
        }

        let blink = mean(&rise(&pose(&[(&open, 0.0)])));
        let squinted = mean(&rise(&pose(&[(&squint, 1.0)])));
        assert!(
            squinted < 0.0 && squinted > 0.7 * blink,
            "{squinted} of {blink}"
        );

        let frowned = pose(&[(&frown, -1.0)]);
        assert_eq!(frowned[other], rest[other]);
        let centre = mean(&rest[other].iter().map(|p| p.x).collect::<Vec<_>>());
        let inner_end = |p: &DVec2| (p.x - centre).abs() < (f64::midpoint(lo, hi) - centre).abs();
        let (inner, outer): (Vec<_>, Vec<_>) = rest[lash]
            .iter()
            .zip(rise(&frowned))
            .partition(|(p, _)| inner_end(p));
        let drop =
            |side: Vec<(&DVec2, f64)>| mean(&side.into_iter().map(|(_, r)| r).collect::<Vec<_>>());
        let (inner, outer) = (drop(inner), drop(outer));
        assert!(inner < outer && outer < 0.0, "inner {inner}, outer {outer}");
    }

    #[test]
    fn an_arm_bent_inward_crosses_in_front_of_the_body_without_a_pop() {
        let mut layers = character().layers;
        // Painted first, and partly under the torso's and pelvis's sides.
        let arm = [
            solid("upper-arm-l", [195.0, 185.0, 20.0, 60.0]),
            solid("forearm-l", [195.0, 240.0, 20.0, 50.0]),
            solid("hand-l", [195.0, 285.0, 20.0, 20.0]),
        ];
        layers.splice(0..0, arm);
        let rig = Rig::new(&Stack::new(portrait().world, layers), None).unwrap();
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let mut puppet = Puppet::new(&model);
        puppet.set_motion_responses_enabled(false);
        let node = |name: &str| NodeId::new(name).unwrap();
        let idx = |puppet: &Puppet, name: &str| puppet.node_idx(&node(name)).unwrap();
        let z = |name: &str| puppet.accumulated_z(idx(&puppet, name));
        assert!(z("forearm-l") < z("torso") && z("torso") < z("forearm-l-front"));
        assert!(z("pelvis") < z("hand-l-reach"));

        let elbow = ParamId::new("elbow_left_bend").unwrap();
        let mut reach = |bend: f32| {
            puppet.set_param_value(&elbow, bend);
            puppet.tick(&model, 1.0 / 60.0);
            puppet.opacity(idx(&puppet, "forearm-l-reach")).unwrap()
        };
        assert_eq!([reach(-1.0), reach(0.0)], [0.0, 0.0]);
        let steps = [0.05, 0.1, 0.15, 0.2, 0.25].map(&mut reach);
        assert!(
            steps.windows(2).all(|pair| pair[1] - pair[0] < 0.45),
            "{steps:?}"
        );
        assert!((steps[4] - 1.0).abs() < 1e-6);

        let pieces = ["forearm-l", "forearm-l-front", "forearm-l-reach"].map(node);
        let bent = crate::rigmeasure::geometry(&model, &[(&elbow, 0.7)], &pieces).unwrap();
        assert!(bent.values().all(|verts| *verts == bent[&pieces[0]]));
        assert_ne!(
            bent[&pieces[0]],
            crate::rigmeasure::geometry(&model, &[], &pieces).unwrap()[&pieces[0]]
        );
    }

    #[test]
    fn a_swung_leg_parts_from_the_other_below_the_crotch_only() {
        let rig = Rig::new(&character(), None).unwrap();
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let swing = ParamId::new("leg_left_swing").unwrap();
        let thigh = NodeId::new("thigh-l").unwrap();
        let pose = |values: &[(&ParamId, f64)]| {
            crate::rigmeasure::geometry(&model, values, [&thigh]).unwrap()[&thigh].clone()
        };
        let (rest, swung) = (pose(&[]), pose(&[(&swing, 1.0)]));
        // Model space points up, so the waist is the highest row.
        let ys = rest.iter().map(|p| p.y);
        let (low, high) = ys.fold((f64::MAX, f64::MIN), |(lo, hi), y| (lo.min(y), hi.max(y)));
        let moved = |p: &DVec2, q: &DVec2| p.distance(*q);
        for (p, q) in rest.iter().zip(&swung) {
            if p.y > high - 1.0 {
                assert!(moved(p, q) < 0.01, "{p} at the waist moved to {q}");
            }
        }
        let knee = rest.iter().zip(&swung).filter(|(p, _)| p.y < low + 1.0);
        assert!(knee.map(|(p, q)| moved(p, q)).fold(0.0, f64::max) > 2.0);
    }

    #[test]
    fn lowering_one_inner_brow_gathers_it_toward_the_bridge() {
        let rig = Rig::new(&character(), None).unwrap();
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let inner = ParamId::new("brow_right_inner_height").unwrap();
        let brows = ["eyebrow-r", "eyebrow-l"].map(|name| NodeId::new(name).unwrap());
        let [right, left] = &brows;
        let rest = crate::rigmeasure::geometry(&model, &[], &brows).unwrap();
        let drawn = crate::rigmeasure::geometry(&model, &[(&inner, -1.0)], &brows).unwrap();
        assert_eq!(rest[left], drawn[left]);
        let before = Rect::of(&rest[right]);
        let after = Rect::of(&drawn[right]);
        assert!(after.x1 > before.x1 + 0.1);
        assert!((after.x0 - before.x0).abs() < 0.01);
    }

    #[test]
    fn a_one_sided_smile_lifts_the_lash_and_mask_together_through_a_blink() {
        let rig = Rig::new(&character(), None).unwrap();
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let open = ParamId::new("eye_right_open").unwrap();
        let cheek = ParamId::new("cheek_right_raise").unwrap();
        let parts = ["eyelash-r", "eye-aperture-r", "eyewhite-r", "eyelash-l"]
            .map(|name| NodeId::new(name).unwrap());
        let [lash, mask, white, other] = &parts;
        for opening in [1.0, 0.5, 0.0] {
            let pose = |amount| {
                crate::rigmeasure::geometry(&model, &[(&open, opening), (&cheek, amount)], &parts)
                    .unwrap()
            };
            let rest = pose(0.0);
            let smile = pose(1.0);
            assert_eq!(rest[other], smile[other]);
            assert_eq!(rest[white], smile[white]);
            let lift = |id: &NodeId| {
                smile[id]
                    .iter()
                    .zip(&rest[id])
                    .map(|(a, b)| a.y - b.y)
                    .fold(0.0, f64::max)
            };
            assert!(lift(mask) > 0.5);
            if opening == 0.0 {
                assert!((lift(lash) - lift(mask)).abs() < 0.05);
                let mesh = crate::rigmeasure::mesh(&model, mask).unwrap();
                let area = |points: &[DVec2]| {
                    mesh.tris
                        .iter()
                        .map(|triangle| {
                            let [a, b, c] = triangle.map(|i| points[i]);
                            (b - a).perp_dot(c - a).abs() * 0.5
                        })
                        .sum::<f64>()
                };
                let shut = area(&smile[mask]);
                assert!(shut < 0.001 * area(&mesh.verts));
                assert!((shut - area(&rest[mask])).abs() < 0.001);
            }
        }
    }

    #[test]
    fn only_the_far_temple_recedes_over_the_eye_on_a_turn() {
        let stack = crate::rig::layers::with_side_face(character());
        let rig = Rig::new(&stack, None).unwrap();
        let a = &rig.anchors;
        let builder = Builder {
            rig: &rig,
            a,
            tuning: &rig.tuning,
            stack: &rig.stack,
            claimed: BTreeSet::new(),
        };
        for side in [-1.0, 1.0] {
            let eye = dvec2(a.cx + side * a.rx, a.eye_y);
            let inset = |yaw| -side * rig.temple(eye, yaw);
            assert_eq!(inset(0.0), 0.0);
            assert_eq!(inset(-side), 0.0);
            assert!(0.0 < inset(0.5 * side) && inset(0.5 * side) < 0.5 * inset(side));
            for dy in [-0.5, 0.5] {
                let edge = eye + dvec2(0.0, dy * a.rx);
                assert!(rig.temple(edge, side).abs() < inset(side) * 0.25);
            }
            // A strand on the temple comes along, one well below it does not.
            let front = builder.hair_follow(HairPiece::Front, |_| 0.0);
            let lock = |dy: f64| {
                let p = a.roll.to_canvas(eye + dvec2(0.0, dy * a.rx));
                (front.field)(&[p], &[side * HEAD_YAW.max, 0.0])[0] - p
            };
            let drawn = -side * (lock(0.0) - lock(0.8)).x;
            assert!((drawn - inset(side)).abs() < 0.05 * inset(side));
            let shift = |follow| rig.correction(follow, eye, side, 0.0);
            assert_eq!(shift(Follow::Shell), shift(Follow::Ball));
            assert_eq!(shift(Follow::Feature(Feature::Eye)), DVec2::ZERO);
        }
    }

    #[test]
    fn a_nod_up_tips_the_head_back_on_the_neck_rather_than_lifting_it() {
        let rig = Rig::new(&character(), None).unwrap();
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let pitch = ParamId::new("head_pitch").unwrap();
        let face = NodeId::new("face").unwrap();
        // Model space points up: the chin is the face's lowest point.
        let span = |values: &[(&ParamId, f64)]| {
            let verts = &crate::rigmeasure::geometry(&model, values, [&face]).unwrap()[&face];
            let ys = verts.iter().map(|p| p.y);
            ys.fold((f64::MAX, f64::MIN), |(lo, hi), y| (lo.min(y), hi.max(y)))
        };
        let (chin, top) = span(&[]);
        let (raised, tipped) = span(&[(&pitch, 30.0)]);
        let unseated = rig.anchors.chin_y - rig.chin_placed(0.0, rig.travel.y).y;
        assert!(raised > chin);
        assert!(
            raised - chin < 0.6 * unseated,
            "{} of {unseated}",
            raised - chin
        );
        assert!(tipped - top < raised - chin);
        // A nod down is left as it was.
        let (lowered, _) = span(&[(&pitch, -30.0)]);
        let drop = rig.anchors.chin_y - rig.chin_placed(0.0, -rig.travel.y).y;
        assert!(
            (lowered - chin - drop).abs() < 0.05 * drop.abs(),
            "{lowered} {chin} {drop}"
        );
    }

    #[test]
    fn the_turned_skin_keeps_its_triangle_orientation_through_diagonal_nods() {
        use crate::rigmeasure;
        let mut stack = character();
        stack.layers.extend([
            ellipse("blush-l", [166.0, 103.0, 26.0, 9.0], [215, 125, 105]),
            ellipse("face-shadow", [120.0, 146.0, 60.0, 15.0], [120, 80, 60]),
        ]);
        let stack = crate::rig::layers::with_side_face(stack);
        let rig = Rig::new(&stack, None).unwrap();
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let parts = [
            "face",
            "headback",
            "face-line-l",
            FACE_OUT,
            "ears-l",
            "blush-l",
            "face-shadow",
            "nose",
        ]
        .map(|name| NodeId::new(name).unwrap());
        let rest = rigmeasure::geometry(&model, &[], &parts).unwrap();
        let yaw = ParamId::new("head_yaw").unwrap();
        let pitch = ParamId::new("head_pitch").unwrap();
        for x in YAW_KEYS.into_iter().filter(|&x| x != 0.0) {
            for y in [-30.0, 30.0] {
                let pose = [(&yaw, x), (&pitch, y)];
                let turned = rigmeasure::geometry(&model, &pose, &parts).unwrap();
                for part in &parts {
                    for tri in rigmeasure::mesh(&model, part).unwrap().tris {
                        let area = |points: &[DVec2]| {
                            let [a, b, c] = tri.map(|i| points[i]);
                            (b - a).perp_dot(c - a)
                        };
                        assert!(
                            area(&rest[part]) * area(&turned[part]) > 0.0,
                            "{part} at {x}, {y}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn at_rest_no_frame_moves_its_art() {
        let file = document(&Rig::new(&character(), None).unwrap()).unwrap();
        let model = Loaded::from_clm_bytes(&file.encode().unwrap()).unwrap();
        let mut puppet = Puppet::new(&model);
        puppet.set_motion_responses_enabled(false);
        puppet.tick(&model, 1.0 / 60.0);
        let frames = file
            .doc
            .nodes
            .iter()
            .filter(|node| matches!(node.kind, ClmNodeKind::MeshGroup(_)));
        let mut seen = 0;
        for node in frames {
            let offsets = puppet
                .combined_deform(puppet.node_idx(&node.id).unwrap())
                .unwrap();
            assert!(
                offsets
                    .iter()
                    .all(|&offset| offset == catchlight_core::Vec2::ZERO),
                "{}",
                node.name
            );
            seen += 1;
        }
        assert!(seen > 5);
    }

    #[test]
    fn lid_paint_is_gone_once_a_drawn_eye_is_shut() {
        for drawn in [true, false] {
            let mut stack = character();
            stack
                .layers
                .push(solid("eyelid-top-r", [110.0, 84.0, 28.0, 4.0]));
            stack
                .layers
                .push(solid("eyelid-bottom-r", [110.0, 100.0, 28.0, 4.0]));
            if drawn {
                stack
                    .layers
                    .push(solid("eyelash-closed-r", [110.0, 98.0, 28.0, 3.0]));
            }
            let stack = Stack::new(stack.world, stack.layers);
            let file = document(&Rig::new(&stack, None).unwrap()).unwrap();
            let model = Loaded::from_clm_bytes(&file.encode().unwrap()).unwrap();
            let mut puppet = Puppet::new(&model);
            let mut shown = |open, cheek| {
                puppet.set_param_value(&ParamId::new("eye_right_open").unwrap(), open);
                puppet.set_param_value(&ParamId::new("cheek_right_raise").unwrap(), cheek);
                puppet.tick(&model, 1.0 / 60.0);
                ["eyelid-top-r", "eyelid-bottom-r"].map(|name| {
                    let lid = NodeId::new(name).unwrap();
                    puppet.opacity(puppet.node_idx(&lid).unwrap()).unwrap()
                })
            };
            assert_eq!(shown(1.0, 0.0), [1.0, 1.0]);
            assert_eq!(shown(1.0, 1.0), [1.0, 0.0]);
            assert_eq!(shown(0.0, 0.0), [if drawn { 0.0 } else { 1.0 }, 0.0]);
            if drawn {
                let opacity = |puppet: &Puppet, part: &str| {
                    let node = puppet.node_idx(&NodeId::new(part).unwrap()).unwrap();
                    puppet.opacity(node).unwrap()
                };
                for step in 0..=20 {
                    let open = step as f32 / 100.0;
                    puppet.set_param_value(&ParamId::new("eye_right_open").unwrap(), open);
                    puppet.tick(&model, 0.0);
                    let old = opacity(&puppet, "eyelash-r");
                    let new = opacity(&puppet, "eyelash-closed-r");
                    assert!(old + new >= 0.99 && old.min(new) < 0.8);
                }
                assert_eq!(opacity(&puppet, "eyelash-closed-r"), 0.0);
            }
        }
    }

    #[test]
    fn sparse_characters_still_load() {
        for missing in [
            &["eye", "irides"][..],
            &["hair", "mouth"],
            &["wear", "neck"],
        ] {
            let mut layers = character().layers;
            layers.retain(|layer| !missing.iter().any(|part| layer.tag.contains(part)));
            let rig = Rig::new(&Stack::new(character().world, layers), None).unwrap();
            let file = document(&rig).unwrap();
            Loaded::from_clm_bytes(&file.encode().unwrap()).unwrap();
        }
        assert!(Rig::new(&Stack::new(dvec2(64.0, 64.0), Vec::new()), None).is_err());
    }

    #[test]
    fn the_face_clips_the_eye_and_the_ear_in_front_on_opposite_sides() {
        let mut layers = character().layers;
        layers.insert(0, solid("ears-r", [94.0, 90.0, 10.0, 20.0]));
        let stack = super::super::layers::with_side_face(Stack::new(portrait().world, layers));
        let parts = stack
            .layers
            .iter()
            .map(|layer| Part::new(layer, cut_mesh(layer)));
        let body = Group::new("Body", [], (1, 1), nodes(parts.collect()));
        let mut model = flatten(&body, &stack).unwrap();
        masks(&mut model, &stack).unwrap();
        for (name, expected) in [
            ("ears-r", None),
            ("ears-l", Some(MaskMode::Mask)),
            ("eyewhite-r", Some(MaskMode::DodgeMask)),
            ("irides-l", Some(MaskMode::DodgeMask)),
            ("eyelash-r", Some(MaskMode::DodgeMask)),
        ] {
            let node = model.nodes.iter().find(|n| n.name == name).unwrap();
            let NodeKind::Part(part) = &node.kind else {
                panic!()
            };
            assert_eq!(
                part.masks
                    .iter()
                    .find_map(|&(i, mode)| (model.nodes[i].name == FACE_OUT).then_some(mode)),
                expected,
                "{name}",
            );
        }
    }

    #[test]
    fn a_mask_must_name_another_layer_in_the_model() {
        for (source, fine) in [("face", true), ("missing", false), ("nose", false)] {
            let mut stack = portrait();
            let nose = stack.position("nose").unwrap();
            stack.layers[nose].masks = vec![source.to_owned()];
            let parts = stack
                .layers
                .iter()
                .map(|layer| Part::new(layer, cut_mesh(layer)));
            let body = Group::new("Body", [], (1, 1), nodes(parts.collect()));
            let mut model = flatten(&body, &stack).unwrap();
            assert_eq!(masks(&mut model, &stack).is_ok(), fine, "{source}");
        }
    }

    #[test]
    fn closed_eye_guidance_covers_the_measured_eyes() {
        let mut stack = character();
        stack.layers.retain(|layer| !layer.tag.ends_with("-l"));
        let eye = ClosedEye {
            samples: [0.0; 33],
            lash_image: Rgba8::new(1, 1, [0; 4]),
            fold_image: None,
            corners: [DVec2::ZERO, DVec2::X],
            reference_height: 1.0,
        };
        for sides in [&["l", "r"][..], &["l"]] {
            let guides = ExpressionGuides {
                mouth: None,
                closed_eyes: Some(sides.iter().map(|&side| (side, eye.clone())).collect()),
            };
            let error = Rig::new(&stack, Some(&guides)).unwrap_err().to_string();
            assert!(error.contains("each measured eye"), "{error}");
        }
    }
}
