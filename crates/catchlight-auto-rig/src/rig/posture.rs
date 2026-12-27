//! The posture of a body drawn in one piece.
//!
//! A map of its parts in flat colours says what each texel belongs to. From it
//! come the joints of the arms, what a hand rests on and the line the spine
//! bends along. The arms and what they hold are cut out of the drawing, each
//! with the paint it hid carried on beneath it. A lean then bends them at
//! their joints and leaves a resting hand where it is.

pub(super) mod cut;
mod ends;
mod limb;
pub(super) mod map;
mod outline;
mod seams;

use std::borrow::Cow;

use glam::{DVec2, dvec2};

pub use self::limb::{Hold, Limb, drape};
use self::map::{ARMS, CAPE, COVER, GRIPS, HELD, LEGS, LIMBS, REST, TORSO, UNDER};
use super::frame::Anchors;
use super::layers::{Layer, Stack};
use crate::grid::{Grid, Mask, Rgba8, Window};
use crate::ops::label::label;
use crate::ops::math::{lstsq, percentile, smoothstep};
use crate::ops::sample;
use crate::{Result, RigError};

/// The layers of the arms, of each hand with what it holds, and of two hands
/// that go together.
const NAMES: [&str; 2] = ["arm-l", "arm-r"];
const HANDS: [&str; 2] = ["grip-l", "grip-r"];
const BOTH: &str = "grip";
/// The layer of a cape that lies over an arm.
pub const CAPE_OVER: &str = "cape";

/// The line a body drawn in one piece bends along, from where it rests up to
/// its shoulders.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spine {
    pub base: DVec2,
    pub top: DVec2,
    /// The row that cuts the figure off above its hips, as a table does.
    pub edge: Option<f64>,
}

impl Spine {
    /// From the outline alone. A figure that goes on far below its face shows
    /// its legs.
    #[must_use]
    pub fn guess(middle: f64, chin: f64, face: f64, bottom: f64) -> Self {
        let legs = bottom > chin + 2.6 * face;
        let base = if legs {
            chin + 2.0 * face
        } else {
            bottom + BELOW * face
        };
        Self {
            base: dvec2(middle, base),
            top: dvec2(middle, chin + 0.5 * face),
            edge: (!legs).then_some(bottom),
        }
    }

    fn along(&self, y: f64) -> f64 {
        (self.base.y - y) / (self.base.y - self.top.y).max(1.0)
    }

    /// The share of a lean that the row at `y` takes: none where the body
    /// rests, all from the shoulders up, and even in between.
    #[must_use]
    pub fn share(&self, y: f64) -> f64 {
        let along = self.along(y).clamp(0.0, 1.0);
        0.4 * along + 0.6 * smoothstep(along)
    }

    #[must_use]
    pub fn middle(&self, y: f64) -> f64 {
        let along = self.along(y).clamp(0.0, 1.15);
        self.base.x + (self.top.x - self.base.x) * along
    }

    /// How far a row may rise or sink: the edge of a table hides the rest of
    /// the figure, so nothing may lift off it.
    #[must_use]
    pub fn lifts(&self, y: f64) -> f64 {
        let height = 0.3 * (self.base.y - self.top.y);
        self.edge
            .map_or(1.0, |edge| smoothstep((edge - y) / height))
    }
}

/// How far below a table's edge the hips are, in face heights.
const BELOW: f64 = 0.35;
/// The least width of drawn legs, in face heights.
const LEGS_WIDE: f64 = 0.25;
/// How far below the waistband the body rests.
const SEAT: f64 = 0.15;
/// How close two parts come where they touch, and along how much of their
/// outline, in face heights.
const TOUCH: f64 = 0.01;
const CONTACT: f64 = 0.03;
/// How far below a hand something has to be drawn for it to be held up by the
/// arm rather than rest, in face heights.
const BENEATH: f64 = 0.3;
/// The least share of the map's paint in one of its flat colours.
const KNOWN: f64 = 0.8;

/// Hands that hold something or each other, with what they hold: one rigid
/// piece.
#[derive(Debug, Clone, PartialEq)]
pub struct Grip {
    /// The layer that holds it.
    pub name: &'static str,
    pub hold: Hold,
}

#[derive(Debug, Clone)]
pub struct Posture {
    pub spine: Spine,
    pub limbs: Vec<Limb>,
    pub grips: Vec<Grip>,
    pieces: Grid<u8>,
    unit: f64,
}

/// Refuses a map that is not in the flat colours.
pub fn check(body: &Layer, map: &Rgba8) -> Result<()> {
    if map::known(body, map) < KNOWN {
        return Err(RigError::Source(format!(
            "the body parts of {} must be in the flat colours of the map",
            body.name
        )));
    }
    Ok(())
}

