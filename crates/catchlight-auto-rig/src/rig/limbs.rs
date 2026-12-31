use glam::{DVec2, dvec2};

use super::arm_front;
use super::frame::SIDES;
use super::layers::{SOLID, Stack};
use super::legs::{HIP_SWING, Stance};
use super::seam::Seam;
use super::tree::{Axis, Deform, Fade, Group, Node, Param, Part};
use crate::ops::math::{crossing, smoothstep};

#[derive(Clone, Copy)]
struct Segment {
    name: &'static str,
    joint: &'static str,
    degrees: f64,
    /// The same where the joint was cut out of a larger piece: a wider bend
    /// would show the cut.
    cut_degrees: f64,
}

const ARM: [Segment; 3] = [
    Segment {
        name: "upper-arm",
        joint: "shoulder",
        degrees: 20.0,
        cut_degrees: 20.0,
    },
    Segment {
        name: "forearm",
        joint: "elbow",
        degrees: 35.0,
        cut_degrees: 12.0,
    },
    Segment {
        name: "hand",
        joint: "wrist",
        degrees: 18.0,
        cut_degrees: 6.0,
    },
];
const LEG: [Segment; 3] = [
    Segment {
        name: "thigh",
        joint: "hip",
        degrees: 0.0,
        cut_degrees: 0.0,
    },
    Segment {
        name: "shin",
        joint: "knee",
        degrees: 20.0,
        cut_degrees: 8.0,
    },
    Segment {
        name: "foot",
        joint: "ankle",
        degrees: 12.0,
        cut_degrees: 5.0,
    },
];

/// The standard control that turns `joint`.
pub fn control(joint: &str, side: &str) -> String {
    let side = if side == "l" { "left" } else { "right" };
    match joint {
        "hip" => format!("leg_{side}_swing"),
        "shoulder" => format!("shoulder_{side}_swing"),
        joint => format!("{joint}_{side}_bend"),
    }
}

/// `limb` as far as each of its joints may bend on the given art.
fn bendable(stack: &Stack, side: &str, limb: [Segment; 3]) -> [Segment; 3] {
    limb.map(|segment| {
        let piece = stack.piece(&format!("{}-{side}", segment.name));
        Segment {
            degrees: if piece.is_some_and(|piece| piece.cut) {
                segment.cut_degrees
            } else {
                segment.degrees
            },
            ..segment
        }
    })
}

/// How many degrees each joint control of the limbs in `stack` turns its joint.
pub fn turns(stack: &Stack) -> impl Iterator<Item = (String, f64)> {
    SIDES.into_iter().flat_map(|side| {
        let limbs = [ARM, LEG].map(|limb| bendable(stack, side, limb));
        limbs.into_iter().flatten().map(move |segment| {
            let degrees = match segment.joint {
                "hip" => HIP_SWING.to_degrees(),
                _ => segment.degrees,
            };
            (control(segment.joint, side), degrees)
        })
    })
}

/// Every arm piece's side and layer name.
pub fn arm_pieces() -> impl Iterator<Item = (&'static str, String)> {
    SIDES
        .into_iter()
        .flat_map(|side| ARM.map(|segment| (side, format!("{}-{side}", segment.name))))
}

#[must_use]
pub fn is_upper_arm(piece: &str) -> bool {
    piece.starts_with(ARM[0].name)
}

pub fn piece(joint: &str) -> Option<String> {
    let (name, side) = joint.rsplit_once('-')?;
    let segment = ARM.into_iter().chain(LEG).find(|s| s.joint == name)?;
    SIDES
        .contains(&side)
        .then(|| format!("{}-{side}", segment.name))
}

const KEYS: [f64; 5] = [-1., -0.5, 0., 0.5, 1.];
/// How far down a thigh, as a share of its height, its swing takes full
/// effect.
const CROTCH: f64 = 0.3;

fn turn(p: DVec2, pivot: DVec2, radians: f64) -> DVec2 {
    pivot + DVec2::from_angle(radians).rotate(p - pivot)
}

fn travel(segment: Segment, side: &str) -> f64 {
    segment.degrees.to_radians() * if side == "l" { 1. } else { -1. }
}

