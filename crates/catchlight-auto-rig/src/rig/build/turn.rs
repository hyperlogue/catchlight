//! Where each place of the head goes in a turn and a nod.

use glam::{DVec2, dvec2};

use super::{Builder, HEAD_PITCH, HEAD_YAW, Rig};
use crate::ops::math::smoothstep;
use crate::ops::par;
use crate::rig::fields::{self, Feature, Override, Tuning};
use crate::rig::frame::{Anchors, Roll};
use crate::rig::head_track::{Follow, Track};
use crate::rig::layers::{FACE_OUT, HairPiece, Rect};
use crate::rig::tree::{Axis, Deform, Group, Node};
use crate::rig::{hair_depth, hair_sway};

/// The inner keys sit nearer the front, where the far ear's path bends most.
pub(super) const YAW_KEYS: [f64; 5] = [-30.0, -13.0, 0.0, 13.0, 30.0];
pub(super) const PITCH_KEYS: [f64; 5] = [-30.0, -15.0, 0.0, 15.0, 30.0];
/// The share of the chin's rise on a nod up that the chin gives back.
const SEAT: f64 = 0.5;
/// How far a cheek carries the front hair drawn along it, in face radii.
const CHEEK: f64 = 0.8;
/// How far across the face, in half widths of it, hair that a map holds goes
/// with the skin, and where it no longer does.
const OVER_FACE: [f64; 2] = [0.85, 1.2];

pub(in crate::rig) fn turn_axes() -> [Axis; 2] {
    [
        Axis::new(&HEAD_YAW, YAW_KEYS),
        Axis::new(&HEAD_PITCH, PITCH_KEYS),
    ]
}

/// A turn that takes each place by `share` as `two` does, and else as `one`.
pub(super) fn mixed<'a>(
    one: Deform<'a>,
    two: Deform<'a>,
    share: impl Fn(DVec2) -> f64 + Send + Sync + 'a,
) -> Deform<'a> {
    Deform::new(turn_axes(), move |points, v| {
        let (one, two) = ((one.field)(points, v), (two.field)(points, v));
        let both = one.into_iter().zip(two).zip(points);
        both.map(|((a, b), &p)| a.lerp(b, share(p))).collect()
    })
}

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