/// What `map` shows over `body`, transparent where it does not reach.
pub fn over<'a>(body: &Layer, map: &'a Layer) -> Cow<'a, Rgba8> {
    if body.place == map.place {
        return Cow::Borrowed(&map.image);
    }
    let (h, w) = body.image.shape();
    let shown = |y, x| map.pixel(body.centre(y, x)).unwrap_or_default();
    Cow::Owned(Grid::par_from_fn(h, w, shown))
}

/// One side's arm in the map.
struct Arm {
    joints: [DVec2; 3],
    width: f64,
    hand: Mask,
    centre: DVec2,
    rests: bool,
    propped: bool,
}

/// The part of the body around its arms.
struct View<'a> {
    body: &'a Layer,
    window: Window,
    labels: Grid<u8>,
    unit: f64,
    /// Whether legs are drawn.
    legs: bool,
    /// Where a shoulder is that a cape hides.
    shoulders: [Option<DVec2>; 2],
}

fn mean(points: &[DVec2]) -> Option<DVec2> {
    (!points.is_empty()).then(|| points.iter().sum::<DVec2>() / points.len() as f64)
}

/// The middle of the points farther from `from` than most.
fn far(points: &[DVec2], from: DVec2, percent: f64) -> Option<DVec2> {
    let away: Vec<f64> = points.iter().map(|p| p.distance(from)).collect();
    let limit = percentile(&away, percent);
    let kept = points.iter().zip(&away).filter(|&(_, &away)| away >= limit);
    mean(&kept.map(|(&p, _)| p).collect::<Vec<_>>())
}

impl View<'_> {
    fn canvas(&self, y: usize, x: usize) -> DVec2 {
        let at = dvec2((x + self.window.x0) as f64, (y + self.window.y0) as f64);
        self.body.to_canvas(at + 0.5)
    }

    fn mask(&self, label: u8) -> Mask {
        self.labels.map(|&found| found == label)
    }

    fn points(&self, mask: &Mask) -> Vec<DVec2> {
        let step = (0.006 * self.unit).ceil().max(1.0) as usize;
        let cells = mask
            .cells()
            .filter(|&(y, x, &set)| set && y.is_multiple_of(step) && x.is_multiple_of(step));
        cells.map(|(y, x, _)| self.canvas(y, x)).collect()
    }

    /// The middle of the border between two masks.
    fn border(&self, a: &Mask, b: &Mask) -> Option<DVec2> {
        let (h, w) = a.shape();
        let mut found = Vec::new();
        for y in 0..h.saturating_sub(1) {
            for x in 0..w.saturating_sub(1) {
                for next in [(y + 1, x), (y, x + 1)] {
                    if a[(y, x)] && b[next] || b[(y, x)] && a[next] {
                        found.push(self.canvas(y, x).midpoint(self.canvas(next.0, next.1)));
                    }
                }
            }
        }
        mean(&found)
    }

    /// The share of `mask`'s columns with other paint a little below it.
    /// Hands do not count.
    fn beneath(&self, mask: &Mask, columns: impl Fn(f64) -> bool) -> f64 {
        let hand = |label: u8| ARMS.iter().any(|&arm| label == arm + 2);
        let (mut all, mut held) = (0_usize, 0_usize);
        for x in 0..mask.w() {
            let Some(low) = (0..mask.h()).rfind(|&y| mask[(y, x)]) else {
                continue;
            };
            if !columns(self.canvas(low, x).x) {
                continue;
            }
            let from = low + 1 + (TOUCH * self.unit) as usize;
            let to = (low + (BENEATH * self.unit) as usize).min(mask.h());
            all += 1;
            held += usize::from((from..to).any(|y| {
                let label = self.labels[(y, x)];
                label > 0 && !hand(label)
            }));
        }
        held as f64 / all.max(1) as f64
    }

    fn arm(&self, side: usize) -> Option<Arm> {
        let [upper, fore, hand] = [0, 1, 2].map(|i| self.mask(ARMS[side] + i));
        let [u, f, h] = [&upper, &fore, &hand].map(|mask| self.points(mask));
        let (root, bend, wrist) = match (u.is_empty(), f.is_empty(), h.is_empty()) {
            (false, false, _) => {
                let bend = self
                    .border(&upper, &fore)
                    .or_else(|| Some(mean(&u)?.midpoint(mean(&f)?)))?;
                let wrist = self.border(&fore, &hand).or_else(|| far(&f, bend, 95.0))?;
                (&u, Some(bend), wrist)
            }
            (false, true, false) => (&u, None, self.border(&upper, &hand).or_else(|| mean(&h))?),
            (true, false, false) => (&f, None, self.border(&fore, &hand).or_else(|| mean(&h))?),
            _ => return None,
        };
        // The shoulder is a little inside the end of the upper arm.
        let from = bend.unwrap_or(wrist);
        let axis = (far(root, from, 90.0)? - from).normalize_or(DVec2::NEG_Y);
        let along: Vec<f64> = root.iter().map(|&p| (p - from).dot(axis)).collect();
        let top = percentile(&along, 98.0);
        let near = root.iter().zip(&along);
        let near = near.filter(|&(_, &t)| (0.80 * top..0.92 * top).contains(&t));
        let top = mean(&near.map(|(&p, _)| p).collect::<Vec<_>>())?;
        let (shoulder, elbow) = match self.shoulders[side] {
            Some(shoulder) => (shoulder, bend.unwrap_or(top)),
            None => (top, bend.unwrap_or_else(|| top.midpoint(wrist))),
        };
        let texel = self.body.texels_per_unit();
        let area = (upper.count() + fore.count()) as f64 / (texel.x * texel.y);
        let width = area / (top.distance(elbow) + elbow.distance(wrist)).max(1.0);
        let whole = upper.or(&fore).or(&hand);
        let end = if h.is_empty() { &whole } else { &hand };
        let rests = !self.legs && self.beneath(end, |_| true) < 0.35;
        let around = |x: f64| (x - elbow.x).abs() < 0.3 * width;
        Some(Arm {
            joints: [shoulder, elbow, wrist],
            width,
            centre: mean(&h).unwrap_or(wrist),
            propped: rests && self.beneath(&whole, around) < 0.35,
            hand: if h.is_empty() {
                Mask::new(hand.h(), hand.w(), false)
            } else {
                hand
            },
            rests,
        })
    }

    /// How many texels of `mask` come close to the field `away` is measured
    /// from, in face heights of outline.
    fn contact(&self, mask: &Mask, away: &Grid<f64>) -> f64 {
        let reach = TOUCH * self.unit;
        let near = mask.data().iter().zip(away.data());
        let near = near.filter(|&(&set, &away)| set && away <= reach).count();
        near as f64 / (reach * self.unit)
    }
}

