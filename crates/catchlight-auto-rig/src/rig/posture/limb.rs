//! An arm bent between the shoulder it hangs from and the hand it ends in.

use glam::{DVec2, dvec2};

use crate::ops::math::smoothstep;
use crate::rig::arm_front;
use crate::rig::body::Rigid;

/// How much of the body's turn a carried hand takes.
const GRIP: f64 = 0.8;
/// How far beside the hand that turn is measured, in face heights.
const BESIDE: f64 = 0.2;
/// The lengths of an upper arm and a forearm, in face heights. The nearer a
/// drawn bone comes to that, the firmer it keeps its length.
const BONES: [f64; 2] = [1.15, 0.95];
/// What draws the elbow to the middle of its shoulder's and its hand's paths,
/// and what keeps it on a table, against a bone's firmness.
const EASE: f64 = 0.18;
const PROP: f64 = 0.6;
/// Where along the upper arm it leaves the body, and over how much of it.
const LEAVES: f64 = -0.1;
const OVER: f64 = 0.45;
/// How far around the elbow and the wrist the arm bends, in its widths.
const BENDS: [f64; 2] = [0.55, 0.35];

/// How near an arm a cape lies on it, and from where on it hangs free, in the
/// arm's widths.
const DRAPED: [f64; 2] = [0.5, 1.8];

/// What a hand goes along with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hold {
    /// Something that keeps still: a table, a lap, a pocket.
    Still,
    /// The body at this point, together with what it holds.
    Body(DVec2),
}

