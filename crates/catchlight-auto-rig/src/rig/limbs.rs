use glam::{DVec2, dvec2};

use super::arm_front;
use super::frame::SIDES;
use super::layers::{SOLID, Stack};
use super::legs::{HIP_SWING, Stance};
use super::seam::Seam;
use super::tree::{Axis, Deform, Fade, Group, Node, Param, Part};
use crate::ops::math::smoothstep;

#[derive(Clone, Copy)]
struct Segment {
    name: &'static str,
    joint: &'static str,
    degrees: f64,
}

const ARM: [Segment; 3] = [
    Segment {
        name: "upper-arm",
        joint: "shoulder",
        degrees: 20.0,
    },
    Segment {
        name: "forearm",
        joint: "elbow",
        degrees: 35.0,
    },
    Segment {
        name: "hand",
        joint: "wrist",
        degrees: 18.0,
    },
];
const LEG: [Segment; 3] = [
    Segment {
        name: "thigh",
        joint: "hip",
        degrees: 0.0,
    },
    Segment {
        name: "shin",
        joint: "knee",
        degrees: 20.0,
    },
    Segment {
        name: "foot",
        joint: "ankle",
        degrees: 12.0,
    },
];

impl Segment {
    fn control(self, side: &str) -> String {
        let side = if side == "l" { "left" } else { "right" };
        match self.joint {
            "hip" => format!("leg_{side}_swing"),
            "shoulder" => format!("shoulder_{side}_swing"),
            joint => format!("{joint}_{side}_bend"),
        }
    }
}

pub fn controls() -> impl Iterator<Item = String> {
    ARM.into_iter()
        .chain(LEG)
        .filter(|s| s.joint != "hip")
        .flat_map(|s| SIDES.map(|side| s.control(side)))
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

/// The shoulder group turns the whole arm. Turn the sewn part of the sleeve
/// back, so it stays on the body and the cloth between stretches.
fn sewn<'a>(segment: Segment, side: &str, pivot: DVec2, seam: &'a Seam) -> Deform<'a> {
    let angle = travel(segment, side);
    Deform::each([axis(segment, side, KEYS)], move |p, v| {
        turn(p, pivot, angle * v[0] * (seam.free(p) - 1.0))
    })
}

fn axis(segment: Segment, side: &str, keys: impl Into<Vec<f64>>) -> Axis {
    let param = Param {
        id: segment.control(side).into(),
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
    let mut children = Vec::new();
    for (i, segment) in segments.iter().enumerate().rev() {
        let name = format!("{}-{side}", segment.name);
        let Some(at) = rest.iter().position(|p| p.layer.name == name) else {
            continue;
        };
        let mut part = rest.remove(at);
        let layer = part.layer;
        let pivot = layer.pivot.or_else(|| {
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
        });
        if i == 0
            && let (Some(pivot), Some(seam)) = (pivot, seam)
        {
            part.deforms.push(sewn(*segment, side, pivot, seam));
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
            let blend = if i == 1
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
            let bend = joint(*segment, side, pivot, blend, stance);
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