/// The waistband's middle, where legs show below the body.
fn seat(body: &Layer, labels: &Grid<u8>, unit: f64) -> Option<DVec2> {
    let step = (0.015 * unit).ceil().max(1.0) as usize;
    let least = 0.05 * unit;
    let mut found = Vec::new();
    for x in (0..labels.w()).step_by(step) {
        let rows = |name: u8| (0..labels.h()).filter(move |&y| labels[(y, x)] == name);
        let Some(top) = rows(LEGS).next() else {
            continue;
        };
        if rows(LEGS).count() as f64 > least
            && rows(TORSO)
                .next_back()
                .is_some_and(|y| y as f64 > top as f64 - least)
        {
            found.push(body.to_canvas(dvec2(x as f64, top as f64) + 0.5));
        }
    }
    if ((found.len() * step) as f64) < LEGS_WIDE * unit {
        return None;
    }
    let rows: Vec<f64> = found.iter().map(|p| p.y).collect();
    let half = percentile(&rows, 50.0);
    let upper: Vec<f64> = found.iter().filter(|p| p.y <= half).map(|p| p.x).collect();
    Some(dvec2(percentile(&upper, 50.0), percentile(&rows, 35.0)))
}

/// The figure's shoulders, a little inside its outline.
fn shoulders(body: &Layer, labels: &Grid<u8>, a: &Anchors) -> [Option<DVec2>; 2] {
    let face = a.face.h();
    let y = a.chin_y + 0.5 * face;
    let row = body.to_texel(dvec2(0.0, y)).y.max(0.0) as usize;
    let drawn = |&x: &usize| row < labels.h() && labels[(row, x)] > 0;
    let at = |x: usize, inside: f64| {
        let edge = body.to_canvas(dvec2(x as f64, row as f64));
        dvec2(edge.x + inside * face, y)
    };
    [
        (0..labels.w()).rfind(drawn).map(|x| at(x, -0.2)),
        (0..labels.w()).find(drawn).map(|x| at(x, 0.2)),
    ]
}