/// How much of the head's turn or nod the slider plays, for a share tuning
/// where 0 is unset.
pub(super) fn played(share: f64) -> f64 {
    if share == 0.0 { 1.0 } else { share }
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

impl Rig {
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

    /// The turn and nod that sliders at `keys` play, in shares of the full
    /// ones.
    pub(in crate::rig) fn angles(&self, keys: &[f64]) -> (f64, f64) {
        let [turn, nod] = self.track.as_ref().map_or([[1.0; 2]; 2], Track::reach);
        (
            self.travel.x * eased(keys[0] / HEAD_YAW.max, turn),
            self.travel.y * eased(keys[1] / HEAD_PITCH.max, nod),
        )
    }

    // A finishing stroke on the silhouette, after the guide fit. Leave the
    // eye in its fitted position so the turning temple passes in front of it.
    pub(super) fn temple(&self, p: DVec2, yaw: f64) -> f64 {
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
    pub(in crate::rig) fn seat(&self, p: DVec2, yaw: f64, pitch: f64) -> DVec2 {
        // A fitted guide already includes the lift of the chin and crown.
        if self.track.is_some() || pitch <= 0.0 {
            return DVec2::ZERO;
        }
        let a = &self.anchors;
        let rise = (a.chin_y - self.chin_placed(yaw, pitch).y).max(0.0);
        let up = ((a.chin_y - p.y) / (a.chin_y - a.crown_y).max(1.0)).clamp(0.0, 1.0);
        dvec2(0.0, rise * (SEAT + (1.0 - SEAT) * up))
    }

    pub(in crate::rig) fn shell(&self, p: DVec2, yaw: f64, pitch: f64) -> DVec2 {
        fields::crowned(&self.anchors, p, yaw, pitch, &self.tuning)
            + self.correction(Follow::Shell, p, yaw, pitch)
    }

    // The forehead fit moves the seam between the traced skin and the
    // ball of the skull. Sample that same surface under the hair roots.
    pub(super) fn scalp(&self) -> impl Fn(DVec2, f64, f64) -> DVec2 + '_ {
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

    pub(super) fn turned_ear(&self, ear: &Rect, yaw: f64, pitch: f64) -> glam::DAffine2 {
        let (a, t) = (&self.anchors, &self.tuning);
        let mut frame = fields::ear_frame(a, ear, yaw, t, |p| {
            fields::ear(a, p, yaw, pitch, t) + self.correction(Follow::Ear, p, yaw, pitch)
        });
        // Tuck the ear as a unit so its upper rim cannot peek out
        // through the recessed temple.
        frame.translation.x += self.temple(dvec2(ear.cx(), a.eye_y), yaw);
        fields::seat_ear(a, ear, frame, |p| self.shell(p, yaw, pitch))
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

    pub(super) fn turned(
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
    pub(super) fn tracked(
        &self,
        follow: Follow,
        field: impl Fn(&'a Anchors, DVec2, f64, f64, &'a Tuning) -> DVec2 + Send + Sync + 'a,
    ) -> Deform<'a> {
        self.turned(move |rig, p, yaw, pitch| {
            field(&rig.anchors, p, yaw, pitch, &rig.tuning) + rig.correction(follow, p, yaw, pitch)
        })
    }

    pub(super) fn feature_group(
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

    /// How a sheet of hair turns with the head. `held` hair rides the skin.
    pub(super) fn hair_follow(
        &self,
        piece: HairPiece,
        held: impl Fn(DVec2) -> f64 + Send + Sync + 'a,
    ) -> Deform<'a> {
        let front = piece.front();
        let (rig, a) = (self.rig, self.a);
        Deform::aligned(a.roll, turn_axes(), move |points, v| {
            let (yaw, pitch) = rig.angles(v);
            let dome = rig.hair_surface(yaw, pitch);
            let far = a
                .ears
                .values()
                .find(|ear| piece == HairPiece::Back && (ear.cx() - a.axis) * yaw > 0.0)
                .map(|ear| (ear, rig.turned_ear(ear, yaw, pitch)));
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
                let moved = far.as_ref().map_or(moved, |(ear, frame)| {
                    let hold = smoothstep(1.0 - away(ear, p) / 0.75);
                    moved.lerp(frame.transform_point2(p), hold)
                });
                // Hair lying on the body stays there.
                let lying = rig
                    .hair_rest
                    .map_or(0.0, |rest| smoothstep((p.y - rest) / (0.5 * a.face.h())));
                moved.lerp(p, lying)
            })
        })
    }

    /// `follow` with the depths a map gives a layer.
    pub(super) fn at_depth(&self, map: &'a hair_depth::Guide, follow: Deform<'a>) -> Deform<'a> {
        let (rig, a) = (self.rig, self.a);
        Deform::new(turn_axes(), move |points, v| {
            let (yaw, pitch) = rig.angles(v);
            let pole = dvec2(a.axis, a.eye_y);
            let shift = rig.hair_surface(yaw, pitch)(pole);
            let front = a.roll.to_canvas(pole + shift) - a.roll.to_canvas(pole);
            map.project(points, |points| (follow.field)(points, v), front)
        })
    }

    /// `turn` for hair in front. What was drawn right up to a cheek or the jaw
    /// stays there, or it would slide across the face or come away from it.
    pub(super) fn on_cheek(&self, turn: Deform<'a>) -> Deform<'a> {
        let (rig, a) = (self.rig, self.a);
        Deform::new(turn_axes(), move |points, v| {
            let (yaw, pitch) = rig.angles(v);
            let skin = rig.scalp();
            let mut moved = (turn.field)(points, v);
            for (moved, &p) in moved.iter_mut().zip(points) {
                let near = 1.0 - smoothstep(rig.contact.away(p) / (CHEEK * a.rx));
                let q = a.roll.to_aligned(p);
                let down = (q.y - a.eye_y) / (a.chin_y - a.eye_y);
                let hold = near * smoothstep(down / 0.4);
                if hold > 0.0 {
                    *moved = moved.lerp(a.roll.to_canvas(q + skin(q, yaw, pitch)), hold);
                }
            }
            moved
        })
    }

    /// `turn` for hair in front that a map holds still. Over the face it goes
    /// where the skin under it goes, which the dome of hair slides past beside
    /// the middle of the brow. At the outline of the head, where no skin shows,
    /// it keeps to the dome, so that the outline stays smooth.
    pub(super) fn on_scalp(&self, map: &'a hair_sway::Map, turn: Deform<'a>) -> Deform<'a> {
        let (rig, a) = (self.rig, self.a);
        Deform::new(turn_axes(), move |points, v| {
            let (yaw, pitch) = rig.angles(v);
            let skin = rig.scalp();
            let mut moved = (turn.field)(points, v);
            for (moved, &p) in moved.iter_mut().zip(points) {
                let q = a.roll.to_aligned(p);
                let across = (q.x - a.axis).abs() / a.rx;
                let beside = smoothstep((across - OVER_FACE[0]) / (OVER_FACE[1] - OVER_FACE[0]));
                let hold = (1.0 - map.reach(p)) * (1.0 - beside);
                if hold > 0.0 {
                    *moved = moved.lerp(a.roll.to_canvas(q + skin(q, yaw, pitch)), hold);
                }
            }
            moved
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use catchlight_core::{Model as Loaded, NodeId, ParamId};

    use super::*;
    use crate::layers::Place;
    use crate::rig::build::document;
    use crate::rig::build::tests::{character, ellipse, solid};
    use crate::rig::frame::tests::portrait;
    use crate::rig::layers::Stack;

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
    fn a_fitted_turn_carries_the_parting_through_to_the_fringe_without_a_kink() {
        use crate::rig::fixture::Points;
        use crate::rig::head_fit::tests::{rest, views};
        use crate::rigmeasure::{geometry, mesh};

        let mut stack = character();
        let at = stack.position("front hair").unwrap();
        stack.layers[at] = solid("front hair", [90., 20., 120., 110.]);
        let mut rig = Rig::new(&stack, None).unwrap();
        let marks = rest(&rig.anchors);
        let poses = views(&rig.anchors, &marks, &rig.tuning);
        rig.track = crate::rig::head_track::track(&rig.anchors, &marks, &poses, None, &rig.tuning);
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let yaw = ParamId::new("head_yaw").unwrap();
        let pitch = ParamId::new("head_pitch").unwrap();
        let centre = (0..=12).map(|i| dvec2(0., 175. - f64::from(i) * 8.));
        let points: Vec<_> = centre.chain([dvec2(-45., 95.), dvec2(45., 95.)]).collect();
        let hair = Points::on(&model, "front-hair", &points).unwrap();
        let mut pieces = model.nodes_in_order();
        pieces.retain(|id| id.as_str().starts_with("front-hair"));
        assert!(pieces.len() > 2);
        let rest = geometry(&model, &[], &pieces).unwrap();
        for sign in [-1., 1.] {
            let turned = hair.posed(&model, &[(&yaw, sign * 30.)]).unwrap();
            let turned = turned.iter().zip(&points);
            let dx: Vec<_> = turned.map(|(p, q)| sign * (p.x - q.x)).collect();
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
                let pose = geometry(&model, &[(&yaw, sign * 30.), (&pitch, nod)], &pieces).unwrap();
                for id in &pieces {
                    for [i, j, k] in mesh(&model, id).unwrap().tris {
                        let area = |p: &[DVec2]| (p[j] - p[i]).perp_dot(p[k] - p[i]);
                        assert!(area(&pose[id]) * area(&rest[id]) > 0., "{id} {sign} {nod}");
                    }
                }
            }
        }
    }

    #[test]
    fn back_hair_that_lies_on_the_body_stays_there_as_the_head_turns() {
        use crate::rig::fixture::Points;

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
            let probes = [dvec2(20., 60.), dvec2(20., -65.)];
            let hair = Points::on(&model, "back-hair", &probes).unwrap();
            let yaw = ParamId::new("head_yaw").unwrap();
            let at = hair.posed(&model, &[(&yaw, 30.)]).unwrap();
            [0, 1].map(|i| at[i].distance(probes[i]))
        };
        let hidden = moved([60., 170., 180., 130.]);
        assert!(hidden[0] > 1.0 && hidden[1] < 0.2, "{hidden:?}");
        let clear = moved([110., 170., 80., 130.]);
        assert!(clear[1] > 1.0, "{clear:?}");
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
}