/// The shoulder group turns the whole arm. Turn the sleeve back and lay it
/// from its seam on the body to the arm.
fn sewn<'a>(
    segment: Segment,
    side: &str,
    pivot: DVec2,
    seam: &'a Seam,
    fold: Option<Fold>,
) -> Deform<'a> {
    let field = move |points: &[DVec2], angle: f64| {
        let swung = seam.sleeve.swung(points, angle).into_iter();
        swung.map(|p| turn(p, pivot, -angle)).collect()
    };
    if let Some(fold) = fold {
        return Deform::new(fold.axes(side), move |points, v| {
            field(points, fold.angles(v)[0])
        });
    }
    let angle = travel(segment, side);
    Deform::new([axis(segment, side, KEYS)], move |points, v| {
        field(points, angle * v[0])
    })
}

/// How much of a reach past where the hand may go is eased out.
const FOLD_EASE: f64 = 0.2;

/// How far in an arm's shoulder and elbow together may carry its hand: no
/// further past the body's middle than either joint takes it alone, so
/// two arms brought in and bent meet in front instead of crossing.
#[derive(Clone, Copy)]
struct Fold {
    shoulder: DVec2,
    elbow: DVec2,
    /// The hand's inner lower corner.
    tip: DVec2,
    middle: f64,
    /// Radians each joint turns at 1.
    travel: [f64; 2],
}

impl Fold {
    fn measure(stack: &Stack, side: &str, arm: &[Segment; 3], seam: Option<&Seam>) -> Option<Self> {
        let [shoulder, elbow] = [0, 1].map(|i| pivot(stack, side, &ARM, i));
        let shoulder = seam.map(|seam| seam.sleeve.hinge()).or(shoulder);
        let [l, r] = SIDES.map(|side| pivot(stack, side, &ARM, 0));
        let middle = f64::midpoint(l?.x, r?.x);
        let hand = ARM[1..].iter().rev().find_map(|segment| {
            stack
                .piece(&format!("{}-{side}", segment.name))?
                .bbox(SOLID)
        })?;
        let inner = if hand.cx() > middle { hand.x0 } else { hand.x1 };
        let tip = dvec2(inner, hand.y1);
        if (tip.x - middle).abs() < 1.0 {
            return None;
        }
        Some(Self {
            shoulder: shoulder?,
            elbow: elbow?,
            tip,
            middle,
            travel: [arm[0], arm[1]].map(|segment| travel(segment, side)),
        })
    }

    fn axes(self, side: &str) -> [Axis; 2] {
        [ARM[0], ARM[1]].map(|segment| axis(segment, side, KEYS))
    }

    /// How far toward the middle the tip moves, in canvas units.
    fn reach(self, [shoulder, elbow]: [f64; 2]) -> f64 {
        let tip = turn(turn(self.tip, self.elbow, elbow), self.shoulder, shoulder);
        (self.tip.x - tip.x) * (self.tip.x - self.middle).signum()
    }

    /// The shoulder and elbow turns for control values `v`, their inward
    /// parts scaled back alike until the hand is within its reach.
    fn angles(self, v: &[f64]) -> [f64; 2] {
        let full = [0, 1].map(|i| self.travel[i] * v[i]);
        let scaled = |by: f64| [0, 1].map(|i| if v[i] > 0.0 { full[i] * by } else { full[i] });
        let limit = (self.tip.x - self.middle)
            .abs()
            .max(self.reach([full[0], 0.0]))
            .max(self.reach([0.0, full[1]]));
        let ease = FOLD_EASE * limit;
        let (reach, knee) = (self.reach(full), limit - ease);
        if reach <= knee {
            return full;
        }
        let target = knee + ease * ((reach - knee) / ease).tanh();
        scaled(crossing([0.0, 1.0], |by| self.reach(scaled(by)) - target))
    }
}

/// A joint's pivot: the drawn joint, or where the piece meets the one
/// before it.
fn pivot(stack: &Stack, side: &str, segments: &[Segment; 3], i: usize) -> Option<DVec2> {
    let layer = stack.piece(&format!("{}-{side}", segments[i].name))?;
    layer.pivot.or_else(|| {
        let bounds = layer.bbox(SOLID)?;
        let previous = i.checked_sub(1).and_then(|j| {
            stack
                .piece(&format!("{}-{side}", segments[j].name))?
                .bbox(SOLID)
        });
        Some(previous.map_or_else(
            || dvec2(bounds.cx(), bounds.y0),
            |p| {
                dvec2(
                    f64::midpoint(p.x0.max(bounds.x0), p.x1.min(bounds.x1)),
                    f64::midpoint(p.y1, bounds.y0),
                )
            },
        ))
    })
}

fn axis(segment: Segment, side: &str, keys: impl Into<Vec<f64>>) -> Axis {
    let param = Param {
        id: control(segment.joint, side).into(),
        min: -1.,
        max: 1.,
        default: 0.,
    };
    Axis::new(&param, keys)
}

