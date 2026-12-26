//! Where each place of the head goes in a turn and a nod.

use std::borrow::Cow;
use std::sync::Arc;

use glam::DVec2;

use super::{Builder, HEAD_PITCH, HEAD_YAW, Rig, nodes};
use crate::ops::math::crossing;
use crate::ops::par;
use crate::rig::fields::Tuning;
use crate::rig::frame::Roll;
use crate::rig::hair_depth::Guide;
use crate::rig::hair_sway::Map;
use crate::rig::layers::HairPiece;
use crate::rig::parts::draped;
use crate::rig::skull::{Look, On};
use crate::rig::tree::{Axis, Deform, Group, Node, Part, poses};

/// The inner keys sit nearer the front, where the far ear's path bends most.
pub(super) const YAW_KEYS: [f64; 5] = [-30.0, -13.0, 0.0, 13.0, 30.0];
pub(super) const PITCH_KEYS: [f64; 5] = [-30.0, -15.0, 0.0, 15.0, 30.0];
/// The farthest to the side that a head drawn turned goes on, and the least it
/// still turns that way, in degrees.
const FARTHEST: f64 = 36.0;
const LEAST: f64 = 8.0;
/// How far past the front it turns back, and the most it turns that way.
const PAST: f64 = 6.0;
const MOST: f64 = 34.0;

/// How far the sliders turn the head from the drawing.
#[derive(Debug, Clone, Copy)]
pub(super) struct Travel {
    /// To the viewer's left and right.
    turn: [f64; 2],
    nod: f64,
}

impl Travel {
    /// A head drawn turned goes less far on that way, and farther back so that
    /// it looks to the front and a little past it.
    pub(super) fn of(facing: f64, tuning: &Tuning) -> Self {
        let full = tuning.turn_degrees;
        let drawn = facing.to_degrees().abs();
        let on = (FARTHEST - drawn).max(LEAST).min(full);
        let back = (drawn + PAST).min(MOST).max(full);
        let turn = if facing < 0.0 { [on, back] } else { [back, on] };
        Self {
            turn: if FARTHEST < full { [full; 2] } else { turn }.map(f64::to_radians),
            nod: tuning.nod_degrees.to_radians(),
        }
    }
}

/// Maps -1..1 onto `-low..high`, 0 staying 0. The pace changes gradually over
/// the middle of the range, so it neither jumps at rest nor stalls at the near
/// end.
fn eased(v: f64, [low, high]: [f64; 2]) -> f64 {
    const HALF: f64 = 0.5;
    let more = (high - low) / (1.0 - 0.5 * HALF);
    let slow = low - 0.25 * HALF * more;
    let ramp = (v + HALF).clamp(0.0, 2.0 * HALF);
    let past = (v - HALF).max(0.0);
    slow * v + more * (ramp * ramp / (4.0 * HALF) - 0.25 * HALF + past)
}

pub(super) fn aligned<'a>(
    roll: Roll,
    axes: impl Into<Vec<Axis>>,
    field: impl Fn(DVec2, &[f64]) -> DVec2 + Send + Sync + 'a,
) -> Deform<'a> {
    Deform::aligned(roll, axes, move |points, values| {
        points.iter().map(|&p| field(p, values)).collect()
    })
}

/// The yaw slider at `keys`, its two ends among them, and at those of `more`
/// that lie clear of them. A model refuses keys that all but meet, as where the
/// head does not turn as far as one of them asks for.
pub(super) fn yaw_keys(keys: &[f64], more: impl IntoIterator<Item = f64>) -> Axis {
    const APART: f64 = 0.1;
    let mut keys = keys.to_vec();
    for key in more {
        if keys.iter().all(|other| (key - other).abs() > APART) {
            keys.push(key);
        }
    }
    keys.sort_by(f64::total_cmp);
    Axis::new(&HEAD_YAW, keys)
}

impl Rig {
    /// The turn of the head, at the angles that the default motion is worked
    /// out for. On a head drawn turned, the front is one of them, so that both
    /// sides are alike there.
    #[must_use]
    pub fn yaw_axis(&self) -> Axis {
        let front = (self.skull.evened(0.0) > 0.0).then(|| self.slider(0.0));
        yaw_keys(&YAW_KEYS, front)
    }

