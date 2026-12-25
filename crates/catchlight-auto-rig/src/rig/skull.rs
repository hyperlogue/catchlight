//! One head in depth, the same for every character. The drawing gives the way
//! it faces, its size and its outline. All that lies on the head turns with it
//! as one solid.
//!
//! Lengths are half widths of the face at the cheeks and angles are radians.
//! From between the eyes, x goes to the viewer's right and y down. z goes
//! toward the viewer, from the axis the head turns about.

mod even;
mod nose;
mod pair;
pub mod twin;

use std::f64::consts::PI;

use glam::{DVec2, dvec2};

pub use self::even::ASIDE;
use self::even::Even;
use self::nose::Nose;
use self::pair::Pair;
use self::twin::HiddenEar;
use super::frame::{Anchors, Roll, corners, mean};
use super::layers::{HairPiece, Layer, Rect, SOLID, Stack};
use crate::layers::Place;
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::math::{interp, linspace, median, ramp, smoothstep};
use crate::ops::mesh::Triangle;
use crate::ops::morph;

/// How far the outline of the face lies from its middle, every 12 degrees from
/// the chin up to the crown.
const OUTLINE: [f64; 16] = [
    0.78, 0.74, 0.72, 0.70, 0.70, 0.73, 0.76, 0.81, 0.88, 1.0, 1.18, 1.44, 1.77, 2.02, 2.18, 2.23,
];
/// The chin of that outline.
const CHIN: f64 = 1.19;
/// How far a drawn outline can lie inside this one, and outside it by the
/// angle in degrees from the chin. An ear, a lock or a piece of neck on the
/// face's sheet must not bend it.
const INSIDE: f64 = 0.16;
const OUTSIDE: [[f64; 4]; 2] = [[60.0, 85.0, 115.0, 140.0], [0.16, 0.05, 0.05, 0.16]];
const DIRECTIONS: usize = 240;
/// Where on the way out to the outline the depth of the skin starts to give way
/// to the outline's. Later, the far cheek folds over in a full turn.
const RIM: f64 = 0.5;
/// How far behind the outline of the cheek an ear sits.
const EAR: f64 = 0.5;
/// How far beside the brow and above it the skull with its hair reaches.
const HAIR: DVec2 = dvec2(1.18, 1.55);
/// How much farther out the depth of hair levels off.
const LEVEL: f64 = 1.2;
/// How far from the middle a place lies over the face, and where it no longer
/// does.
const OVER: [f64; 2] = [0.85, 1.2];
/// How deep a ponytail is tied.
const TIED: f64 = -0.8;
/// The rings of the mesh that carries the skin, in shares of the way out to
/// the outline, and the places around each.
const RINGS: [f64; 12] = [
    0.2, 0.4, 0.55, 0.67, 0.75, 0.78, 0.81, 0.84, 0.87, 0.90, 0.93, 1.0,
];
const AROUND: usize = 72;

/// Where a head looks: to the viewer's right, and up.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Look {
    pub yaw: f64,
    pub pitch: f64,
}

/// A feature every face has: where it is seen, how far to the side it lies and
/// how deep, or on the outline.
#[derive(Debug, Clone, Copy)]
pub struct Mark {
    pub seen: f64,
    pub side: f64,
    pub depth: Option<f64>,
    pub weight: f64,
}

/// How the drawing shows the head.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Facing {
    pub yaw: f64,
    /// Where the axis it turns about is seen.
    pub axis: f64,
    /// Half the width of the face at the cheeks.
    pub unit: f64,
}

impl Facing {
    /// The turn that puts `marks` where they are seen.
    pub fn read(marks: &[Mark]) -> Self {
        /// A miss that costs a mark most of its say.
        const LOOSE: f64 = 0.05;
        /// Faces are drawn turned less often than not.
        const SHY: f64 = 2.0;
        let fit = |yaw: f64| {
            let (sin, cos) = yaw.sin_cos();
            let place = |m: &Mark| {
                let edge = || rim(m.side.abs(), away(m.side, yaw), 1.0);
                m.side * cos + m.depth.unwrap_or_else(edge) * sin
            };
            let places: Vec<f64> = marks.iter().map(place).collect();
            let mut trust: Vec<f64> = marks.iter().map(|m| m.weight).collect();
            let mut found = (f64::INFINITY, 0.0, 0.0);
            for _ in 0..6 {
                let sum = |value: &dyn Fn(usize) -> f64| -> f64 {
                    trust.iter().enumerate().map(|(i, t)| t * value(i)).sum()
                };
                let all = sum(&|_| 1.0);
                let middle = sum(&|i| places[i]) / all;
                let seen = sum(&|i| marks[i].seen) / all;
                let unit = sum(&|i| (places[i] - middle) * (marks[i].seen - seen))
                    / sum(&|i| (places[i] - middle).powi(2));
                let axis = seen - unit * middle;
                let mut cost = SHY * yaw * yaw;
                for ((trust, mark), place) in trust.iter_mut().zip(marks).zip(&places) {
                    let miss = (mark.seen - axis - unit * place) / unit / LOOSE;
                    *trust = mark.weight / (1.0 + miss * miss);
                    cost += mark.weight * (miss * miss).ln_1p();
                }
                found = (cost, axis, unit);
            }
            let (cost, axis, unit) = found;
            (cost, Self { yaw, axis, unit })
        };
        let turns = (1..=80).flat_map(|step| [-0.5, 0.5].map(|half| half * f64::from(step)));
        let found = turns.map(|degrees| fit(degrees.to_radians()));
        found
            .fold(
                fit(0.0),
                |best, next| if next.0 < best.0 { next } else { best },
            )
            .1
    }
}