/// How the torso's middle moves sideways from one row to the next.
fn slant(body: &Layer, labels: &Grid<u8>, [from, to]: [f64; 2]) -> f64 {
    let row = |y: f64| body.to_texel(dvec2(0.0, y)).y.max(0.0) as usize;
    let mut rows = Vec::new();
    for y in (row(from)..row(to).min(labels.h())).step_by(4) {
        let mut torso = (0..labels.w()).filter(|&x| labels[(y, x)] == TORSO);
        if let Some(left) = torso.next() {
            let right = torso.next_back().unwrap_or(left);
            rows.push(body.to_canvas(dvec2((left + right) as f64 / 2.0, y as f64) + 0.5));
        }
    }
    if rows.len() < 8 {
        return 0.0;
    }
    let a: Vec<[f64; 2]> = rows.iter().map(|p| [p.y, 1.0]).collect();
    let b: Vec<[f64; 1]> = rows.iter().map(|p| [p.x]).collect();
    lstsq(&a, &b)[0][0].clamp(-0.35, 0.35)
}

impl Posture {
    #[must_use]
    pub fn read(body: &Layer, map: &Rgba8, a: &Anchors) -> Self {
        let face = a.face.h();
        let unit = face * body.texels_per_unit().y;
        let (labels, seams) = map::read(body, map, unit);
        let covered = [0, 1].map(|side| map::covered(&labels, side));
        let seat = seat(body, &labels, unit);
        let shoulders = shoulders(body, &labels, a);
        let shoulders = [0, 1].map(|side| shoulders[side].filter(|_| covered[side]));
        let mut pieces = labels.map(|&label| match label {
            0 => 0,
            CAPE if covered.contains(&true) => COVER,
            _ => REST,
        });
        let arms = labels.map(|&label| label >= ARMS[0]).bounds();
        let window = arms.map(|arms| arms.grown((0.35 * unit) as usize, pieces.shape()));
        let (mut limbs, mut grips) = (Vec::new(), Vec::new());
        if let Some(window) = window {
            let view = View {
                body,
                window,
                labels: labels.crop(window),
                unit,
                legs: seat.is_some(),
                shoulders,
            };
            let mut near = pieces.crop(window);
            (limbs, grips) = arrange(&view, &mut near, face);
            if let Some(seams) = &seams {
                seams::layered(&mut near, &view.labels, &seams.white.crop(window), unit);
            }
            pieces.paste(window.y0, window.x0, &near);
            pieces = map::snapped(body, pieces, seams.as_ref(), map::SNAP, unit);
        }

        let bottom = labels.map(|&label| label > 0).bounds().map_or(0, |b| b.y1);
        let bottom = body.to_canvas(dvec2(0.0, bottom as f64)).y;
        let guess = Spine::guess(a.cx, a.chin_y, face, bottom);
        let shoulders: Vec<DVec2> = limbs.iter().map(|limb: &Limb| limb.joints[0]).collect();
        let mut top = mean(&shoulders).unwrap_or(guess.top);
        if limbs.len() < 2 {
            top.x = guess.top.x;
        }
        let edge = seat.is_none().then_some(bottom);
        let base = seat.map_or(bottom + BELOW * face, |seat| seat.y + SEAT * face);
        let base = base.max(top.y + 0.8 * face);
        let chest = [top.y + 0.1 * face, base.min(bottom).min(top.y + 1.2 * face)];
        let lean = slant(body, &labels, chest);
        Self {
            spine: Spine {
                base: dvec2(top.x + lean * (base - top.y), base),
                top,
                edge,
            },
            limbs,
            grips,
            pieces,
            unit,
        }
    }

    /// Replaces the body's layer with what is left of it and the pieces in
    /// front of it.
    pub fn cut(&self, stack: &mut Stack) {
        let Some(at) = stack.layers.iter().position(|layer| layer.name == "torso") else {
            return;
        };
        let there = map::present(&self.pieces);
        let mut names = vec![(REST, "torso".to_owned())];
        for limb in &self.limbs {
            let side = usize::from(limb.name == NAMES[1]);
            let [whole, front] = limb.layers();
            if there.contains(&UNDER[side]) {
                names.push((UNDER[side], whole));
                names.push((LIMBS[side], front));
            } else {
                names.push((LIMBS[side], whole));
            }
        }
        for grip in &self.grips {
            // Joined hands are in the first grip.
            let side = usize::from(grip.name == HANDS[1]);
            names.push((GRIPS[side], grip.name.to_owned()));
        }
        if names.len() == 1 {
            return;
        }
        if there.contains(&COVER) {
            names.push((COVER, CAPE_OVER.to_owned()));
        }
        names.sort();
        let names: Vec<_> = names
            .iter()
            .map(|(piece, name)| (*piece, &**name))
            .collect();
        let sleeves = [LIMBS[0], LIMBS[1], COVER];
        // It may have been painted anew since, on more texels or fewer.
        let ((rows, columns), (h, w)) = (self.pieces.shape(), stack.layers[at].image.shape());
        let label = |y, x| self.pieces[(y * rows / h, x * columns / w)];
        let pieces = Grid::from_fn(h, w, label);
        let unit = self.unit * (h as f64 / rows as f64);
        let cut = cut::cut(&stack.layers[at], &pieces, &names, &sleeves, unit);
        let mut layers = std::mem::take(&mut stack.layers);
        layers.splice(at..=at, cut);
        *stack = Stack::new(stack.world, layers);
    }
}