impl Hold {
    /// How the hand moves when the body moves as `torso` says, in a figure
    /// with a face of that height.
    pub fn motion(self, face: f64, torso: impl Fn(&[DVec2]) -> Vec<DVec2>) -> Rigid {
        let Self::Body(at) = self else {
            return Rigid::at_rest();
        };
        let across = dvec2(BESIDE * face, 0.0);
        let moved = torso(&[at, at - across, at + across]);
        Rigid {
            anchor: at,
            target: moved[0],
            turn: DVec2::from_angle((moved[2] - moved[1]).to_angle() * GRIP),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Limb {
    /// The layer that holds it, or its half that lies under the body.
    pub name: &'static str,
    /// The shoulder, the elbow and the wrist.
    pub joints: [DVec2; 3],
    pub width: f64,
    pub hold: Hold,
    /// Its elbow rests on a table.
    pub propped: bool,
    pub face: f64,
}

/// A bone that turns and stretches along itself and keeps its width.
struct Bone {
    from: DVec2,
    to: DVec2,
    along: [DVec2; 2],
    stretch: f64,
}

impl Bone {
    fn new([a, b]: [DVec2; 2], [to_a, to_b]: [DVec2; 2]) -> Self {
        let along = [b - a, to_b - to_a].map(|bone| bone.normalize_or(DVec2::Y));
        Self {
            from: a,
            to: to_a,
            along,
            stretch: a.distance(b).max(1.0).recip() * to_a.distance(to_b).max(1.0),
        }
    }

    fn at(&self, p: DVec2) -> DVec2 {
        let [rest, posed] = self.along;
        let away = p - self.from;
        self.to + posed * away.dot(rest) * self.stretch + posed.perp() * rest.perp_dot(away)
    }
}

impl Limb {
    /// Its layer, and that of its other half where the body covers the first.
    pub fn layers(&self) -> [String; 2] {
        let [front, _] = arm_front::copies(self.name);
        [self.name.to_owned(), front]
    }

    pub fn holds(&self, layer: &str) -> bool {
        self.layers().iter().any(|own| own == layer)
    }

    /// Where the elbow goes. Each bone keeps its drawn length as firmly as it
    /// is seen from the side: one that points at the viewer shortens and
    /// grows with the least turn.
    fn bend(&self, shoulder: DVec2, wrist: DVec2) -> DVec2 {
        let [s, e, w] = self.joints;
        let bones = [(shoulder, e.distance(s)), (wrist, e.distance(w))];
        let firm = [0, 1].map(|i| (bones[i].1 / (BONES[i] * self.face)).min(1.0).powi(2));
        let middle = e + (shoulder - s + wrist - w) / 2.0;
        let mut at = middle;
        for _ in 0..8 {
            let mut pull = EASE * (middle - at);
            // The normal equations' matrix, symmetric.
            let (mut xx, mut xy, mut yy) = (EASE, 0.0, EASE);
            for ((end, length), firm) in bones.into_iter().zip(firm) {
                let Some(along) = (at - end).try_normalize() else {
                    continue;
                };
                xx += firm * along.x * along.x;
                xy += firm * along.x * along.y;
                yy += firm * along.y * along.y;
                pull += firm * along * (length - at.distance(end));
            }
            if self.propped {
                yy += PROP;
                pull.y += PROP * (e.y - at.y);
            }
            let scale = xx * yy - xy * xy;
            at += dvec2(yy * pull.x - xy * pull.y, xx * pull.y - xy * pull.x) / scale;
        }
        at
    }

    /// The arm's points when the body moves as `torso` says.
    pub fn follow(&self, points: &[DVec2], torso: impl Fn(&[DVec2]) -> Vec<DVec2>) -> Vec<DVec2> {
        let [s, e, w] = self.joints;
        let hand = self.hold.motion(self.face, &torso);
        let shoulder = torso(&[s])[0];
        let wrist = hand.at(w);
        let elbow = self.bend(shoulder, wrist);
        let upper = Bone::new([s, e], [shoulder, elbow]);
        let fore = Bone::new([e, w], [elbow, wrist]);
        let length = s.distance(e).max(1.0);
        let [down, on] = [upper.along[0], fore.along[0]];
        let across = (down + on).normalize_or(on);
        let past = |p: DVec2, joint: DVec2, along: DVec2, band: f64| {
            smoothstep(0.5 + 0.5 * (p - joint).dot(along) / (band * self.width).max(1.0))
        };
        let body = torso(points);
        let pairs = points.iter().zip(body);
        pairs
            .map(|(&p, body)| {
                let free = smoothstep(((p - s).dot(down) / length - LEAVES) / OVER);
                body.lerp(upper.at(p), free)
                    .lerp(fore.at(p), past(p, e, across, BENDS[0]))
                    .lerp(hand.at(p), past(p, w, on, BENDS[1]))
            })
            .collect()
    }
}

/// Where a cape's points go when the body moves as `torso` says: with the arms
/// it lies on, and elsewhere with the body.
pub fn drape(
    limbs: &[Limb],
    points: &[DVec2],
    torso: impl Fn(&[DVec2]) -> Vec<DVec2>,
) -> Vec<DVec2> {
    let mut posed = torso(points);
    let body = posed.clone();
    for limb in limbs {
        let [s, e, w] = limb.joints;
        let along = limb.follow(points, &torso);
        for (i, &p) in points.iter().enumerate() {
            let away = [(s, e), (e, w)].map(|(a, b)| {
                let bone = b - a;
                let at = (p - a).dot(bone) / bone.length_squared().max(1.0);
                p.distance(a + bone * at.clamp(0.0, 1.0))
            });
            let away = away[0].min(away[1]) / limb.width.max(1.0);
            let on = 1.0 - smoothstep((away - DRAPED[0]) / (DRAPED[1] - DRAPED[0]));
            posed[i] += on * (along[i] - body[i]);
        }
    }
    posed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limb(hold: Hold, propped: bool) -> Limb {
        Limb {
            name: "arm-l",
            joints: [dvec2(0.0, 0.0), dvec2(20.0, 115.0), dvec2(-60.0, 160.0)],
            width: 30.0,
            hold,
            propped,
            face: 100.0,
        }
    }

    #[test]
    fn bones_seen_from_the_side_keep_their_length() {
        let limb = limb(Hold::Still, false);
        let [s, e, w] = limb.joints;
        for shift in [dvec2(12.0, 4.0), dvec2(-14.0, 6.0)] {
            let posed = limb.follow(&[s, e, w], |p| p.iter().map(|&p| p + shift).collect());
            let elbow = limb.bend(s + shift, w);
            assert!((elbow.distance(s + shift) - e.distance(s)).abs() < 2.5);
            assert!((elbow.distance(w) - e.distance(w)).abs() < 4.0);
            assert!(posed[2].distance(w) < 1e-9, "{}", posed[2]);
        }
    }

    #[test]
    fn a_propped_elbow_slides_along_its_table() {
        let raised = |propped| {
            let limb = limb(Hold::Still, propped);
            limb.bend(dvec2(0.0, -10.0), limb.joints[2]).y - limb.joints[1].y
        };
        let [on, off] = [true, false].map(raised);
        assert!(on.abs() < 0.75 * off.abs(), "{on} {off}");
    }

    #[test]
    fn a_carried_hand_goes_and_turns_with_the_body() {
        let at = dvec2(-70.0, 170.0);
        let limb = limb(Hold::Body(at), false);
        let turn = DVec2::from_angle(0.1);
        let torso = |points: &[DVec2]| points.iter().map(|&p| turn.rotate(p)).collect();
        let tips = [at, at + dvec2(-10.0, 5.0)];
        let posed = limb.follow(&tips, torso);
        assert!(posed[0].distance(turn.rotate(at)) < 1e-9);
        let turned = (tips[1] - tips[0]).angle_to(posed[1] - posed[0]);
        assert!((turned - 0.1 * GRIP).abs() < 1e-6, "{turned}");
    }
}