/// The way out of the middle of the face at an angle from the chin.
fn way(angle: f64) -> DVec2 {
    let (sin, cos) = angle.sin_cos();
    dvec2(sin, cos)
}

/// How far a head turned by `yaw` turns the side of `x` away, 0 to 1.
fn away(x: f64, yaw: f64) -> f64 {
    smoothstep((x.signum() * yaw.to_degrees() + 10.0) / 20.0)
}

/// How deep the outline lies at row `y`, `wide` of the middle. On a side turned
/// away it is the bulge of the cheek, on the other the line from the jaw to the
/// ear. At the crown it passes over the axis.
fn rim(wide: f64, away: f64, y: f64) -> f64 {
    let wide = wide.min(1.1);
    let below = 0.76 - wide * (0.76 - 0.375 * away);
    let above = 0.375 * away * wide;
    below + (above - below) * smoothstep((0.1 - y) / 0.6)
}

/// What `around` the middle, from the crown past the chin, holds on the way
/// `out` of it.
fn reach(around: &[f64], out: DVec2) -> f64 {
    let at = (out.x.atan2(out.y) + PI) / (2.0 * PI) * DIRECTIONS as f64;
    let i = (at as usize).min(DIRECTIONS - 1);
    around[i] + (around[i + 1] - around[i]) * (at - i as f64)
}

/// The two ends of `around` meet at the crown. Smooths them from the middle of
/// a second round.
fn smooth_around(around: &[f64], sigma: f64) -> Vec<f64> {
    let twice = [&around[..DIRECTIONS], around].concat();
    let smooth = gaussian_1d(&twice, sigma, Edge::Nearest);
    let again = |i| {
        if 2 * i < DIRECTIONS {
            i + DIRECTIONS
        } else {
            i
        }
    };
    (0..=DIRECTIONS).map(|i| smooth[again(i)]).collect()
}

/// Where `look` shows a place of the straight head.
fn shown(p: DVec2, depth: f64, look: Look) -> DVec2 {
    let (sin, cos) = look.yaw.sin_cos();
    let (nod, level) = look.pitch.sin_cos();
    dvec2(
        p.x * cos + depth * sin,
        p.y * level - (depth * cos - p.x * sin) * nod,
    )
}

/// What lies on the head, and how far it stands off the skin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum On {
    Skin,
    /// An eye or the mouth, which keep their shape near the outline.
    Feature,
    Brow,
    Nose,
    Glasses,
    /// The skin that comes into view beside the cheek as the head turns.
    HeadSide,
}

#[derive(Debug, Clone)]
pub struct Skull {
    roll: Roll,
    /// Between the eyes, in the aligned frame.
    origin: DVec2,
    unit: f64,
    rest: Look,
    brow: f64,
    nose: f64,
    chin: f64,
    /// How far the outline lies from the middle of the face, from the crown
    /// around past the chin.
    outline: Vec<f64>,
    /// Missing where the drawing faces the viewer.
    even: Option<Even>,
    /// Where the ear is that the drawing hides, if it was made.
    hidden_ear: Option<HiddenEar>,
    pair: Option<Pair>,
    nose_drawn: Option<Nose>,
    /// How far the mouth is drawn tilted.
    tilt: f64,
}

