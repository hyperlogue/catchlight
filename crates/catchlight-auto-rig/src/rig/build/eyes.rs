//! The eyes and the brows.

use std::collections::BTreeMap;
use std::sync::Arc;

use catchlight_extension_humanoid::HeadGaze;
use glam::dvec2;

use super::face::FACE_TAGS;
use super::turn::{PITCH_KEYS, aligned};
use super::{Builder, ENDS, HEAD_PITCH, HEAD_YAW, Rig, UNIT, nodes};
use crate::error::{Result, RigError};
use crate::ops::math::{interp, linspace, median, smoothstep};
use crate::rig::expr::{self, Closure, Profile};
use crate::rig::eyelid::{self, Slit};
use crate::rig::fields;
use crate::rig::frame::{Eye, Roll};
use crate::rig::gaze_rotation::{self, Aperture, Course, Disc, FULL};
use crate::rig::layers::{FACE_OUT, Layer, Rect, SOLID, Stack};
use crate::rig::parts::{Detail, band_mesh, row_mesh};
use crate::rig::skull::{Look, On};
use crate::rig::tree::{Axis, Deform, Fade, Group, Node, Param, Part};

const LIDS: [(&str, f64, f64, bool); 4] = [
    ("eye-aperture", 0.0, 1.0, false),
    ("eyelash-shadow", 0.88, 1.0, true),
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

fn gaze_param(side: &str, axis: &str) -> Param {
    param(format!("eye_{}_gaze_{axis}", long(side)), -1.0, 1.0, 0.0)
}

fn brow_inner(side: &str) -> Param {
    param(format!("brow_{}_inner_height", long(side)), -1.0, 1.0, 0.0)
}

pub(super) fn cheek_raise(side: &str) -> Param {
    param(format!("cheek_{}_raise", long(side)), 0.0, 1.0, 0.0)
}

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
        // The open lash stays solid over the eye until that is all but shut
        // and the closed one lies there. The crease can change earlier, while
        // there is still room above the open lash.
        if lash && closed {
            let axis = self.axis(&[0.0, 0.1, 0.13, 0.16, LASH_HANDOFF, 1.0]);
            Fade::new(axis, |v| smoothstep((LASH_HANDOFF - v[0]) / 0.09))
        } else if lash {
            let axis = self.axis(&[0.0, 0.02, 0.04, 0.06, 1.0]);
            Fade::new(axis, |v| smoothstep(v[0] / 0.06))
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
        squash: f64,
        share: f64,
    ) -> Deform<'a> {
        if let (Some(from), Some(to)) = (&drawn, target) {
            let from = from.clone();
            return aligned(self.roll, self.axis(&UNIT), move |p, v| {
                let by = to.centre_at(p.x) - from.centre_at(p.x);
                dvec2(p.x, p.y + by * (1.0 - v[0]))
            });
        }
        let closure = self.closure.clone();
        Deform::aligned(self.roll, self.axis(&UNIT), move |points, v| {
            let closed = expr::blink(points, &closure, drawn.as_ref(), squash, share);
            let moved = points.iter().zip(closed);
            moved
                .map(|(p, shut)| p + (shut - p) * (1.0 - v[0]))
                .collect()
        })
    }

    /// Bends a lash at the edges of the `slit` that it frames and a stroke, twice
    /// `core` thick, off them.
    fn framing(&self, part: &mut Part<'_>, slit: &Slit, core: f64) {
        let bounds = part.bounds(&self.roll);
        let xs = linspace(bounds.x0, bounds.x1, 129);
        let rows = |x| {
            let [top, bottom, ..] = slit.at(x);
            let (above, below) = (top - 2.0 * core, bottom + 2.0 * core);
            [bounds.y0, above, top, bottom, below, bounds.y1].map(|y| y.clamp(bounds.y0, bounds.y1))
        };
        let ys: Vec<Vec<f64>> = (0..6)
            .map(|row| xs.iter().map(|&x| rows(x)[row]).collect())
            .collect();
        part.mesh = row_mesh(part.layer, &self.roll, &xs, &ys);
    }

    /// Closes a lash with the `slit` it frames, which shuts to a line. Both
    /// halves of one move alike, so that where they were cut does not show.
    /// Shut, a stroke as thick as `weight` says covers the line.
    fn lash(&self, slit: Arc<Slit>, core: f64, weight: f64) -> Deform<'a> {
        let closure = self.closure.clone();
        let axis = self.axis(&[0.0, 0.05, 0.1, 0.2, 0.35, 1.0]);
        self.squinted(aligned(self.roll, axis, move |p, v| {
            let [top, bottom, lap, ink] = slit.at(p.x);
            let line = |y: f64| y * v[0] + closure.y(p.x) * (1.0 - v[0]);
            let inside = ((p.y - top) / (bottom - top).max(1e-6)).clamp(0.0, 1.0);
            let open = smoothstep(v[0] / 0.35);
            // What stands far off folds away as the eye shuts, and so does what
            // hangs under it.
            let [above, below] = [weight, 0.25].map(|shut| shut + (1.0 - shut) * open);
            let off = |by: f64| {
                let near = by.clamp(0.0, 2.0 * core);
                near + (by.max(0.0) - near) * v[0].max(0.2)
            };
            let covers = core * above * (1.0 - open);
            // It stays as far over the eye as it is drawn, and its upper edge
            // stays above that of the eye.
            let over = lap.min(0.5 * core) * (1.0 - v[0]);
            let most = (above * ink.min(2.0 * core) - lap * v[0]).max(0.0);
            let upper = (line(top) + over).min(line(bottom)) + covers;
            let upper = upper.min(line(top) + most);
            // The lower half stays on the edge of the eye until the lids meet.
            let apart = smoothstep((line(bottom) + covers - upper) / (2.0 * covers).max(1e-6));
            let lower = line(bottom) + covers * (1.0 - apart);
            let y = upper + (lower - upper) * inside;
            dvec2(p.x, y - above * off(top - p.y) + below * off(p.y - bottom))
        }))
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

