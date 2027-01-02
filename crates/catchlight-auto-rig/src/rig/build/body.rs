//! The body's parts, in groups by what carries them.

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::DVec2;

use super::{BODY_PITCH, BODY_ROLL, Builder, ENDS, Rig, UNIT};
use crate::error::Result;
use crate::rig::body::{Lean, Role};
use crate::rig::frame::{self, SIDES};
use crate::rig::layers::{HairPiece, Layer};
use crate::rig::parts::{COVER, Detail, split_at_row};
use crate::rig::posture::{self, Grip, Hold, Limb};
use crate::rig::tree::{Axis, Deform, Group, Node, Param, Part, Weld};
use crate::rig::{arm_front, hair, limbs, neck};

/// Shifts the body over its feet, to the viewer's right as it grows.
pub const BODY_MOVE_X: Param = Param::new("body_move_x", -10.0, 10.0, 0.0);
/// Turns it, to the viewer's right as it grows.
pub const BODY_YAW: Param = Param::new("body_yaw", -7.5, 7.5, 0.0);
/// Fills its chest with a breath.
pub const BODY_MOVE_Y: Param = Param::new("body_move_y", 0.0, 1.0, 0.0);
/// Raises the shoulder on the character's left, and the arm that hangs from it.
pub const SHOULDER_LEFT_LIFT: Param = Param::new("shoulder_left_lift", -1.0, 1.0, 0.0);
/// The same on its right.
pub const SHOULDER_RIGHT_LIFT: Param = Param::new("shoulder_right_lift", -1.0, 1.0, 0.0);
const MOVE_KEYS: [f64; 3] = [-10.0, 0.0, 10.0];

fn halves(param: &Param) -> Axis {
    let Param { min, max, .. } = *param;
    Axis::new(param, [min, min / 2.0, 0.0, max / 2.0, max])
}

impl Rig {
    /// Where `points` that lie on the torso go as the body leans.
    #[must_use]
    pub fn on_body(&self, points: &[DVec2], lean: Lean) -> Vec<DVec2> {
        self.body.posed(points, lean, Role::Torso)
    }
}

impl<'a> Builder<'a> {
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

    pub(super) fn body(mut self) -> Result<(Group<'a>, Vec<Weld>)> {
        let head = self.head()?;
        let mut parts = self.take_where(Detail::Body, |_| true);
        share_meshes(&mut parts);
        for (name, side) in &self.rig.arms.recast {
            if let Some(part) = parts.iter_mut().find(|part| part.layer.name == *name) {
                part.fades.push(limbs::tucked(side));
            }
        }
        let welds = self.welds(&mut parts);
        let sorted = self.sorted(parts);
        let motion = &self.rig.body;
        let mut groups = vec![
            self.carried("Torso", Carrier::Body(Role::Torso), sorted.torso),
            self.carried("Head Carriage", Carrier::Body(Role::Head), head),
        ];
        let arm_name = |piece: &str| {
            if piece.ends_with('l') {
                "Left Arm"
            } else {
                "Right Arm"
            }
        };
        for (side, parts) in sorted.arms {
            let arm = motion.arms.get(side).map(Role::Arm);
            groups
                .push(arm.and_then(|arm| self.carried(arm_name(side), Carrier::Body(arm), parts)));
        }
        for (limb, parts) in sorted.limbs {
            groups.push(self.carried(arm_name(limb.name), Carrier::Limb(limb), parts));
        }
        for (grip, parts) in sorted.held {
            let name = match grip.name {
                "grip-l" => "Left Hand",
                "grip-r" => "Right Hand",
                _ => "Hands",
            };
            let hold = Carrier::Held(grip.hold, self.a.face.h());
            groups.push(self.carried(name, hold, parts));
        }
        let limbs = self.rig.posture.as_ref();
        let limbs = limbs.map_or(&[][..], |posture| &posture.limbs);
        groups.push(self.carried("Cape", Carrier::Draped(limbs), sorted.cape));
        let moved = Deform::each([Axis::new(&BODY_MOVE_X, MOVE_KEYS)], |p, v| {
            p + motion.translation(v[0] / 10.0)
        });
        let groups = groups.into_iter().flatten().map(Node::from);
        Ok((Group::new("Body", [moved], (2, 2), groups.collect()), welds))
    }