/// How far inward the shoulder and elbow together carry an arm before the
/// part of it the body hid is wholly in front.
const REACH: f64 = 0.25;

/// The fade of a hidden part's copy in front of the body: in as `joints`
/// turn the arm inward, gradually so it never pops.
fn reach<'a>(joints: &[Segment], side: &str) -> Fade<'a> {
    let keys = [
        -1.0,
        0.0,
        0.25 * REACH,
        0.5 * REACH,
        0.75 * REACH,
        REACH,
        1.0,
    ];
    let axes: Vec<Axis> = joints
        .iter()
        .map(|&joint| axis(joint, side, keys))
        .collect();
    Fade::new(axes, |v| {
        smoothstep(v.iter().map(|v| v.max(0.0)).sum::<f64>() / REACH)
    })
}

/// The fade of the body's shadow on a side's visible arm: out as the arm
/// reaches in front of the body.
pub(super) fn tucked<'a>(side: &str) -> Fade<'a> {
    let Fade { axes, value } = reach(&ARM[..2], side);
    Fade::new(axes, move |v| 1.0 - value(v))
}

/// The shoulder (`i` 0) or elbow (1) of an arm, turning as `fold` allows.
fn folded<'a>(fold: Fold, side: &str, i: usize, pivot: DVec2, blend: f64) -> Deform<'a> {
    Deform::new(fold.axes(side), move |points, v| {
        let angle = fold.angles(v)[i];
        points
            .iter()
            .map(|&p| {
                let weight = if blend > 0.0 {
                    smoothstep((p.y - pivot.y) / blend)
                } else {
                    1.0
                };
                turn(p, pivot, angle * weight)
            })
            .collect()
    })
}

fn joint<'a>(
    segment: Segment,
    side: &str,
    pivot: DVec2,
    blend: f64,
    stance: Option<Stance>,
) -> Deform<'a> {
    let turn = move |p: DVec2, radians: f64| turn(p, pivot, radians);
    let weight = move |p: DVec2| {
        if blend > 0.0 {
            smoothstep((p.y - pivot.y) / blend)
        } else {
            1.0
        }
    };
    if segment.joint == "hip"
        && let Some(stance) = stance
    {
        let i = usize::from(side == "r");
        let axes = SIDES.map(|s| axis(segment, s, stance.keys()));
        return Deform::each(axes, move |p, v| {
            turn(p, -HIP_SWING * stance.swing([v[0], v[1]])[i] * weight(p))
        });
    }
    let angle = if segment.joint == "hip" {
        -HIP_SWING
    } else {
        travel(segment, side)
    };
    Deform::each([axis(segment, side, KEYS)], move |p, v| {
        turn(p, angle * v[0] * weight(p))
    })
}

// Work from the tip inward so a proximal joint carries all distal bends.
// Paint order remains the order of the original layer ranks.
fn chain<'a>(
    rest: &mut Vec<Part<'a>>,
    stack: &Stack,
    side: &str,
    segments: [Segment; 3],
    stance: Option<Stance>,
    seam: Option<&'a Seam>,
) -> Vec<Node<'a>> {
    let segments = bendable(stack, side, segments);
    let fold = (segments[0].joint == ARM[0].joint)
        .then(|| Fold::measure(stack, side, &segments, seam))
        .flatten();
    let mut children = Vec::new();
    for (i, segment) in segments.iter().enumerate().rev() {
        let name = format!("{}-{side}", segment.name);
        let Some(at) = rest.iter().position(|p| p.layer.name == name) else {
            continue;
        };
        let mut part = rest.remove(at);
        let layer = part.layer;
        let hinge = seam.filter(|_| i == 0).map(|seam| seam.sleeve.hinge());
        let pivot = hinge.or_else(|| pivot(stack, side, &segments, i));
        if i == 0
            && let (Some(pivot), Some(seam)) = (pivot, seam)
        {
            part.deforms.push(sewn(*segment, side, pivot, seam, fold));
        }
        let copies = arm_front::copies(&name).map(|copy| {
            let at = rest.iter().position(|p| p.layer.name == copy)?;
            let mut copy = rest.remove(at);
            copy.deforms.clone_from(&part.deforms);
            if arm_front::reaches(&copy.layer.name) {
                copy.fades.push(reach(&segments[..=i.min(1)], side));
            }
            Some(copy)
        });
        children.push(part.into());
        children.extend(copies.into_iter().flatten().map(Node::from));
        if let Some(pivot) = pivot {
            // Keep the buried cap in the upper piece. Rotating it past
            // the outline exposes the straight edge of the cut.
            let blend = if layer.cut
                || i == 1
                    && stack
                        .piece(&format!("{}-{side}", segments[0].name))
                        .is_some()
            {
                layer.place[2].min(0.4 * layer.place[3])
            } else if segment.joint == "hip" {
                // The legs part below the crotch. Above it the cloth
                // joining them stays with the pelvis and stretches.
                CROTCH * layer.place[3]
            } else {
                0.0
            };
            let bend = match fold {
                Some(fold) if i < 2 => folded(fold, side, i, pivot, blend),
                _ => joint(*segment, side, pivot, blend, stance),
            };
            // The body reaches a sewn sleeve through this lattice. Any
            // coarser than the body's own, and the hold on the seam is lost.
            let cells = if i == 0 && seam.is_some() {
                (16, 36)
            } else {
                (2, 2)
            };
            let mut group = Group::new(
                format!("{} {side} pivot", segment.joint),
                [bend],
                cells,
                children,
            );
            if blend > 0.0 {
                group.guide_rows = vec![pivot.y, pivot.y + 0.5 * blend, pivot.y + blend];
            }
            children = vec![group.into()];
        }
    }
    children
}