impl Skull {
    /// The head whose face, and the hair over it, are in `stack`.
    pub fn of(stack: &Stack, a: &Anchors) -> Self {
        let below = |y: f64| (y - a.eye_y) / a.unit;
        let brows = a.brows.values().map(|brow| below(brow.cy()));
        let brow = brows.clone().sum::<f64>() / brows.count().max(1) as f64;
        let mut skull = Self {
            roll: a.roll,
            origin: dvec2(a.axis, a.eye_y),
            unit: a.unit,
            rest: Look {
                yaw: a.facing,
                pitch: 0.0,
            },
            brow: if brow < 0.0 { brow } else { -0.42 }.clamp(-0.8, -0.1),
            nose: a.nose.map_or(0.42, |nose| below(nose.y1)).max(0.1),
            chin: below(a.chin_y).clamp(0.8, 2.2),
            outline: vec![1.0; DIRECTIONS + 1],
            even: None,
            hidden_ear: a.hidden_ear,
            pair: None,
            nose_drawn: None,
            tilt: 0.0,
        };
        if let Some(face) = stack.get("face").or_else(|| stack.get("head")) {
            skull.trace(face);
        }
        let hair = stack.layers.iter();
        let hair = hair.filter(|l| l.plain() && HairPiece::of(l).is_some_and(HairPiece::front));
        let hair: Vec<_> = hair.collect();
        skull.even = Even::read(&skull, a, |p| hair.iter().all(|hair| hair.sample(p) < 0.5));
        skull
    }

    /// The same with what `stack` shows of its eyes, its brows and its nose, and
    /// with the drawn mouth in `lips`, if its two sides have to become alike.
    pub fn with_features(mut self, stack: &Stack, lips: Option<&Layer>, a: &Anchors) -> Self {
        if self.even.is_none() {
            return self;
        }
        let on = |p: DVec2| self.straight_at(self.seen(a.roll.to_canvas(p)), On::Feature);
        let tilt = lips.filter(|lips| lips.bbox(SOLID).is_some()).map(|lips| {
            let ends = corners(lips, &a.roll).map(on);
            (ends[1] - ends[0]).to_angle()
        });
        let lashes = ["r", "l"].map(|side| a.eyes.get(side).map(|eye| eye.lash));
        let middle = if let [Some(left), Some(right)] = lashes {
            Some(mean([left, right].into_iter().flatten().map(on)).x)
        } else {
            None
        };
        self.tilt = tilt.unwrap_or(0.0);
        self.pair = middle.and_then(|middle| Pair::read(&self, stack, middle));
        let nose = stack.get("nose").zip(stack.get("face"));
        self.nose_drawn = nose.and_then(|(nose, skin)| Nose::read(&self, nose, skin));
        self
    }

    /// `p` of the canvas from between the eyes, as the drawing shows it.
    fn seen(&self, p: DVec2) -> DVec2 {
        (self.roll.to_aligned(p) - self.origin) / self.unit
    }

    /// The same as a step on the canvas.
    fn step(&self, by: DVec2) -> DVec2 {
        DVec2::from_angle(self.roll.angle).rotate(by) * self.unit
    }

    fn canvas(&self, seen: DVec2) -> DVec2 {
        self.roll.to_canvas(self.origin + seen * self.unit)
    }

    /// The middle of the face, from which its outline is measured.
    fn middle(&self) -> DVec2 {
        dvec2(0.0, 0.35 * self.chin)
    }