    /// Lets loose cloth swing and the neck follow the head, and sorts all
    /// parts by what carries them.
    fn sorted(&self, mut parts: Vec<Part<'a>>) -> Sorted<'a> {
        let rig = self.rig;
        let posture = rig.posture.as_ref();
        let mut sorted = Sorted {
            torso: limbs::legs(&mut parts, self.stack),
            limbs: posture.map_or_else(Vec::new, |posture| {
                posture
                    .limbs
                    .iter()
                    .map(|limb| (limb, Vec::new()))
                    .collect()
            }),
            held: posture.map_or_else(Vec::new, |posture| {
                posture
                    .grips
                    .iter()
                    .map(|grip| (grip, Vec::new()))
                    .collect()
            }),
            ..Sorted::default()
        };
        for side in SIDES {
            if let Some(arm) = rig.body.arms.get(side) {
                let arm = limbs::arm(&mut parts, self.stack, side, arm.seam.as_ref());
                sorted.arms.insert(side, arm);
            }
        }
        let neck = rig.neck_motion();
        let [_, lean] = rig.tilts(Role::Torso);
        for mut part in parts {
            let mut name = part.layer.name.as_str();
            if let Some((piece, source)) = rig.cloth.find(name) {
                if let Some(mesh) = piece.mesh(part.layer) {
                    part.mesh = mesh;
                }
                let share: hair::Share<'a> = Arc::new(|p| piece.share(p));
                let tilts = std::slice::from_ref(&lean);
                part.deforms
                    .extend(piece.swing.deforms(tilts, Some(&share)));
                name = source;
            }
            if let Some(motion) = neck.as_ref().filter(|_| part.layer.tag == "neck") {
                neck::apply_head_motion(
                    &mut part,
                    self.stack.get("face"),
                    rig.chin(),
                    self.a.face.h(),
                    motion.clone(),
                );
            }
            let painted_apart = !sorted.limbs.is_empty();
            let arm = part.layer.arm_side();
            let to = if let Some(limb) = sorted.limbs.iter_mut().find(|limb| limb.0.holds(name)) {
                &mut limb.1
            } else if let Some(held) = sorted.held.iter_mut().find(|held| held.0.name == name) {
                &mut held.1
            } else if painted_apart && name == posture::CAPE_OVER {
                &mut sorted.cape
            } else if let Some(arm) = arm.and_then(|side| sorted.arms.get_mut(side)) {
                arm
            } else {
                &mut sorted.torso
            };
            to.push(part.into());
        }
        sorted
    }

    /// How what `by` carries goes along with each shoulder that lifts.
    fn lifts(&self, by: Carrier<'a>) -> [Deform<'a>; 2] {
        let motion = &self.rig.body;
        let lifts = [("l", SHOULDER_LEFT_LIFT), ("r", SHOULDER_RIGHT_LIFT)];
        lifts.map(|(side, param)| {
            Deform::new([Axis::new(&param, ENDS)], move |points, v| {
                by.carry(points, |points, role| {
                    motion.lifted(points, side, v[0], role)
                })
            })
        })
    }

    /// How the body takes a layer of hair along, if some hair is long enough for
    /// that. A dropped shoulder also takes what the clothes hide, for that is often
    /// painted no farther than to their edge.
    pub(super) fn hair_lifts(&self, layer: &Layer) -> Option<[Deform<'a>; 2]> {
        let rig = self.rig;
        let behind = rig.hangs_behind(layer);
        let lock = rig.drape()?.lock(&layer.name, behind);
        let tuck = rig.tuck().filter(|_| behind);
        let hidden = tuck.and_then(|tuck| tuck.held(None));
        let lifts = self.lifts(Carrier::Body(Role::Torso));
        Some(lifts.map(|lift| {
            let Deform { axes, field } = lift;
            let hidden = hidden.clone();
            Deform::new(axes, move |points, v| {
                let hidden = hidden.as_ref().filter(|_| v[0] < 0.0);
                let hidden = |p| DVec2::splat(hidden.map_or(0.0, |held| held(p)));
                let bow = |p: DVec2, rise| {
                    let clear = tuck.map_or(1.0, |tuck| tuck.clear(p));
                    let out = (p.x - rig.body.middle(p.y)).signum();
                    DVec2::X * out * clear * lock.bow(p, rise)
                };
                let pairs = points.iter().zip(field(points, v));
                pairs
                    .map(|(&p, q)| {
                        let share = lock.share(p).max(hidden(p));
                        p + (q - p) * share + bow(p, p.y - q.y)
                    })
                    .collect()
            })
        }))
    }

    fn carried(
        &self,
        name: &str,
        by: Carrier<'a>,
        mut children: Vec<Node<'a>>,
    ) -> Option<Group<'a>> {
        if children.is_empty() {
            return None;
        }
        let (motion, tuning) = (&self.rig.body, self.tuning);
        let (cells, rows, rib) = match by {
            Carrier::Body(Role::Head) => {
                let rows = motion.hanging_rows();
                ((8, 10), rows.clone(), rows)
            }
            Carrier::Held(..) => ((8, 8), Vec::new(), Vec::new()),
            Carrier::Body(_) | Carrier::Limb(_) | Carrier::Draped(_) => {
                let rows = motion.guide_rows().to_vec();
                ((16, 36), rows.clone(), rows)
            }
        };
        let waist = self.a.waist_y;
        let mut below = false;
        // Long hair reaching the waist shares its parent grids with the
        // face. Keep the upper guide so that moving the waist down to the
        // hem does not coarsen interpolation across the jaw.
        if matches!(by, Carrier::Body(Role::Head))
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
            by.carry(points, |points, role| {
                motion.breathing(&motion.turn(points, yaw, role), v[1], role)
            })
        });
        let mut moves = vec![turned];
        // The head stays, but for the hair that lies on the body.
        if !matches!(by, Carrier::Body(Role::Head)) {
            moves.extend(self.lifts(by));
        }
        let turned = Group {
            guide_rows: breathing_rows,
            ..Group::new(format!("{name} Yaw Breath"), moves, cells, children)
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
            by.carry(points, |points, role| {
                motion.posed(&motion.posed(points, rolled, role), pitched, role)
            })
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
        let planted = match by {
            Carrier::Body(Role::Torso) => "Planted Feet".to_owned(),
            Carrier::Body(_) => return Some(leaned),
            Carrier::Limb(_) | Carrier::Draped(_) | Carrier::Held(..) => {
                format!("{name} Planted")
            }
        };
        // The whole body has moved already.
        let grounded = Deform::new([Axis::new(&BODY_MOVE_X, MOVE_KEYS)], move |points, v| {
            let amount = v[0] / 10.0;
            let moved = motion.translation(amount);
            let posed = by.carry(points, |points, _| {
                let points = points.iter();
                points
                    .map(|&p| motion.ground_correction(p, amount) + moved)
                    .collect()
            });
            posed.into_iter().map(|p| p - moved).collect()
        });
        Some(Group {
            guide_rows: rows,
            ..Group::new(planted, [grounded], cells, vec![leaned.into()])
        })
    }
}