pub(super) fn arm<'a>(
    rest: &mut Vec<Part<'a>>,
    stack: &Stack,
    side: &str,
    seam: Option<&'a Seam>,
) -> Vec<Node<'a>> {
    chain(rest, stack, side, ARM, None, seam)
}

pub(super) fn legs<'a>(rest: &mut Vec<Part<'a>>, stack: &Stack) -> Vec<Node<'a>> {
    let roots = SIDES.map(|side| {
        let thigh = stack.piece(&format!("thigh-{side}"))?;
        thigh
            .pivot
            .map(|p| p.y)
            .or_else(|| Some(thigh.bbox(SOLID)?.y0))
    });
    let stance = match roots {
        [Some(l), Some(r)] => Stance::measure(stack, [l, r]),
        _ => None,
    };
    SIDES
        .into_iter()
        .flat_map(|side| chain(rest, stack, side, LEG, stance, None))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::layers::Layer;

    #[test]
    fn every_joint_drives_a_standard_control() {
        for segment in ARM.into_iter().chain(LEG) {
            for side in SIDES {
                let name = control(segment.joint, side);
                assert!(
                    catchlight_extension_humanoid::control(&name).is_some(),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn two_arms_brought_in_and_bent_meet_instead_of_crossing() {
        let piece = |name: String, x: f64, y: f64, h: f64| {
            Layer::new(
                name,
                [x, y, 20.0, h],
                Rgba8::new(h as usize, 20, [9, 9, 9, 255]),
            )
        };
        let layers = [("l", 190.0), ("r", 90.0)]
            .into_iter()
            .flat_map(|(side, x)| {
                [
                    piece(format!("upper-arm-{side}"), x, 50.0, 60.0),
                    piece(format!("forearm-{side}"), x, 110.0, 60.0),
                    piece(format!("hand-{side}"), x, 170.0, 20.0),
                ]
            });
        let stack = Stack::new(dvec2(300.0, 300.0), layers.collect());
        let [left, right] = SIDES.map(|side| Fold::measure(&stack, side, &ARM, None).unwrap());
        let full = |v: [f64; 2]| [0, 1].map(|i| left.travel[i] * v[i]);
        // Either joint alone carries the hand past the middle, the
        // shoulder furthest.
        let alone = left.reach(full([1.0, 0.0]));
        assert!(alone > left.reach(full([0.0, 1.0])) && alone > left.tip.x - left.middle);

        let both = left.angles(&[1.0, 1.0]);
        let by = both[0] / full([1.0, 1.0])[0];
        assert!(by < 0.8 && (both[1] / full([1.0, 1.0])[1] - by).abs() < 1e-9);
        assert!(left.reach(both) <= alone);
        let mirrored = right.angles(&[1.0, 1.0]);
        assert!((mirrored[0] + both[0]).abs() < 1e-9 && (mirrored[1] + both[1]).abs() < 1e-9);
        for v in [[0.2, 0.2], [-1.0, -1.0], [0.0, -1.0]] {
            assert_eq!(left.angles(&v), full(v));
        }
        assert_eq!(left.angles(&[1.0, -1.0])[1], full([1.0, -1.0])[1]);
    }
}