    /// The same for a turn and a nod together.
    #[must_use]
    pub fn turn_axes(&self) -> [Axis; 2] {
        [self.yaw_axis(), Axis::new(&HEAD_PITCH, PITCH_KEYS)]
    }

    /// Where the head looks, in radians, at the values `keys` of the
    /// [`turn_axes`](Self::turn_axes), or of the yaw alone.
    #[must_use]
    pub fn look(&self, keys: &[f64]) -> Look {
        let key = |at: usize| keys.get(at).copied().unwrap_or(0.0);
        Look {
            yaw: self.anchors.facing + eased(key(0) / HEAD_YAW.max, self.travel.turn),
            pitch: self.travel.nod * key(1) / HEAD_PITCH.max,
        }
    }

    /// Where `p` that lies `on` the head goes when that turns to `look`.
    #[must_use]
    pub fn on_head(&self, p: DVec2, look: Look, on: On) -> DVec2 {
        self.skull.turned(p, look, on)
    }

    /// The value of the yaw slider that turns the head to `yaw`, or as near to
    /// it as it goes.
    pub(super) fn slider(&self, yaw: f64) -> f64 {
        crossing([HEAD_YAW.min, HEAD_YAW.max], |at| {
            self.look(&[at, 0.0]).yaw - yaw
        })
    }

    /// How far `look` turns the head from the drawing, in shares of a full turn
    /// from the front.
    pub(in crate::rig) fn turned(&self, look: Look) -> f64 {
        (look.yaw - self.anchors.facing) / Tuning::default().turn_degrees.to_radians()
    }

    /// The same for its nod.
    pub(in crate::rig) fn nodded(&self, look: Look) -> f64 {
        look.pitch / Tuning::default().nod_degrees.to_radians()
    }
}

impl<'a> Builder<'a> {
    pub(super) fn aligned(
        &self,
        axes: impl Into<Vec<Axis>>,
        field: impl Fn(DVec2, &[f64]) -> DVec2 + Send + Sync + 'a,
    ) -> Deform<'a> {
        aligned(self.a.roll, axes, field)
    }

    /// The turn and nod that take each place where `field` says.
    pub(super) fn turned<F>(
        &self,
        field: impl Fn(&'a Rig, Look) -> F + Send + Sync + 'a,
    ) -> Deform<'a>
    where
        F: Fn(DVec2) -> DVec2 + Send + Sync,
    {
        let rig = self.rig;
        Deform::new(rig.turn_axes(), move |points, v| {
            let to = field(rig, rig.look(v));
            par::each(points, |&p| to(p))
        })
    }

    /// A group that turns with the face it lies `on`.
    pub(super) fn feature_group(
        &self,
        on: On,
        name: impl Into<String>,
        cells: (usize, usize),
        children: Vec<Node<'a>>,
    ) -> Group<'a> {
        let turned = self.turned(move |rig, look| move |p| rig.skull.turned(p, look, on));
        Group::new(name, [turned], cells, children)
    }

    /// The same for sheets of its skin, whose meshes run along the outline of
    /// the face.
    pub(super) fn skin_group(&self, on: On, name: &str, mut sheets: Vec<Part<'a>>) -> Group<'a> {
        let places = sheets.iter().map(|sheet| sheet.layer.place);
        let (verts, tris) = self.rig.skull.mesh(places);
        for sheet in &mut sheets {
            sheet.mesh = draped(sheet.layer, &verts, &tris);
        }
        Group {
            mesh: Some((verts, tris)),
            ..self.feature_group(on, name, Group::TRIANGLE, nodes(sheets))
        }
    }

    /// How a sheet of hair, or something tied into it, turns with the head.
    /// `behind` tells how much of a place hangs behind the face, and `held`
    /// which hair in front keeps to the skin.
    pub(super) fn hair_turn(
        &self,
        piece: HairPiece,
        behind: impl Fn(DVec2) -> f64 + Send + Sync + 'a,
        depth: Option<&'a Guide>,
        held: Option<&'a Map>,
    ) -> Deform<'a> {
        let rig = self.rig;
        let turned = move |p, look| match piece {
            HairPiece::Ponytail => rig.skull.tail(p, look),
            _ => rig.skull.hair(p, look, behind(p)),
        };
        let turned = if let Some(depth) = depth {
            let shifts = move |v: &[f64]| {
                let look = rig.look(v);
                depth.shifts(|p| turned(p, look), rig.skull.at_depth(look, 1.0))
            };
            // All hair that turns alike shares them.
            let poses = poses(&rig.turn_axes());
            let known = par::map(&poses, |v| shifts(v));
            Deform::new(rig.turn_axes(), move |points, v| {
                let at = poses.iter().position(|pose| pose == v);
                let shifts =
                    at.map_or_else(|| Cow::Owned(shifts(v)), |at| Cow::Borrowed(&known[at]));
                points.iter().map(|&p| shifts.moved(p)).collect()
            })
        } else {
            let turned = Arc::new(turned);
            self.turned(move |_, look| {
                let turned = Arc::clone(&turned);
                move |p| turned(p, look)
            })
        };
        let Some(map) = held else { return turned };
        Deform::new(rig.turn_axes(), move |points, v| {
            let look = rig.look(v);
            let mut moved = (turned.field)(points, v);
            for (moved, &p) in moved.iter_mut().zip(points) {
                let held = (1.0 - map.reach(p)) * rig.skull.over_face(p);
                if held > 0.0 {
                    *moved = moved.lerp(rig.skull.turned(p, look, On::Skin), held);
                }
            }
            moved
        })
    }
}