/// The body's parts by what carries them.
#[derive(Default)]
struct Sorted<'a> {
    torso: Vec<Node<'a>>,
    arms: BTreeMap<&'static str, Vec<Node<'a>>>,
    /// Arms and hands that were cut out of the torso's drawing.
    limbs: Vec<(&'a Limb, Vec<Node<'a>>)>,
    held: Vec<(&'a Grip, Vec<Node<'a>>)>,
    cape: Vec<Node<'a>>,
}

/// What a group of the body's parts goes along with.
#[derive(Clone, Copy)]
enum Carrier<'a> {
    Body(Role<'a>),
    Limb(&'a Limb),
    /// These arms, under it.
    Draped(&'a [Limb]),
    /// What moves a hand, and the height of the face.
    Held(Hold, f64),
}

impl Carrier<'_> {
    /// Where `points` go when the body moves as `field` says.
    fn carry(
        self,
        points: &[DVec2],
        field: impl Fn(&[DVec2], Role<'_>) -> Vec<DVec2>,
    ) -> Vec<DVec2> {
        let torso = |points: &[DVec2]| field(points, Role::Torso);
        match self {
            Self::Body(role) => field(points, role),
            Self::Limb(limb) => limb.follow(points, torso),
            Self::Draped(limbs) => posture::drape(limbs, points, torso),
            Self::Held(hold, face) => {
                let hand = hold.motion(face, torso);
                points.iter().map(|&p| hand.at(p)).collect()
            }
        }
    }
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

fn split_at_height(node: &mut Node<'_>, height: f64) -> bool {
    match node {
        Node::Part(part) => {
            let shown = Some(part.layer).filter(|layer| layer.opacity != 0.0);
            let bounds = shown.and_then(|layer| layer.bbox(COVER));
            let below = bounds.is_some_and(|bounds| bounds.y1 > height);
            // A strand keeps the rows it bends in.
            if below && HairPiece::of(part.layer).is_none() {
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

#[cfg(test)]
mod tests {
    use catchlight_core::{Model as Loaded, NodeId, ParamId, Puppet};

    use super::*;
    use crate::rig::build::tests::{character, solid};
    use crate::rig::build::{Rig, document};
    use crate::rig::frame::tests::portrait;
    use crate::rig::layers::Stack;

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

        puppet.set_param_value(&ParamId::new("body_pitch").unwrap(), 3.6);
        let mut shades = |bend: f32| {
            puppet.set_param_value(&elbow, bend);
            puppet.tick(&model, 1.0 / 60.0);
            ["front", "reach"].map(|copy| {
                let shade = format!("forearm-l-{copy}-pitch-forward");
                puppet.opacity(idx(&puppet, &shade)).unwrap()
            })
        };
        let ([front, reach], bent) = (shades(0.0), shades(0.25));
        assert!(front > 0.0 && reach == 0.0, "{front} {reach}");
        assert_eq!(bent, [front; 2]);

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
}