/// The arms and the hands that hold something or each other, each given its
/// texels in `pieces`.
fn arrange(view: &View<'_>, pieces: &mut Grid<u8>, face: f64) -> (Vec<Limb>, Vec<Grip>) {
    let arms = [view.arm(0), view.arm(1)];
    let away = |mask: &Mask| {
        if mask.any() {
            sample::distance(&mask.not())
        } else {
            Grid::new(mask.h(), mask.w(), f64::INFINITY)
        }
    };
    let on_legs = away(&view.mask(LEGS));
    let hands = arms
        .each_ref()
        .map(|arm| arm.as_ref().map(|arm| away(&arm.hand)));
    let mut rests = arms.each_ref().map(|arm| {
        arm.as_ref()
            .is_some_and(|arm| arm.rests || view.contact(&arm.hand, &on_legs) > CONTACT)
    });
    let mut joined = arms[0]
        .as_ref()
        .zip(hands[1].as_ref())
        .is_some_and(|(arm, other)| view.contact(&arm.hand, other) > CONTACT);
    let mut things = Vec::new();
    let found = label(&view.mask(HELD), false);
    for id in 1..=found.count {
        let thing = found.mask(id);
        let by = hands.each_ref().map(|hand| {
            hand.as_ref()
                .is_some_and(|hand| view.contact(&thing, hand) > CONTACT)
        });
        if by == [false; 2] {
            continue;
        }
        joined |= by == [true; 2];
        if view.contact(&thing, &on_legs) > 4.0 * CONTACT {
            for (rests, by) in rests.iter_mut().zip(by) {
                *rests |= by;
            }
        }
        things.push((thing, by));
    }
    let gripping = [0, 1].map(|side| joined || things.iter().any(|(_, by)| by[side]));
    let grip = |side: usize| GRIPS[if joined { 0 } else { side }];
    for (piece, &label) in pieces.data_mut().iter_mut().zip(view.labels.data()) {
        if let Some(side) = map::side(label).filter(|&side| arms[side].is_some()) {
            let hand = label == ARMS[side] + 2 && gripping[side];
            *piece = if hand { grip(side) } else { LIMBS[side] };
        }
    }
    for (thing, by) in &things {
        pieces.fill_where(thing, grip(usize::from(!by[0])));
    }

    if joined {
        rests = [rests[0] || rests[1]; 2];
    }
    let centres = arms
        .each_ref()
        .map(|arm| arm.as_ref().map(|arm| arm.centre));
    let holds = [0, 1].map(|side| {
        let other = centres[1 - side].filter(|_| joined);
        match centres[side] {
            Some(own) if !rests[side] => Hold::Body(other.map_or(own, |other| own.midpoint(other))),
            _ => Hold::Still,
        }
    });
    let grips = if joined {
        vec![Grip {
            name: BOTH,
            hold: holds[0],
        }]
    } else {
        let sides = (0..2).filter(|&side| gripping[side]);
        sides
            .map(|side| Grip {
                name: HANDS[side],
                hold: holds[side],
            })
            .collect()
    };
    let limbs = arms.into_iter().enumerate().filter_map(|(side, arm)| {
        let arm = arm?;
        Some(Limb {
            name: NAMES[side],
            joints: arm.joints,
            width: arm.width,
            hold: holds[side],
            propped: arm.propped,
            face,
        })
    });
    (limbs.collect(), grips)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::rig::body::{Body, Lean, Role};
    use crate::rig::frame::{measure, tests::portrait};

    /// A figure below the portrait's head, each part as the colour of the
    /// map, the paint, and a test for the points it covers.
    pub type Shape = ([u8; 3], [u8; 3], Box<dyn Fn(DVec2) -> bool>);

    /// The torso layer's top left corner, and its texels per unit.
    const CORNER: DVec2 = DVec2::new(50.0, 160.0);
    const SCALE: usize = 2;

    fn boxed(x: f64, y: f64, w: f64, h: f64) -> Box<dyn Fn(DVec2) -> bool> {
        Box::new(move |p| (x..x + w).contains(&p.x) && (y..y + h).contains(&p.y))
    }

    fn bone(a: DVec2, b: DVec2, width: f64) -> Box<dyn Fn(DVec2) -> bool> {
        Box::new(move |p| {
            let t = ((p - a).dot(b - a) / a.distance_squared(b)).clamp(0.0, 1.0);
            p.distance(a.lerp(b, t)) < width / 2.0
        })
    }

    /// The shoulder, the elbow, the wrist and the fingertips of the arm on the
    /// picture's right. The other one mirrors it.
    pub const ARM: [DVec2; 4] = [
        DVec2::new(196.0, 192.0),
        DVec2::new(212.0, 255.0),
        DVec2::new(178.0, 296.0),
        DVec2::new(164.0, 304.0),
    ];

    const COLOURS: [[[u8; 3]; 3]; 2] = [
        [[0, 128, 0], [0, 255, 0], [0, 255, 255]],
        [[255, 0, 0], [255, 128, 0], [255, 255, 0]],
    ];

    pub fn arms(joints: [DVec2; 4]) -> Vec<Shape> {
        let mut shapes: Vec<Shape> = Vec::new();
        for (side, colours) in COLOURS.into_iter().enumerate() {
            let at = joints.map(|p| dvec2(if side == 0 { p.x } else { 300.0 - p.x }, p.y));
            for (i, colour) in colours.into_iter().enumerate() {
                let paint = [[230, 214, 180], [224, 206, 170], [244, 200, 180]][i];
                shapes.push((colour, paint, bone(at[i], at[i + 1], 22.0)));
            }
        }
        shapes
    }

    pub fn trunk(bottom: f64) -> Shape {
        (
            [0, 0, 255],
            [190, 70, 60],
            boxed(106.0, 166.0, 88.0, bottom - 166.0),
        )
    }

    pub fn lap() -> Shape {
        (
            [128, 128, 128],
            [70, 80, 150],
            boxed(96.0, 284.0, 108.0, 100.0),
        )
    }

    /// The torso's layer and its map. A later shape hides the ones before it.
    pub fn draw(shapes: &[Shape]) -> (Layer, Rgba8) {
        let (h, w) = (240, 200);
        let paint = |of: fn(&Shape) -> [u8; 3], none: [u8; 4]| {
            Rgba8::from_fn(h * SCALE, w * SCALE, |y, x| {
                let p = CORNER + (dvec2(x as f64, y as f64) + 0.5) / SCALE as f64;
                let shape = shapes.iter().rfind(|(.., covers)| covers(p));
                shape.map_or(none, |shape| {
                    let [r, g, b] = of(shape);
                    [r, g, b, 255]
                })
            })
        };
        let place = [CORNER.x, CORNER.y, w as f64, h as f64];
        let image = paint(|shape| shape.1, [0; 4]);
        let map = paint(|shape| shape.0, [255, 0, 255, 255]);
        (Layer::new("torso", place, image), map)
    }

    fn seated() -> Vec<Shape> {
        let mut shapes = vec![trunk(300.0), lap()];
        shapes.extend(arms(ARM));
        shapes
    }

    /// Such a figure, with a line of that colour in the map where the chest
    /// meets the upper arm on the picture's right, down to the row at `end`.
    fn lined(colour: [u8; 3], end: f64) -> Vec<Shape> {
        let mut shapes = seated();
        let [inside, around] = [19.0, 25.0].map(|width| bone(ARM[0], ARM[1], width));
        let line = move |p: DVec2| p.x < 194.0 && p.y < end && around(p) && !inside(p);
        shapes.push((colour, [60, 40, 40], Box::new(line)));
        shapes
    }

    /// The portrait's head on that body.
    pub fn figure(torso: &Layer) -> Stack {
        let mut stack = portrait();
        let body = |layer: &Layer| matches!(&*layer.name, "torso" | "pelvis");
        stack.layers.retain(|layer| !body(layer));
        stack.layers.insert(1, torso.clone());
        Stack::new(stack.world, stack.layers)
    }

    fn read(shapes: &[Shape]) -> (Posture, Stack) {
        let (torso, map) = draw(shapes);
        let stack = figure(&torso);
        let anchors = measure(&stack).unwrap();
        check(&torso, &map).unwrap();
        (Posture::read(&torso, &map, &anchors), stack)
    }

    fn near(a: DVec2, b: DVec2, within: f64) {
        assert!(a.distance(b) < within, "{a} is not near {b}");
    }

    fn cut(shapes: &[Shape]) -> (Stack, Vec<String>) {
        let (posture, mut stack) = read(shapes);
        posture.cut(&mut stack);
        let cut = |name: &str| {
            ["torso", "arm-", "grip", "cape"]
                .iter()
                .any(|p| name.starts_with(p))
        };
        let names = stack.layers.iter().map(|l| l.name.clone());
        let names = names.filter(|name| cut(name)).collect();
        (stack, names)
    }

    #[test]
    fn hands_in_a_lap_stay_while_the_arms_bend_at_their_joints() {
        let (posture, stack) = read(&seated());
        let [left, right] = [&posture.limbs[0], &posture.limbs[1]];
        assert_eq!((left.name, right.name), ("arm-l", "arm-r"));
        for (limb, mirror) in [(left, false), (right, true)] {
            assert_eq!(limb.hold, Hold::Still);
            for (joint, drawn) in limb.joints.into_iter().zip(ARM) {
                let x = if mirror { 300.0 - drawn.x } else { drawn.x };
                near(joint, dvec2(x, drawn.y), 14.0);
            }
        }
        let face = stack.piece("face").unwrap().place[3];
        assert_eq!(posture.spine.edge, None);
        assert!((posture.spine.base.y - (284.0 + SEAT * face)).abs() < 4.0);

        let anchors = measure(&stack).unwrap();
        let spine = Some(posture.spine);
        let body = Body::posed_as(&anchors, &stack, &Default::default(), spine);
        let lean = Lean {
            roll: 8.0,
            ..Lean::default()
        };
        let torso = |points: &[DVec2]| body.posed(points, lean, Role::Torso);
        let [shoulder, elbow, wrist] = left.joints;
        let tip = wrist + (ARM[3] - ARM[2]);
        let moved = left.follow(&[shoulder, elbow, tip], torso);
        near(moved[2], tip, 1e-9);
        let along = torso(&[shoulder, elbow, tip]);
        near(moved[0], along[0], 1.5);
        assert!(moved[0].distance(shoulder) > 6.0);
        // The elbow goes part of the way.
        let part = moved[1].distance(elbow) / along[0].distance(shoulder);
        assert!((0.2..0.9).contains(&part), "{part}");
        let rest = left.follow(&[shoulder, elbow, tip], <[DVec2]>::to_vec);
        for (rest, p) in rest.into_iter().zip([shoulder, elbow, tip]) {
            near(rest, p, 1e-9);
        }
    }

    /// Checks that the pieces show the drawing at rest.
    fn together(torso: &Layer, stack: &Stack, names: &[String]) {
        let (h, w) = torso.alpha.shape();
        let mut page = Rgba8::new(h, w, [0; 4]);
        for name in names {
            let layer = stack.piece(name).unwrap();
            let at = torso.to_texel(dvec2(layer.place[0], layer.place[1]));
            let at = (at.y.round() as usize, at.x.round() as usize);
            crate::ops::pil::alpha_composite(&mut page, &layer.image, at);
        }
        for (y, x, &drawn) in torso.image.cells() {
            let made = page[(y, x)];
            let off = (0..4).map(|c| made[c].abs_diff(drawn[c])).max();
            assert!(off <= Some(2) || drawn[3] == 0 && made[3] == 0, "{made:?}");
        }
    }

    #[test]
    fn the_pieces_lie_together_as_the_drawing_and_go_on_under_each_other() {
        let (torso, _) = draw(&seated());
        let (stack, names) = cut(&seated());
        assert_eq!(names, ["torso", "arm-l", "arm-r"]);
        together(&torso, &stack, &names);
        // The chest goes on under the arm in its own colour, and ends where its
        // side would.
        let chest = |x: f64, y: f64| {
            let at = torso.to_texel(dvec2(x, y));
            stack.piece("torso").unwrap().image[(at.y as usize, at.x as usize)]
        };
        for y in [200.0, 205.0, 210.0] {
            let paint = chest(192.0, y);
            assert!(paint[3] > 200 && paint[0].abs_diff(190) < 30, "{paint:?}");
            assert_eq!(chest(199.0, y)[3], 0);
        }
    }

    fn shown(stack: &Stack, name: &str, x: f64, y: f64) -> Option<[u8; 4]> {
        let pixel = stack.piece(name).unwrap().pixel(dvec2(x, y));
        pixel.filter(|pixel| pixel[3] > 200)
    }

    #[test]
    fn a_line_in_the_map_says_whether_the_chest_or_the_arm_lies_in_front() {
        let (_, names) = cut(&lined([0; 3], 240.0));
        assert_eq!(names, ["torso", "arm-l", "arm-r"]);

        let covered = lined([255; 3], 240.0);
        let (torso, _) = draw(&covered);
        let (stack, names) = cut(&covered);
        assert_eq!(names, ["arm-l", "torso", "arm-l-front", "arm-r"]);
        together(&torso, &stack, &names);
        // The sleeve goes on under the chest, which ends at its own outline.
        for (y, outside) in [(195.0, 189.0), (205.0, 192.0), (215.0, 195.0)] {
            let sleeve = shown(&stack, "arm-l", outside - 9.0, y).unwrap();
            assert!(sleeve[2].abs_diff(180) < 40, "{sleeve:?}");
            assert_eq!(shown(&stack, "torso", outside, y), None);
        }
        // The forearm stays in front of the lap.
        assert_eq!(shown(&stack, "arm-l", 190.0, 282.0), None);
        assert!(shown(&stack, "arm-l-front", 190.0, 282.0).is_some());
    }

    #[test]
    fn an_arm_that_comes_out_from_under_the_chest_leaves_no_hole_there() {
        let mut partly = lined([255; 3], 216.0);
        partly[0].2 = boxed(94.0, 166.0, 112.0, 134.0);
        let (torso, _) = draw(&partly);
        let (stack, names) = cut(&partly);
        assert_eq!(names, ["arm-l", "torso", "arm-l-front", "arm-r"]);
        together(&torso, &stack, &names);
        assert!(shown(&stack, "arm-l", 194.0, 205.0).is_some());
        assert!(shown(&stack, "arm-l-front", 198.0, 228.0).is_some());
        for (x, y) in [(186.0, 210.0), (188.0, 220.0), (190.0, 230.0)] {
            assert!(shown(&stack, "arm-l", x, y).is_some(), "{x} {y}");
        }
    }

    #[test]
    fn a_hand_that_nothing_holds_up_rests_on_the_edge_that_cuts_the_figure_off() {
        let mut shapes = vec![trunk(300.0)];
        let at_table = ARM.map(|p| dvec2(p.x + 20.0, p.y - 3.0));
        shapes.extend(arms(at_table));
        let (posture, _) = read(&shapes);
        assert!(posture.limbs.iter().all(|limb| limb.hold == Hold::Still));
        let edge = posture.spine.edge.unwrap();
        assert!((edge - 312.0).abs() < 2.0, "{edge}");
        assert_eq!(posture.spine.lifts(edge), 0.0);
        assert_eq!(posture.spine.lifts(posture.spine.top.y), 1.0);
        assert_eq!(posture.spine.share(posture.spine.base.y), 0.0);
        assert_eq!(posture.spine.share(posture.spine.top.y), 1.0);
    }

    #[test]
    fn hands_around_a_thing_carry_it_with_the_body_as_one_piece() {
        let raised = [ARM[0], ARM[1], dvec2(186.0, 246.0), dvec2(168.0, 240.0)];
        let mut shapes = vec![trunk(300.0), lap()];
        let book = ([0, 0, 0], [110, 60, 30], boxed(134.0, 222.0, 32.0, 36.0));
        shapes.push(book);
        shapes.extend(arms(raised));
        let (posture, _) = read(&shapes);
        assert_eq!(posture.grips.len(), 1);
        let Hold::Body(at) = posture.grips[0].hold else {
            panic!("the hands rest");
        };
        near(at, dvec2(150.0, 243.0), 6.0);
        assert!(posture.limbs.iter().all(|limb| limb.hold == Hold::Body(at)));
        assert_eq!(cut(&shapes).1, ["torso", "arm-l", "arm-r", "grip"]);

        // The same book on the lap keeps the hands there.
        let mut shapes = vec![trunk(300.0), lap()];
        shapes.push(([0, 0, 0], [110, 60, 30], boxed(120.0, 296.0, 60.0, 30.0)));
        shapes.extend(arms(ARM));
        let (posture, _) = read(&shapes);
        assert_eq!(posture.grips[0].hold, Hold::Still);
    }

    #[test]
    fn a_cape_lies_over_the_arms_and_hides_the_shoulders() {
        let mut shapes = seated();
        shapes.push(([140, 70, 20], [40, 90, 60], boxed(84.0, 176.0, 132.0, 40.0)));
        let (posture, _) = read(&shapes);
        for (limb, x) in posture.limbs.iter().zip([216.0_f64, 84.0]) {
            let inside = 0.2 * 119.0;
            near(
                limb.joints[0],
                dvec2(x + (150.0_f64 - x).signum() * inside, 219.0),
                3.0,
            );
        }
        assert_eq!(cut(&shapes).1, ["torso", "arm-l", "arm-r", "cape"]);
    }

    #[test]
    fn a_map_in_other_colours_is_refused() {
        let (torso, map) = draw(&seated());
        assert!(check(&torso, &map).is_ok());
        let grey = map.map(|&[r, ..]| [r / 2 + 30, r / 2 + 60, r / 2, 255]);
        assert!(check(&torso, &grey).is_err());
    }
}