#[cfg(test)]
mod tests {
    use catchlight_core::{Model as Loaded, NodeId, ParamId, Puppet};

    use glam::dvec2;

    use super::*;
    use crate::layers::Place;
    use crate::rig::build::tests::{character, solid};
    use crate::rig::build::{Given, document};
    use crate::rig::fields::Override;
    use crate::rig::fixture::Points;
    use crate::rig::frame::measure;
    use crate::rig::layers::Stack;
    use crate::rig::side_face::with_side_face;
    use crate::rigmeasure::{geometry, mesh};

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
    fn a_head_drawn_turned_turns_back_past_the_front() {
        let ends = |drawn: f64, tuning: &[Override]| {
            let mut rig = Rig::tuned(&character(), None, tuning).unwrap();
            rig.anchors.facing = drawn.to_radians();
            rig.travel = Travel::of(rig.anchors.facing, &rig.tuning);
            [-30.0, 30.0].map(|yaw| rig.look(&[yaw, 0.0]).yaw.to_degrees().round())
        };
        assert_eq!(ends(0.0, &[]), [-22.0, 22.0]);
        assert_eq!(ends(20.0, &[]), [-6.0, 36.0]);
        assert_eq!(ends(-20.0, &[]), [-36.0, 6.0]);
        assert_eq!(ends(33.0, &[]), [-1.0, 41.0]);
        let wide = [Override::of("turn_degrees", 40.0).unwrap()];
        assert_eq!(ends(5.0, &wide), [-35.0, 45.0]);
    }

    #[test]
    fn a_head_makes_a_model_however_far_it_is_drawn_turned_or_turns() {
        for (drawn, turns) in [
            (31.0, 22.0),
            (-32.0, 22.0),
            (-34.0, 22.0),
            (40.0, 22.0),
            (0.0, 0.0),
            (0.0, 2.0),
            (0.0, 3.0),
            (20.0, 0.0),
            (-20.0, 60.0),
        ] {
            let stack = whole([90.0, 180.0, 120.0, 100.0]);
            let mut anchors = measure(&stack).unwrap();
            anchors.facing = f64::to_radians(drawn);
            let tuning = [Override::of("turn_degrees", turns).unwrap()];
            let given = Given {
                tuning: &tuning,
                ..Given::default()
            };
            let rig = Rig::measured(&stack, anchors, Tuning::default(), &given).unwrap();
            let model = document(&rig).map(|file| Loaded::from_clm_file(&file).map(|_| ()));
            assert!(matches!(model, Ok(Ok(()))), "{drawn} {turns} {model:?}");
        }
    }

    #[test]
    fn a_key_that_all_but_meets_another_is_left_out() {
        let ends = [HEAD_YAW.min, 0.0, HEAD_YAW.max];
        let keys = |more: &[f64]| yaw_keys(&ends, more.iter().copied()).keys;
        assert_eq!(keys(&[12.0, -7.0]), [-30.0, -7.0, 0.0, 12.0, 30.0]);
        assert_eq!(
            keys(&[30.0 - 1e-9, 1e-11, 9.0, 9.01]),
            [-30.0, 0.0, 9.0, 30.0]
        );
    }

