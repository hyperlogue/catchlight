//! The eyes and the brows.

use std::collections::BTreeMap;

use catchlight_extension_humanoid::HeadGaze;
use glam::dvec2;

use super::face::FACE_TAGS;
use super::lids::{Lids, smile};
use super::turn::PITCH_KEYS;
use super::{Builder, ENDS, HEAD_PITCH, HEAD_YAW, Rig, UNIT, nodes};
use crate::error::Result;
use crate::ops::math::{interp, smoothstep};
use crate::rig::fields;
use crate::rig::frame::Eye;
use crate::rig::gaze_rotation::{self, Aperture, Course, Disc, FULL};
use crate::rig::lash_paint::SHUT;
use crate::rig::layers::{FACE_OUT, Rect, SOLID};
use crate::rig::parts::Detail;
use crate::rig::skull::{Look, On};
use crate::rig::tree::{Axis, Deform, Fade, Group, Node, Param, Part};

/// The param for `what` the eye, the brow or the cheek of one side does.
pub(super) fn param([kind, side, what]: [&str; 3], [min, max]: [f64; 2], default: f64) -> Param {
    let side = if side == "l" { "left" } else { "right" };
    Param {
        id: format!("{kind}_{side}_{what}").into(),
        min,
        max,
        default,
    }
}

pub(super) fn brow_inner(side: &str) -> Param {
    param(["brow", side, "inner_height"], [-1.0, 1.0], 0.0)
}

pub(super) fn cheek_raise(side: &str) -> Param {
    param(["cheek", side, "raise"], [0.0, 1.0], 0.0)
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
        let lids = Lids::of(self.stack, self.a, eye, side);
        let mut members = self.lids(&lids);
        members.extend(self.take_side(Detail::Feature, &["eyewhite", "eye-close"], side));
        for mut part in self.take_side(Detail::Feature, &["eyelid-top", "eyelid-bottom"], side) {
            // Split lash paint inside the opening would leave a second
            // outline as the lower lid rises.
            let overlaps = part.layer.bbox(SOLID).is_some_and(|bounds| {
                let bounds = lids.roll.box_to_aligned(&bounds);
                bounds.y0 < lids.opening.y1 && bounds.y1 > lids.opening.y0
            });
            if overlaps {
                let shows = [Axis::new(&lids.open, UNIT)];
                part.fades.push(Fade::new(shows, |v| v[0]));
                if part.layer.tag.starts_with("eyelid-bottom-") {
                    for (param, keys) in [(cheek_raise(side), &UNIT[..]), (smile(side), &ENDS)] {
                        let axis = [Axis::new(&param, keys)];
                        part.fades.push(Fade::new(axis, |v| 1.0 - v[0].max(0.0)));
                    }
                }
            } else {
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
        let axes = [rig.yaw_axis(), Axis::new(&lids.open, UNIT)];
        let alike = Deform::each(axes, move |p, v| {
            rig.skull.lids(p, right, rig.look(&[v[0], 0.0]).yaw, v[1])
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
        let gaze = ["gaze_x", "gaze_y"].map(|axis| param(["eye", side, axis], [-1.0, 1.0], 0.0));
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
            // The painted lash shows only where the lids hardly follow any more.
            let own = members.iter_mut();
            let own = own.filter(|part| !part.layer.tag.starts_with(SHUT));
            for part in own.chain(skin.filter(nearby)) {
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
            part.deforms.extend(self.iris_settles(side));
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
        let axes = ["height", "inner_height"]
            .map(|name| Axis::new(&param(["brow", side, name], [-1.0, 1.0], 0.0), ENDS));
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
        let mut deforms = self.brow_pulled(side, bounds);
        deforms.push(alike);
        let shape = Group::new(format!("{name} Shape"), deforms, (8, 4), nodes(members));
        Some(self.feature_group(On::Brow, name, (3, 3), vec![shape.into()]))
    }
}

#[cfg(test)]
mod tests {
    use catchlight_core::{Model as Loaded, NodeId, ParamId};

    use super::*;
    use crate::rig::build::tests::character;
    use crate::rig::build::{Rig, document};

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
        let [lid, lag] = ["eye_right_open", "eye_right_open_lag"];
        assert_eq!(grids.len(), 4);
        assert_eq!(sliders, ["head_yaw", across, "head_pitch", up, lid, lag]);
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
}