/// Where the iris of an eye lies for each turn of the head and each gaze.
#[derive(Debug, Clone, Copy)]
struct Sight {
    right: bool,
    region: Rect,
    /// From where it is drawn.
    own: Course,
    /// From where it lies as the head faces the viewer, and where the eyes look
    /// in the drawing, if both eyes are alike there.
    ahead: Option<(Course, f64)>,
    /// How far each degree takes it up.
    rise: f64,
}

impl Sight {
    fn of(rig: &Rig, right: bool, eye: &Eye, iris: &Rect) -> Self {
        let [a, b] = eye.corners.map(|p| p.x);
        let (left, width) = (a.min(b), (b - a).abs());
        let (gaze, rise) = (rig.tuning.gaze_x, rig.tuning.gaze_y);
        let ahead = rig.skull.ahead(right, gaze);
        let pace = ahead.map_or(gaze / FULL * width, |(course, _)| course.pace);
        Self {
            right,
            region: iris.pad(0.14, 0.0),
            own: Course {
                at: iris.cx() - left - 0.5 * width,
                reach: 0.5 * (width - iris.w()).max(0.0),
                pace,
            },
            ahead,
            rise: rise / FULL * eye.opening.h(),
        }
    }

    /// How far to the viewer's right it goes from where [`Skull::iris`] has it.
    ///
    /// [`Skull::iris`]: crate::rig::skull::Skull::iris
    fn across(&self, rig: &Rig, yaw: f64, gaze: f64) -> f64 {
        let gaze = FULL * gaze;
        let own = self.own.by(gaze - (yaw - rig.anchors.facing).to_degrees());
        self.ahead.map_or(own, |(ahead, looks)| {
            let ahead = ahead.by(looks + gaze - yaw.to_degrees());
            own + (ahead - own) * rig.skull.evened(yaw)
        })
    }

    /// How much farther to the side a place at `x` lies with the head turned.
    fn wider(&self, rig: &Rig, x: f64, yaw: f64) -> f64 {
        // As far as the front evens the face, the turn counts from there.
        let turned = |yaw| rig.turned(Look { yaw, pitch: 0.0 });
        let turn = turned(yaw) - rig.skull.evened(yaw) * turned(0.0);
        let far = (self.region.cx() - rig.anchors.cx) * turn > 0.0;
        fields::iris_widens(&self.region, x, far, turn, &rig.tuning)
    }

    /// How far a full gaze takes it to the viewer's left, right, down and up.
    fn reach(&self) -> [[f64; 2]; 2] {
        [
            [-self.own.by(-FULL), self.own.by(FULL)],
            [self.rise * FULL; 2],
        ]
    }
}