    /// The fixture with a fringe down to the brows, both ears and all that a
    /// turn brings into view.
    fn whole(torso: Place) -> Stack {
        let mut layers = character().layers;
        layers.retain(|layer| layer.tag != "front hair" && layer.name != "torso");
        layers.insert(0, solid("ears-r", [94.0, 90.0, 10.0, 20.0]));
        layers.push(solid("torso", torso));
        layers.push(solid("front hair", [90.0, 20.0, 120.0, 65.0]));
        let stack = Stack::new(character().world, layers);
        let drawn = measure(&stack).unwrap();
        with_side_face(stack, &drawn, true)
    }

    #[test]
    fn no_pose_turns_a_triangle_of_the_head_over() {
        let rig = Rig::new(&whole([90.0, 180.0, 120.0, 100.0]), None).unwrap();
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let [yaw, pitch] = ["head_yaw", "head_pitch"].map(|id| ParamId::new(id).unwrap());
        let on_head = |id: &NodeId| {
            let on = ["face", "headback", "ears", "front-hair", "nose"];
            on.iter().any(|stem| id.as_str().starts_with(stem)) && mesh(&model, id).is_ok()
        };
        let mut parts = model.nodes_in_order();
        parts.retain(on_head);
        assert!(parts.len() > 8, "{parts:?}");
        let rest = geometry(&model, &[], &parts).unwrap();
        for (turn, nod) in [(-30.0, 30.0), (-15.0, -30.0), (0.0, 30.0), (30.0, -30.0)] {
            let posed = geometry(&model, &[(&yaw, turn), (&pitch, nod)], &parts).unwrap();
            for id in &parts {
                let (mut whole, mut over) = (0.0, 0.0);
                for [i, j, k] in mesh(&model, id).unwrap().tris {
                    let area = |p: &[DVec2]| (p[j] - p[i]).perp_dot(p[k] - p[i]);
                    let [before, after] = [&rest, &posed].map(|of| area(&of[id]));
                    whole += before.abs();
                    over += if before * after > 0.0 {
                        0.0
                    } else {
                        after.abs()
                    };
                }
                // Slivers along the outline may.
                assert!(over < 0.002 * whole, "{id} {turn} {nod} {over} {whole}");
            }
        }
    }

    #[test]
    fn a_cheek_keeps_its_line_only_as_it_turns_away() {
        let rig = Rig::new(&whole([90.0, 180.0, 120.0, 100.0]), None).unwrap();
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let mut puppet = Puppet::new(&model);
        let mut lines = |turn: f32| {
            puppet.set_param_value(&ParamId::new("head_yaw").unwrap(), turn);
            puppet.tick(&model, 1.0 / 60.0);
            ["face-line-cover-r", "face-line-cover-l"].map(|name| {
                let line = NodeId::new(name).unwrap();
                puppet.opacity(puppet.node_idx(&line).unwrap()).unwrap()
            })
        };
        assert_eq!(lines(0.0), [1.0, 1.0]);
        assert_eq!(lines(-30.0), [1.0, 0.0]);
        assert_eq!(lines(30.0), [0.0, 1.0]);
    }

    #[test]
    fn hair_turns_farther_the_nearer_it_hangs_to_the_viewer() {
        let rig = Rig::new(&whole([90.0, 180.0, 120.0, 100.0]), None).unwrap();
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let yaw = ParamId::new("head_yaw").unwrap();
        let points = [-50.0, -25.0, 0.0, 25.0, 50.0].map(|x| dvec2(x, 125.0));
        let hair = Points::on(&model, "front-hair", &points).unwrap();
        for turn in [-30.0, 30.0] {
            let moved = hair.posed(&model, &[(&yaw, turn)]).unwrap();
            let by = [0, 1, 2, 3, 4].map(|i| (moved[i].x - points[i].x) * turn.signum());
            assert!(
                by[2] > by[1].max(by[3]) && by[1].min(by[3]) > by[0].max(by[4]),
                "{by:?}"
            );
        }
    }
}