    /// Follows the drawn edge of the face where there is one.
    fn trace(&mut self, face: &Layer) {
        let solid = morph::fill_holes(&face.alpha.map(|&alpha| alpha >= 0.5));
        let (h, w) = solid.shape();
        let inner = |y: usize, x: usize| {
            y > 0
                && x > 0
                && y + 1 < h
                && x + 1 < w
                && solid[(y - 1, x)]
                && solid[(y + 1, x)]
                && solid[(y, x - 1)]
                && solid[(y, x + 1)]
        };
        let (sin, cos) = self.rest.yaw.sin_cos();
        let step = 2.0 * PI / DIRECTIONS as f64;
        let mut found = vec![Vec::new(); DIRECTIONS + 1];
        for (y, x, &on) in solid.cells() {
            if !on || inner(y, x) {
                continue;
            }
            let seen = self.seen(face.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5)));
            let mut x = seen.x;
            for _ in 0..40 {
                let depth = rim(x.abs(), away(x, self.rest.yaw), seen.y);
                x = f64::midpoint(x, (seen.x - depth * sin) / cos);
            }
            let out = dvec2(x, seen.y) - self.middle();
            let direction = (out.x.atan2(out.y) + PI) / step;
            found[direction.round() as usize].push(out.length());
        }
        let around = found.iter().enumerate().map(|(i, found)| {
            let angle = i as f64 * step - PI;
            let shared = self.shared(angle);
            if found.is_empty() {
                return shared;
            }
            let most = shared + interp(angle.to_degrees().abs(), &OUTSIDE[0], &OUTSIDE[1]);
            median(found).clamp(shared - INSIDE, most)
        });
        self.outline = smooth_around(&around.collect::<Vec<_>>(), 3.0);
    }

    /// How far the outline that every head shares lies from the middle, at an
    /// angle from the chin.
    fn shared(&self, angle: f64) -> f64 {
        let degrees = angle.to_degrees().abs();
        let longer = if degrees < 90.0 { 0.65 } else { 0.35 };
        interp(degrees, &linspace(0.0, 180.0, 16), &OUTLINE)
            + (self.chin - CHIN) * longer * angle.cos().powi(2)
    }

    /// The outline of the straight head on the way `out` of its middle.
    fn edge(&self, out: DVec2) -> DVec2 {
        self.middle() + reach(&self.outline, out) * out.normalize_or(DVec2::Y)
    }

    /// What makes the two sides alike, and how far it does with the head turned
    /// by `yaw`.
    fn even(&self, yaw: f64) -> Option<(&Even, f64)> {
        let even = self.even.as_ref()?;
        let share = even.aside * (1.0 - (yaw / self.rest.yaw).clamp(0.0, 1.0));
        (share > 0.0).then_some((even, share))
    }

    /// How alike the two sides are with the head turned by `yaw`, from 0 to 1.
    pub fn evened(&self, yaw: f64) -> f64 {
        self.even(yaw).map_or(0.0, |(_, share)| share)
    }

    /// How deep the middle of the face lies at row `y`.
    fn front(&self, y: f64) -> f64 {
        if y < self.brow {
            0.92 * (1.0 - ((self.brow - y) / 1.45).powi(2)).max(0.0).sqrt()
        } else {
            let down = (y - self.brow) / (self.chin - self.brow);
            0.92 - 0.16 * down.min(1.3).powf(1.5)
        }
    }

    /// How deep a place lies with the head turned by `yaw`.
    fn depth(&self, p: DVec2, yaw: f64, on: On) -> f64 {
        let out = p - self.middle();
        let mut reach = reach(&self.outline, out);
        if let Some((even, share)) = self.even(yaw) {
            reach += (self::reach(&even.outline, out) - reach) * share;
        }
        let edge = self.middle() + reach * out.normalize_or(DVec2::Y);
        let turned = [away(-1.0, yaw), away(1.0, yaw)];
        let turned = turned[0] + (turned[1] - turned[0]) * ramp(p.x / 0.24 + 0.5);
        let wide = edge.x.abs();
        let mut far = rim(wide, turned, edge.y);
        if on == On::HeadSide {
            // Below the ears it goes with the cheek.
            far -= 0.24 * wide * (1.0 - turned) * (1.0 - smoothstep((p.y - 0.3) / 0.35));
        }
        let skin = self.front(p.y) - 0.31 * (p.x.abs() / 0.776).min(1.0).powf(1.6);
        match on {
            On::Skin | On::HeadSide => {
                skin + (far - skin) * ramp((out.length() / reach - RIM) / (1.0 - RIM))
            }
            On::Feature => skin,
            On::Brow => skin + 0.02,
            On::Glasses => skin + 0.1,
            On::Nose => skin + 0.28 * ((p.y - 0.05) / (self.nose - 0.05)).clamp(0.0, 1.0),
        }
    }

    fn seen_at(&self, mut p: DVec2, look: Look, on: On) -> DVec2 {
        if let Some((even, share)) = self.even(look.yaw) {
            p = p.lerp(even.place(self, p, on), share);
        }
        shown(p, self.depth(p, look.yaw, on), look)
    }

    /// Which place of a row the drawing shows at `seen`.
    fn straight(&self, seen: f64, depth: impl Fn(f64) -> f64) -> f64 {
        let (sin, cos) = self.rest.yaw.sin_cos();
        let (mut low, mut high) = (-4.0, 4.0);
        for _ in 0..36 {
            let x = f64::midpoint(low, high);
            if x * cos + depth(x) * sin < seen {
                low = x;
            } else {
                high = x;
            }
        }
        f64::midpoint(low, high)
    }

    /// The place of the straight head that the drawing shows at `seen`.
    fn straight_at(&self, seen: DVec2, on: On) -> DVec2 {
        let row = |x| self.depth(dvec2(x, seen.y), self.rest.yaw, on);
        dvec2(self.straight(seen.x, row), seen.y)
    }

    /// Where `p` of the canvas goes that lies `on` the face.
    pub fn turned(&self, p: DVec2, look: Look, on: On) -> DVec2 {
        let at = self.straight_at(self.seen(p), on);
        p + self.step(self.seen_at(at, look, on) - self.seen_at(at, self.rest, on))
    }

    /// The same for what lies within `bounds` of the aligned frame and keeps
    /// flat, so that grids inside it can be as coarse as they like.
    pub fn turned_flat(
        &self,
        bounds: &Rect,
        look: Look,
        on: On,
    ) -> impl Fn(DVec2) -> DVec2 + use<> {
        let middle = dvec2(bounds.cx(), bounds.cy());
        let halves = [dvec2(bounds.w(), 0.0), dvec2(0.0, bounds.h())].map(|size| 0.5 * size);
        let level = DVec2::from_angle(-self.tilt * self.evened(look.yaw));
        let turned = |p: DVec2| {
            let p = middle + level.rotate(p - middle);
            self.turned(self.roll.to_canvas(p), look, on)
        };
        let [right, down] = halves.map(|half| {
            let across = turned(middle + half) - turned(middle - half);
            across / (2.0 * half.length().max(1e-9))
        });
        let (roll, to) = (self.roll, turned(middle));
        move |p| {
            let by = roll.to_aligned(p) - middle;
            to + right * by.x + down * by.y
        }
    }

    /// Whether the drawn face, with the part of it that hair hides, covers `p`.
    pub fn covers(&self, p: DVec2) -> bool {
        let out = self.straight_at(self.seen(p), On::Skin) - self.middle();
        out.length() <= self.edge(out).distance(self.middle())
    }

    /// How deep hair lies: one shell around every head, a dome above the brow
    /// and a tube below it. It falls off as evenly as it can, so that a turn
    /// stretches none of it much.
    fn shell(&self, p: DVec2, yaw: f64) -> f64 {
        let out = dvec2(p.x, (p.y - self.brow).min(0.0));
        let front = if p.y < self.brow {
            1.02
        } else {
            self.front(p.y) + 0.1
        };
        let far = (out / HAIR).length();
        let side = out.x / out.length().max(1e-9);
        let turned = 2.0 * smoothstep(yaw.sin() / 0.7 + 0.5) - 1.0;
        front - 0.79 * ramp(far / LEVEL) - 0.33 * (1.0 - side * turned) * ramp((far - 0.35) / 0.85)
    }

    /// Where hair drawn at `p` goes. What hangs `behind` the face keeps still
    /// there, so that it does not come out from under the jaw.
    pub fn hair(&self, p: DVec2, look: Look, behind: f64) -> DVec2 {
        let seen = self.seen(p);
        let y = seen.y.min(self.chin);
        let x = self.straight(seen.x, |x| self.shell(dvec2(x, y), self.rest.yaw));
        // Past the shell it goes along with the shell's edge.
        let out = dvec2(x, (y - self.brow).min(0.0));
        let within = (LEVEL / (out / HAIR).length().max(1e-9)).min(1.0);
        let at = dvec2(0.0, y.max(self.brow)) + out * within;
        let moved = [look, self.rest].map(|look| shown(at, self.shell(at, look.yaw), look));
        let still = behind * (1.0 - smoothstep((x.abs() - 0.45) / 0.5));
        p + self.step((moved[0] - moved[1]) * (1.0 - still) * self.hanging(seen.y))
    }

    /// How far `p` lies over the face, where hair that a map holds goes with the
    /// skin. At the outline of the head, where no skin shows, it goes with the
    /// other hair, so that the outline keeps smooth.
    pub fn over_face(&self, p: DVec2) -> f64 {
        let across = self.straight_at(self.seen(p), On::Skin).x.abs();
        1.0 - smoothstep((across - OVER[0]) / (OVER[1] - OVER[0]))
    }

    /// Where hair goes that is tied up at the back of the head.
    pub fn tail(&self, p: DVec2, look: Look) -> DVec2 {
        let moved = [look, self.rest].map(|look| shown(DVec2::ZERO, TIED, look));
        p + self.step((moved[0] - moved[1]) * self.hanging(self.seen(p).y))
    }

    /// The share of the head's motion that hair takes along at row `y`, less
    /// and less below the chin.
    fn hanging(&self, y: f64) -> DVec2 {
        let down = smoothstep((y - self.chin + 0.1) / 1.7);
        dvec2(1.0 - 0.65 * down, 1.0 - down)
    }

    /// How far a place on the axis moves that lies so far in front of it.
    pub fn at_depth(&self, look: Look, depth: f64) -> DVec2 {
        let moved = [look, self.rest].map(|look| shown(DVec2::ZERO, depth, look));
        self.step(moved[0] - moved[1])
    }

    /// Where an ear in row `y` of either `side` stands out from the head: where
    /// the outline of the face passes.
    fn root(&self, side: f64, y: f64) -> DVec2 {
        let (mut low, mut high) = (0.0, 1.5);
        for _ in 0..30 {
            let x = f64::midpoint(low, high);
            let out = dvec2(side * x, y) - self.middle();
            if out.length() < self.edge(out).distance(self.middle()) {
                low = x;
            } else {
                high = x;
            }
        }
        dvec2(side * low, y)
    }

    /// Where the places of an ear go. It is flat, stands out from the head
    /// where the outline of the face passes its middle, and slips behind the
    /// cheek as the head turns that side away.
    pub fn ear(&self, ear: &Rect, look: Look) -> impl Fn(DVec2) -> DVec2 + use<'_> {
        let side = (ear.cx() - self.origin.x).signum();
        let root = self.root(side, (ear.cy() - self.origin.y) / self.unit);
        let [from, to] = [self.rest, look].map(|look| self.seen_at(root, look, On::Skin));
        let behind = |yaw: f64| EAR * (side * yaw).sin().max(0.0);
        let tucked = behind(look.yaw) - behind(self.rest.yaw);
        let made = self.hidden_ear.filter(|_| side * self.rest.yaw > 0.0);
        let tucked = made.map_or_else(
            // Behind the cheek, a drawn one has nothing to come out.
            || dvec2(side * tucked.max(0.0), 0.0),
            |made| {
                let turned = 1.0 - (look.yaw / self.rest.yaw).clamp(0.0, 1.0);
                dvec2(side * made.tuck * tucked, made.down * turned)
            },
        );
        let evened = self.even(look.yaw).filter(|_| made.is_none());
        let wider = evened.map_or(1.0, |(even, share)| {
            even.ears[usize::from(side > 0.0)].powf(share)
        });
        let width = self.ear_width(ear, look.yaw) * wider;
        move |p| {
            let across = (self.seen(p).x - from.x) * (width - 1.0);
            p + self.step(to - from - tucked + dvec2(across, 0.0))
        }
    }

    /// How wide a turn by `yaw` shows an ear, in shares of its drawn width.
    fn ear_width(&self, ear: &Rect, yaw: f64) -> f64 {
        let side = (ear.cx() - self.origin.x).signum();
        let out = (65.0 - 30.0 * ear.w() / ear.h())
            .clamp(25.0, 55.0)
            .to_radians();
        let width = |yaw: f64| (out + side * yaw).cos().max(0.2);
        (width(yaw) / width(self.rest.yaw)).clamp(0.3, 1.3)
    }

    /// The line of the jaw from the viewer's left to right: where each place of
    /// it is seen in the drawing and where it lies on the straight head.
    fn jaw(&self) -> Vec<(DVec2, DVec2)> {
        let at = linspace(-1.2, 1.2, 81).into_iter();
        let at = at.map(|angle| self.edge(way(angle)));
        let mut jaw: Vec<_> = at
            .map(|p| (self.seen_at(p, self.rest, On::Skin), p))
            .collect();
        jaw.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
        jaw
    }

    /// Where the shadow of the jaw goes: each column of it along with the piece
    /// of the jaw above. `longer` is how far it then falls below that, in
    /// shares of the drawn shadow.
    pub fn cast(&self, look: Look, longer: f64) -> impl Fn(DVec2) -> DVec2 + use<'_> {
        let (seen, moved): (Vec<_>, Vec<_>) = self
            .jaw()
            .into_iter()
            .map(|(seen, p)| (seen, self.seen_at(p, look, On::Skin) - seen))
            .unzip();
        let xs: Vec<_> = seen.iter().map(|p| p.x).collect();
        let [ys, right, down] = [
            seen.iter().map(|p| p.y).collect::<Vec<_>>(),
            moved.iter().map(|by| by.x).collect(),
            moved.iter().map(|by| by.y).collect(),
        ];
        move |p| {
            let q = self.seen(p);
            let [y, right, down] = [&ys, &right, &down].map(|of| interp(q.x, &xs, of));
            p + self.step(dvec2(right, down + (q.y - y) * (longer - 1.0)))
        }
    }

    /// The place of the jaw in the column of `p`.
    pub fn jaw_over(&self) -> impl Fn(DVec2) -> DVec2 + use<'_> {
        let (xs, ys): (Vec<_>, Vec<_>) = self.jaw().iter().map(|(p, _)| (p.x, p.y)).unzip();
        move |p| {
            let x = self.seen(p).x;
            self.canvas(dvec2(x, interp(x, &xs, &ys)))
        }
    }

    /// Where the chin goes, from the place the drawing has it.
    pub fn chin(&self, look: Look) -> DVec2 {
        let chin = dvec2(0.0, self.chin);
        self.step(self.seen_at(chin, look, On::Skin) - self.seen_at(chin, self.rest, On::Skin))
    }

    /// A mesh in rings around the middle of the face that reaches past every
    /// one of `places`. Its edges run along the outline, so that the jaw keeps
    /// a smooth line however it bends.
    pub fn mesh(&self, places: impl Iterator<Item = Place>) -> (Vec<DVec2>, Vec<Triangle>) {
        let corners = places.flat_map(|[x, y, w, h]| {
            [[0.0, 0.0], [w, 0.0], [0.0, h], [w, h]].map(|[right, down]| dvec2(x + right, y + down))
        });
        let far = corners.map(|p| {
            let at = self.straight_at(self.seen(p), On::Skin);
            at.distance(self.middle())
        });
        let ways: Vec<_> = (0..AROUND)
            .map(|j| way(2.0 * PI * j as f64 / AROUND as f64 - PI))
            .collect();
        let edges: Vec<_> = ways.iter().map(|&way| self.edge(way)).collect();
        let widest = edges.iter().map(|edge| edge.distance(self.middle()));
        let far = 1.01 * widest.chain(far).fold(0.0, f64::max);
        let rings = RINGS.iter().flat_map(|&share| {
            let edges = edges.iter();
            edges.map(move |edge| self.middle().lerp(*edge, share))
        });
        let points = std::iter::once(self.middle())
            .chain(rings)
            .chain(ways.iter().map(|&way| self.middle() + far * way));
        let verts = points.map(|p| self.canvas(self.seen_at(p, self.rest, On::Skin)));
        let next = |j: usize| (j + 1) % AROUND;
        let mut tris: Vec<Triangle> = (0..AROUND).map(|j| [0, 1 + j, 1 + next(j)]).collect();
        for ring in 0..RINGS.len() {
            for j in 0..AROUND {
                let (a, b) = (1 + ring * AROUND + j, 1 + ring * AROUND + next(j));
                let (c, d) = (a + AROUND, b + AROUND);
                tris.extend(if j % 2 == 1 {
                    [[a, c, d], [a, d, b]]
                } else {
                    [[a, c, b], [b, c, d]]
                });
            }
        }
        (verts.collect(), tris)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::build::tests::character;
    use crate::rig::frame::measure;

    const ON: [On; 6] = [
        On::Skin,
        On::Feature,
        On::Brow,
        On::Nose,
        On::Glasses,
        On::HeadSide,
    ];

    pub fn look(yaw: f64, pitch: f64) -> Look {
        Look {
            yaw: yaw.to_radians(),
            pitch: pitch.to_radians(),
        }
    }

    /// The upright fixture as if its drawing had the head turned by `yaw`.
    pub fn head(yaw: f64) -> (Skull, Anchors) {
        let stack = character();
        let mut anchors = measure(&stack).unwrap();
        anchors.facing = yaw.to_radians();
        let skull = Skull::of(&stack, &anchors);
        let skull = skull.with_features(&stack, stack.get("mouth"), &anchors);
        (skull, anchors)
    }

    pub fn places() -> impl Iterator<Item = DVec2> {
        let rows = (30..220).step_by(10);
        rows.flat_map(|y| {
            (90..=210)
                .step_by(10)
                .map(move |x| dvec2(x.into(), y.into()))
        })
    }

    #[test]
    fn nothing_moves_where_the_drawing_looks() {
        for yaw in [-20.0, 0.0, 30.0] {
            let (skull, anchors) = head(yaw);
            let rest = look(yaw, 0.0);
            let ear = skull.ear(&anchors.ears["l"], rest);
            let cast = skull.cast(rest, 1.0);
            assert_eq!(skull.chin(rest), DVec2::ZERO);
            for p in places() {
                let features = ON.map(|on| skull.turned(p, rest, on));
                let hair = [0.0, 1.0].map(|behind| skull.hair(p, rest, behind));
                let eyes = [false, true].map(|right| {
                    let brow = skull.brow(p, right, rest.yaw);
                    let [lids, iris] =
                        [Skull::lids, Skull::iris].map(|of| of(&skull, p, right, rest.yaw));
                    [brow, lids, iris]
                });
                let rest = [skull.nose(p, rest), skull.tail(p, rest), ear(p), cast(p)];
                let all = features
                    .iter()
                    .chain(&hair)
                    .chain(eyes.iter().flatten())
                    .chain(&rest);
                assert!(all.into_iter().all(|q| q.distance(p) < 1e-9), "{yaw} {p}");
            }
        }
    }

    #[test]
    fn a_turn_to_either_side_is_a_mirror_image() {
        let (skull, _) = head(0.0);
        let mirrored = |p: DVec2| dvec2(300.0 - p.x, p.y);
        for (yaw, pitch) in [(22.0, 0.0), (30.0, 12.0), (10.0, -12.0)] {
            let [right, left] = [look(yaw, pitch), look(-yaw, pitch)];
            for p in places() {
                let moves: [&dyn Fn(DVec2, Look) -> DVec2; 3] = [
                    &|p, look| skull.turned(p, look, On::Nose),
                    &|p, look| skull.turned(p, look, On::HeadSide),
                    &|p, look| skull.hair(p, look, 0.5),
                ];
                for moved in moves {
                    let apart = moved(p, right).distance(mirrored(moved(mirrored(p), left)));
                    assert!(apart < 0.4, "{yaw} {pitch} {p} {apart}");
                }
            }
        }
    }

    #[test]
    fn the_way_a_face_is_drawn_is_read_from_its_features() {
        // The same places as `frame::marks` looks for.
        let features = [
            (-0.75, Some(0.57)),
            (-0.30, Some(0.79)),
            (0.30, Some(0.79)),
            (0.75, Some(0.57)),
            (0.0, Some(1.14)),
            (0.0, Some(0.80)),
            (0.0, Some(0.72)),
            (-0.98, None),
            (0.98, None),
        ];
        for degrees in [-35.0, -18.0, 0.0, 8.0, 27.0] {
            let yaw = f64::to_radians(degrees);
            let drawn = |(side, depth): (f64, Option<f64>)| {
                let deep = depth.unwrap_or_else(|| rim(side.abs(), away(side, yaw), 1.0));
                Mark {
                    seen: 400.0 + 120.0 * (side * yaw.cos() + deep * yaw.sin()),
                    side,
                    depth,
                    weight: 1.0,
                }
            };
            let mut marks = features.map(drawn);
            for wrong in [0.0, 40.0] {
                // A nose drawn far off its place.
                marks[4].seen += wrong;
                let found = Facing::read(&marks);
                assert!((found.yaw - yaw).abs().to_degrees() < 2.1, "{found:?}");
                assert!((found.axis - 400.0).abs() < 4.0, "{found:?}");
                assert!((found.unit - 120.0).abs() < 4.0, "{found:?}");
            }
        }
    }

    #[test]
    fn the_mesh_reaches_past_its_sheets_and_no_pose_turns_a_triangle_over() {
        for yaw in [-20.0, 0.0, 30.0] {
            let (skull, _) = head(yaw);
            let place = [95.0, 25.0, 110.0, 140.0];
            let (verts, tris) = skull.mesh(std::iter::once(place));
            let area = |[i, j, k]: Triangle, of: &[DVec2]| (of[j] - of[i]).perp_dot(of[k] - of[i]);
            for p in places().filter(|p| (95.0..205.0).contains(&p.x) && p.y < 165.0) {
                let holds = |t: &Triangle| {
                    let around = [[t[0], t[1]], [t[1], t[2]], [t[2], t[0]]];
                    let side = |[i, j]: [usize; 2]| (verts[j] - verts[i]).perp_dot(p - verts[i]);
                    let sides = around.map(side);
                    sides.iter().all(|&s| s >= -1e-9) || sides.iter().all(|&s| s <= 1e-9)
                };
                assert!(tris.iter().any(holds), "{yaw} {p}");
            }
            for on in [On::Skin, On::HeadSide] {
                for (turn, nod) in [(-36.0, 12.0), (-20.0, -12.0), (0.0, 12.0), (36.0, -12.0)] {
                    let posed = verts.iter().map(|&p| skull.turned(p, look(turn, nod), on));
                    let posed: Vec<_> = posed.collect();
                    let kept = |&t: &Triangle| area(t, &posed) * area(t, &verts) > 0.0;
                    // A few at the very outline may, by next to nothing.
                    let over = tris.iter().filter(|t| !kept(t));
                    let over: f64 = over.map(|&t| area(t, &posed).abs()).sum();
                    assert!(over < 2.0, "{yaw} {on:?} {turn} {nod} {over}");
                }
            }
        }
    }

    #[test]
    fn an_ear_slips_behind_the_cheek_as_its_side_turns_away() {
        let (skull, anchors) = head(0.0);
        let ear = &anchors.ears["l"];
        let p = dvec2(ear.cx(), ear.cy());
        let cheek = dvec2(197.0, ear.cy());
        let out = |yaw: f64| {
            let look = look(yaw, 0.0);
            skull.ear(ear, look)(p).x - skull.turned(cheek, look, On::Skin).x
        };
        assert!(out(22.0) < out(0.0) - 2.0, "{} {}", out(22.0), out(0.0));
        assert!(out(-22.0) > out(22.0));
    }

    #[test]
    fn a_shadow_goes_with_the_jaw_above_it_and_falls_by_its_length() {
        let (skull, _) = head(0.0);
        let look = look(18.0, 8.0);
        let (over, moved) = (skull.jaw_over(), skull.cast(look, 1.0));
        let longer = skull.cast(look, 1.5);
        for x in [125.0, 150.0, 170.0] {
            let p = dvec2(x, 175.0);
            let jaw = over(p);
            assert!((jaw.x - x).abs() < 1e-9 && jaw.y < 162.0, "{jaw}");
            let by = moved(p) - p;
            assert!((moved(jaw) - jaw).distance(by) < 1e-6);
            assert!(
                by.distance(skull.turned(jaw, look, On::Skin) - jaw) < 0.5,
                "{x}"
            );
            let fall = [longer(p), moved(p)].map(|q| q.y - moved(jaw).y);
            assert!((fall[0] - 1.5 * fall[1]).abs() < 1e-6, "{fall:?}");
        }
    }
}