impl Rig {
    /// Where the head points at both ends of its turn and of its nod, from where
    /// it is drawn to.
    pub(crate) fn head_gaze(&self) -> HeadGaze {
        let ends = |axis: usize, param: &Param| {
            [param.min, param.max].map(|end| {
                let mut keys = [0.0; 2];
                keys[axis] = end;
                let look = self.look(&keys);
                let turn = [look.yaw - self.anchors.facing, look.pitch][axis];
                (turn.to_degrees() / FULL) as f32
            })
        };
        HeadGaze {
            yaw: ends(0, &HEAD_YAW),
            pitch: ends(1, &HEAD_PITCH),
        }
    }
}

impl<'a> Builder<'a> {
    pub(super) fn eye(
        &mut self,
        side: &'static str,
        skin: &mut [Node<'a>],
    ) -> Result<Option<Group<'a>>> {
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

        let irises = eye.iris.map(|iris| {
            let sight = Sight::of(self.rig, side == "l", eye, &iris);
            self.irises(&lids, sight, &mut members, skin)
        });
        members.sort_by_key(|part| part.layer.rank);
        let (rig, right) = (self.rig, side == "l");
        let alike = Deform::each([rig.yaw_axis()], move |p, v| {
            rig.skull.lids(p, right, rig.look(&[v[0], 0.0]).yaw)
        });
        let name = format!("Lids {}", side.to_uppercase());
        let mut children = vec![Group::new(name, [alike], (16, 10), nodes(members)).into()];
        children.extend(nodes(irises.unwrap_or_default()));
        let name = format!("Eye {}", side.to_uppercase());
        Ok(Some(self.feature_group(
            On::Feature,
            name,
            (4, 3),
            children,
        )))
    }

    fn lids(&mut self, lids: &Lids<'a>) -> Result<Vec<Part<'a>>> {
        let side = lids.side;
        let mut members = Vec::new();
        for (kind, squash, share, fades) in LIDS {
            let closed = CLOSED_ART.iter().find(|(open, _)| *open == kind);
            let closed = closed.and_then(|(_, closed)| lids.get(closed));
            for mut part in self.take_side(Detail::Feature, &[kind], side) {
                let drawn = lids.profile(part.layer);
                if let Some(drawn) = drawn.as_ref().filter(|_| kind == "eye-aperture") {
                    lids.band(&mut part, 128, [1, 3, 1], |x| {
                        (drawn.top_at(x), drawn.bottom_at(x))
                    });
                }
                let target = closed.and_then(|layer| lids.profile(layer));
                let closing = lids.closing(drawn, target, squash, share);
                part.deforms.push(lids.squinted(closing));
                if closed.is_some() {
                    part.fades.push(lids.handoff(false, false));
                } else if fades {
                    part.fades.push(lids.fade());
                }
                members.push(part);
            }
        }
        let opening = lids.get("eye-aperture").or_else(|| lids.get("eyewhite"));
        let lashes = ["eyelash", "eyelash-bottom"].map(|kind| lids.get(kind));
        let lashes: Vec<_> = lashes.into_iter().flatten().collect();
        let slit = opening.and_then(|layer| Slit::of(layer, &lashes, &lids.roll).map(Arc::new));
        let shut = lids.get("eyelash-closed").is_some();
        let stroke = lashes.first().and_then(|lash| lids.profile(lash));
        let core = stroke.map(|stroke| lids.core(&stroke));
        for mut part in self.take_side(Detail::Feature, &["eyelash", "eyelash-bottom"], side) {
            let lower = part.layer.motion_tag().starts_with("eyelash-bottom");
            if let (Some(core), Some(slit)) = (core, &slit) {
                lids.framing(&mut part, slit, core);
                let weight = if shut { 0.25 } else { 0.88 };
                part.deforms.push(lids.lash(Arc::clone(slit), core, weight));
            } else {
                // The lashes of an eye drawn all but shut leave no edges to ride.
                let (squash, share) = if lower { (1.0, 0.6) } else { (0.88, 1.0) };
                let target = lids.get("eyelash-closed").filter(|_| !lower);
                let target = target.and_then(|layer| lids.profile(layer));
                let closing = lids.closing(lids.profile(part.layer), target, squash, share);
                part.deforms.push(lids.squinted(closing));
            }
            if lower {
                // By then the upper lash has come down over it.
                let axis = lids.axis(&[0.0, 0.08, 0.16, 0.24, 0.32, 1.0]);
                part.fades
                    .push(Fade::new(axis, |v| smoothstep((v[0] - 0.08) / 0.24)));
            } else if shut {
                part.fades.push(lids.handoff(true, false));
            }
            members.push(part);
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

    /// Each iris moves on two grids that have no slider in common, one for each
    /// way across the eye, and each holds where it lies in full.
    fn irises(
        &mut self,
        lids: &Lids<'a>,
        sight: Sight,
        members: &mut [Part<'a>],
        skin: &mut [Node<'a>],
    ) -> Vec<Part<'a>> {
        let side = lids.side;
        let gaze = ["x", "y"].map(|axis| gaze_param(side, axis));
        let nearby = |part: &&mut Part<'_>| {
            let tag = &*part.layer.tag;
            let own = tag.strip_suffix(side).is_some_and(|t| t.ends_with('-'));
            FACE_TAGS.contains(&tag) || tag == FACE_OUT || own
        };
        let skin = skin.iter_mut().filter_map(|node| match node {
            Node::Part(part) => Some(part),
            Node::Group(_) => None,
        });
        let aperture = lids.get("eye-aperture");
        if let Some(aperture) = aperture.and_then(|layer| Aperture::measure(layer, &lids.roll)) {
            for part in members.iter_mut().chain(skin.filter(nearby)) {
                aperture.bind(part, &gaze, &lids.open, sight.reach());
            }
        }
        let mut irises = self.take_side(Detail::Feature, &["irides", "eye-gloss"], side);
        let rig = self.rig;
        let [aside, up] = gaze_rotation::ways(&lids.roll);
        for part in &mut irises {
            let (disc, share) = (Disc::of(part, &lids.roll), gaze_rotation::share(part));
            let axes = [rig.yaw_axis(), Axis::new(&gaze[0], gaze_rotation::KEYS)];
            part.deforms.push(Deform::new(axes, move |points, v| {
                let yaw = rig.look(&[v[0], 0.0]).yaw;
                let still = sight.across(rig, yaw, 0.0);
                let by = still + share * (sight.across(rig, yaw, v[1]) - still);
                let placed = points.iter().map(|&p| {
                    let wider = sight.wider(rig, rig.anchors.roll.to_aligned(p).x, yaw);
                    let even = rig.skull.iris(p, sight.right, yaw);
                    even + aside * (by + wider) + disc.narrows(p, dvec2(v[1], 0.0))
                });
                placed.collect()
            }));
            let axes = [
                Axis::new(&HEAD_PITCH, PITCH_KEYS),
                Axis::new(&gaze[1], gaze_rotation::KEYS),
            ];
            part.deforms.push(Deform::each(axes, move |p, v| {
                let nod = rig.look(&[0.0, v[0]]).pitch.to_degrees();
                let by = sight.rise * (share * FULL * v[1] - nod);
                p + up * by + disc.narrows(p, dvec2(0.0, v[1]))
            }));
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
        Some(self.feature_group(On::Feature, name, (4, 3), nodes(members)))
    }

    pub(super) fn brow(&mut self, side: &'static str) -> Option<Group<'a>> {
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
        let rig = self.rig;
        let alike = Deform::each([rig.yaw_axis()], move |p, v| {
            rig.skull.brow(p, side == "l", rig.look(&[v[0], 0.0]).yaw)
        });
        let name = format!("Brow {}", side.to_uppercase());
        let shape = Group::new(format!("{name} Shape"), [alike], (8, 4), nodes(members));
        Some(self.feature_group(On::Brow, name, (3, 3), vec![shape.into()]))
    }
}

#[cfg(test)]
mod tests {
    use catchlight_core::{Model as Loaded, NodeId, ParamId, Puppet};
    use glam::DVec2;

    use super::*;
    use crate::rig::build::tests::{Posed, character, solid};
    use crate::rig::build::{Rig, document};

    #[test]
    fn a_lash_keeps_to_the_edges_of_the_eye_and_shuts_to_its_stroke() {
        let rig = Rig::new(&character(), None).unwrap();
        let eye = &rig.anchors.eyes["r"];
        let closure = Closure::of(eye);
        let lids = Lids {
            roll: rig.anchors.roll,
            opening: eye.opening,
            step: 0.25,
            closure: closure.clone(),
            stack: &rig.stack,
            side: "r",
            open: Param::new("eye_right_open", 0.0, 1.0, 1.0),
            squint: Param::new("eye_right_squint", 0.0, 1.0, 0.0),
        };
        let [lash, white] = ["eyelash", "eyewhite"].map(|kind| lids.get(kind).unwrap());
        let slit = Slit::of(white, &[lash], &lids.roll).unwrap();
        let x = eye.opening.cx();
        let ([top, bottom, ..], core) = (slit.at(x), 1.5);
        let close = lids.lash(Arc::new(slit), core, 0.88);
        let ys = [top - 9.0 * core, top - core, top, bottom, bottom + core];
        let points = ys.map(|y| dvec2(x, y));
        let closed = |open| -> Vec<f64> {
            let moved = (close.field)(&points, &[open, 0.0]);
            moved.iter().map(|p| p.y).collect()
        };
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} for {b}");
        for (y, rest) in closed(1.0).into_iter().zip(ys) {
            near(y, rest);
        }
        let half = closed(0.5);
        near(half[3], f64::midpoint(bottom, closure.y(x)));
        near(half[4] - half[3], core);
        near(half[2] - half[1], core);
        assert!((0.0..=0.25 * core).contains(&(half[2] - f64::midpoint(top, closure.y(x)))));
        let nearly = closed(0.2);
        near(nearly[3], bottom.mul_add(0.2, 0.8 * closure.y(x)));
        let shut = closed(0.0);
        near(shut[2], shut[3]);
        near(shut[2] - shut[1], 0.88 * core);
        near(shut[4] - shut[3], 0.25 * core);
        assert!(shut[0] < shut[1] && shut[1] - shut[0] < 3.0 * core);
    }

    #[test]
    fn the_lashes_of_an_eye_drawn_all_but_shut_still_meet() {
        let mut layers = character().layers;
        layers.retain(|layer| !layer.tag.starts_with("eyelash"));
        for x in [110.0, 162.0] {
            let side = if x < 150.0 { "r" } else { "l" };
            layers.push(solid(&format!("eyelash-{side}"), [x, 86.0, 28.0, 15.0]));
        }
        let rig = Rig::new(&Stack::new(character().world, layers), None).unwrap();
        let posed = Posed::of(&rig);
        let closure = Closure::of(&rig.anchors.eyes["r"]);
        let off = |open: f64| {
            let verts = posed.shape("eyelash-r", &[("eye_right_open", open)]).1;
            let far = verts.iter().map(|p| (p.y - closure.y(p.x)).abs());
            far.fold(0.0, f64::max)
        };
        assert!(off(0.0) < 0.8 * off(1.0), "{} {}", off(0.0), off(1.0));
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
    fn a_gaze_is_an_angle_from_where_the_drawing_looks() {
        let rig = Rig::new(&character(), None).unwrap();
        let mut motion = rig.motion().unwrap();
        let iris = motion.part("irides-r").unwrap();
        let bounds = Rect::of(&iris.mesh.verts);
        let middle = dvec2(bounds.cx(), bounds.cy());
        // How far the middle of the iris goes in the head.
        let by = |axis: usize, head: f64, gaze: f64| {
            let grid = &iris.deforms[axis];
            ((grid.field)(&[middle], &[head, gaze])[0] - middle)[axis]
        };
        for axis in 0..2 {
            let step = by(axis, 0.0, 0.1);
            assert!(step.abs() > 0.1, "{axis}: {step}");
            for head in [-20.0, 20.0] {
                let mut slider = [0.0; 2];
                slider[axis] = head;
                let look = rig.look(&slider);
                let turn = [look.yaw - rig.anchors.facing, look.pitch][axis];
                let turn = turn.to_degrees() / FULL;
                // It stays in the head if the gaze goes along with that.
                assert!(by(axis, head, turn).abs() < 1e-6);
                for gaze in [-0.1, 0.1] {
                    let same = by(axis, head, gaze) - by(axis, head, 0.0);
                    assert!((same / step - 10.0 * gaze).abs() < 1e-6, "{axis} {head}");
                }
            }
        }
    }

    #[test]
    fn each_slider_moves_an_iris_on_one_grid() {
        let rig = Rig::new(&character(), None).unwrap();
        let mut motion = rig.motion().unwrap();
        let grids = &motion.part("irides-r").unwrap().deforms;
        let sliders = grids.iter().flat_map(|grid| &grid.axes);
        let sliders: Vec<_> = sliders.map(|axis| &*axis.param.id).collect();
        let [across, up] = ["eye_right_gaze_x", "eye_right_gaze_y"];
        assert_eq!(grids.len(), 2);
        assert_eq!(sliders, ["head_yaw", across, "head_pitch", up]);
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
                    assert!(old.max(new) > 0.999, "{open}: {old} {new}");
                }
                assert_eq!(opacity(&puppet, "eyelash-closed-r"), 0.0);
            }
        }
    }
}
