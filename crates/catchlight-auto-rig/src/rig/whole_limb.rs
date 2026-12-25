//! Limbs given whole, or whole but for the hand or foot. Each is cut at its
//! inner joints into the pieces the rig bends.
//!
//! A cut follows the line halfway between the two bones that meet at the
//! joint. The pieces are stacked hand, forearm, upper arm, back to front, and
//! each lower piece keeps a band of the paint above its cut under the piece
//! above. At rest the limb draws as it was, and a slight bend opens no gap.

use std::collections::BTreeMap;

use glam::DVec2;

use super::frame::SIDES;
use super::layers::{Layer, SOLID, Stack};
use super::limbs;
use crate::grid::{Grid, Mask};
use crate::parts::default_tag;
use crate::{Result, RigError};

/// The band of the limb's length a lower piece keeps under the piece above.
const UNDER: f64 = 0.04;
/// A hand layer is a whole arm when it is at least this share of the
/// torso's height, and starts within this share of it from the torso's top.
const ARM_LENGTH: f64 = 0.6;
const SHOULDER_DROP: f64 = 0.25;

/// A limb that may be given in one, two or three pieces.
#[derive(Debug)]
pub struct Limb {
    pub whole: &'static str,
    /// From the body outward.
    pub pieces: [&'static str; 3],
    joints: [&'static str; 3],
    /// Where the middle joint is, as a share of the way down the limb, with
    /// its tip on and without.
    middle: [f64; 2],
    /// Where the last joint is looked for, the narrowest section in this
    /// span of the way from the middle joint to the tip.
    last: [f64; 2],
}

pub const LIMBS: [Limb; 2] = [
    Limb {
        whole: "arm",
        pieces: ["upper-arm", "forearm", "hand"],
        joints: ["shoulder", "elbow", "wrist"],
        middle: [0.42, 0.53],
        last: [0.48, 0.83],
    },
    Limb {
        whole: "leg",
        pieces: ["thigh", "shin", "foot"],
        joints: ["hip", "knee", "ankle"],
        middle: [0.46, 0.5],
        last: [0.65, 0.85],
    },
];

impl Limb {
    #[must_use]
    pub fn controls(&self, side: &str) -> [String; 3] {
        self.joints.map(|joint| limbs::control(joint, side))
    }
}

/// A piece's name without its side, the joint it turns about and the paint
/// it keeps.
type Cut = (&'static str, DVec2, Mask);

/// Whether `layer` is a limb given whole.
pub fn is_whole(layer: &Layer) -> bool {
    let names = |limb: &Limb| SIDES.map(|side| format!("{}-{side}", limb.whole));
    LIMBS.iter().any(|limb| names(limb).contains(&layer.name))
}

/// Cut every limb given whole into its pieces, at the drawn `joints` or
/// where they are likely to be. `originals` are cut alike.
pub fn separate(
    layers: &mut Vec<Layer>,
    originals: &mut BTreeMap<String, Layer>,
    joints: &BTreeMap<String, DVec2>,
) -> Result<()> {
    for limb in &LIMBS {
        for side in SIDES {
            let name = format!("{}-{side}", limb.whole);
            let Some(at) = layers.iter().position(|l| l.name == name) else {
                continue;
            };
            let tip = format!("{}-{side}", limb.pieces[2]);
            let count = if layers.iter().any(|l| l.name == tip) {
                2
            } else {
                3
            };
            let drawn = limb
                .joints
                .map(|joint| joints.get(&format!("{joint}-{side}")).copied());
            let cuts = cut(&layers[at], limb, count, drawn).ok_or_else(|| {
                RigError::Source(format!(
                    "cannot cut {name} at its joints, mark {}",
                    limb.joints
                        .map(|joint| format!("{joint}-{side}"))
                        .join(", ")
                ))
            })?;
            if let Some(original) = originals.remove(&name) {
                for piece in pieces(&original, side, &cuts) {
                    originals.insert(piece.name.clone(), piece);
                }
            }
            replace(layers, at, side, &cuts);
        }
    }
    Ok(())
}

/// `stack` with each arm painted whole on its hand's layer, as a See-through
/// export paints its `handwear`, cut into its pieces. A side that already has
/// an upper arm or a forearm, a hand with a drawn wrist, or a hand too short
/// to be an arm is left as it is.
#[must_use]
pub fn split_hands(mut stack: Stack) -> Stack {
    let Some(torso) = stack.piece("torso").and_then(|t| t.bbox(SOLID)) else {
        return stack;
    };
    let mut changed = false;
    for side in SIDES {
        let piece = |name: &str| format!("{name}-{side}");
        if stack.piece(&piece("upper-arm")).is_some() || stack.piece(&piece("forearm")).is_some() {
            continue;
        }
        let Some(at) = stack.layers.iter().position(|l| l.name == piece("hand")) else {
            continue;
        };
        let hand = &stack.layers[at];
        let Some(bounds) = hand.bbox(SOLID) else {
            continue;
        };
        if hand.pivot.is_some()
            || bounds.h() < ARM_LENGTH * torso.h()
            || bounds.y0 > torso.y0 + SHOULDER_DROP * torso.h()
        {
            continue;
        }
        let Some(cuts) = cut(hand, &LIMBS[0], 3, [None; 3]) else {
            continue;
        };
        replace(&mut stack.layers, at, side, &cuts);
        changed = true;
    }
    if changed {
        Stack::new(stack.world, stack.layers)
    } else {
        stack
    }
}

/// Put the pieces of the layer at `at` in its place, and in the masks that
/// name it.
fn replace(layers: &mut Vec<Layer>, at: usize, side: &str, cuts: &[Cut]) {
    let whole = layers[at].clone();
    let pieces = pieces(&whole, side, cuts);
    let names: Vec<String> = pieces.iter().map(|p| p.name.clone()).collect();
    layers.splice(at..=at, pieces);
    for layer in layers {
        if let Some(at) = layer.masks.iter().position(|mask| *mask == whole.name) {
            layer.masks.splice(at..=at, names.iter().cloned());
        }
    }
}

fn pieces(whole: &Layer, side: &str, cuts: &[Cut]) -> Vec<Layer> {
    cuts.iter()
        .enumerate()
        .filter_map(|(i, (name, pivot, keep))| {
            let mut piece = whole.cut_out(keep, &format!("{name}-{side}"))?;
            piece.tag = default_tag(&piece.name);
            piece.pivot = Some(*pivot);
            piece.cut = i + 1 < cuts.len();
            Some(piece)
        })
        .collect()
}

fn to_bone(p: DVec2, [a, b]: [DVec2; 2]) -> f64 {
    let along = (p - a).dot(b - a) / (b - a).length_squared().max(1e-9);
    p.distance(a + (b - a) * along.clamp(0.0, 1.0))
}

fn farthest(points: &[DVec2], from: DVec2, keep: impl Fn(DVec2) -> bool) -> Option<DVec2> {
    points.iter().copied().filter(|&p| keep(p)).max_by(|a, b| {
        a.distance_squared(from)
            .total_cmp(&b.distance_squared(from))
    })
}

/// The limb's sections across the line from `a` to `b`: how wide each is and
/// its middle.
struct Sections {
    a: DVec2,
    b: DVec2,
    bins: Vec<(f64, f64, DVec2, f64)>,
}

impl Sections {
    const COUNT: usize = 100;

    fn measure(points: &[DVec2], a: DVec2, b: DVec2) -> Self {
        let axis = b - a;
        let length = axis.length();
        let mut bins = vec![(f64::INFINITY, f64::NEG_INFINITY, DVec2::ZERO, 0.0); Self::COUNT];
        for &p in points {
            let t = (p - a).dot(axis) / (length * length);
            if !(0.0..1.0).contains(&t) {
                continue;
            }
            let across = (p - a).perp_dot(axis) / length;
            let bin = &mut bins[(t * Self::COUNT as f64) as usize];
            bin.0 = bin.0.min(across);
            bin.1 = bin.1.max(across);
            bin.2 += p;
            bin.3 += 1.0;
        }
        Self { a, b, bins }
    }

    fn centre(&self, t: f64) -> DVec2 {
        let (_, _, sum, count) =
            self.bins[((t * Self::COUNT as f64) as usize).min(Self::COUNT - 1)];
        if count > 0.0 {
            sum / count
        } else {
            self.a.lerp(self.b, t)
        }
    }

    fn narrowest(&self, span: [f64; 2]) -> DVec2 {
        let [from, to] = span.map(|t| (t * Self::COUNT as f64) as usize);
        let width = |bin: usize| {
            let (low, high, ..) = self.bins[bin];
            if high >= low {
                high - low
            } else {
                f64::INFINITY
            }
        };
        let bin = (from..to)
            .min_by(|&a, &b| width(a).total_cmp(&width(b)))
            .unwrap_or(from);
        self.centre((bin as f64 + 0.5) / Self::COUNT as f64)
    }
}

/// The first `count` pieces of `limb` in `whole`, back to front; `None` when
/// it is too short or one of them would have no paint.
fn cut(whole: &Layer, limb: &Limb, count: usize, drawn: [Option<DVec2>; 3]) -> Option<Vec<Cut>> {
    let points = whole.solid_points(SOLID);
    let bounds = whole.bbox(SOLID)?;
    let root = drawn[0].unwrap_or_else(|| {
        let top: Vec<DVec2> = points
            .iter()
            .copied()
            .filter(|p| p.y <= bounds.y0 + 0.05 * bounds.h())
            .collect();
        top.iter().copied().sum::<DVec2>() / top.len().max(1) as f64
    });
    let far = farthest(&points, root, |_| true)?;
    if far.distance(root) < 8.0 {
        return None;
    }
    let middle = drawn[1]
        .unwrap_or_else(|| Sections::measure(&points, root, far).centre(limb.middle[3 - count]));
    let last = drawn[2].unwrap_or_else(|| {
        if count == 3 {
            Sections::measure(&points, middle, far).narrowest(limb.last)
        } else {
            far
        }
    });
    let mut joints = vec![root, middle, last];
    if count == 3 {
        let beyond = |p: DVec2| {
            (p - last).dot(last - middle) > 0.0 && p.distance(last) < to_bone(p, [root, middle])
        };
        joints.push(farthest(&points, last, beyond)?);
    }
    let bones: Vec<[DVec2; 2]> = joints.windows(2).map(|ends| [ends[0], ends[1]]).collect();
    let directions: Vec<DVec2> = bones
        .iter()
        .map(|[a, b]| (b - a).normalize_or_zero())
        .collect();
    // How far past joint `i` a point is, across the line halving its bend.
    let past = |p: DVec2, i: usize| {
        let across = (directions[i - 1] + directions[i]).normalize_or(directions[i]);
        (p - joints[i]).dot(across)
    };
    let length: f64 = bones.iter().map(|[a, b]| a.distance(*b)).sum();
    let (h, w) = whole.alpha.shape();
    let nearest: Grid<(usize, f64)> = Grid::from_fn(h, w, |y, x| {
        let p = whole.centre(y, x);
        let mut best = (0, to_bone(p, bones[0]));
        for (i, &bone) in bones.iter().enumerate().skip(1) {
            let away = to_bone(p, bone);
            // Both bones end at the joint, so outside its bend they tie.
            let tied = best.0 + 1 == i && (away - best.1).abs() < 1e-6;
            let closer = if tied {
                past(p, i) >= 0.0
            } else {
                away < best.1
            };
            if closer {
                best = (i, away);
            }
        }
        let under = if best.0 + 1 < count {
            -past(p, best.0 + 1)
        } else {
            f64::INFINITY
        };
        (best.0, under)
    });
    (0..count)
        .rev()
        .map(|i| {
            // Only opaque paint goes under the piece above: an edge texel
            // drawn twice would darken the outline at rest.
            let keep = Grid::from_fn(h, w, |y, x| {
                let (piece, under) = nearest[(y, x)];
                let alpha = whole.alpha[(y, x)];
                (piece == i && alpha > 0.0)
                    || (piece + 1 == i && alpha >= 1.0 && under <= UNDER * length)
            });
            keep.bounds()?;
            Some((limb.pieces[i], joints[i], keep))
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use glam::dvec2;

    use super::*;
    use crate::grid::Rgba8;

    fn solid(name: &str, place: [f64; 4]) -> Layer {
        let image = Rgba8::new(place[3] as usize, place[2] as usize, [90, 90, 90, 255]);
        Layer::new(name, place, image)
    }

    #[test]
    fn an_arm_painted_on_the_hand_is_cut_at_the_elbow_and_the_wrist() {
        let stack = Stack::new(
            dvec2(300.0, 300.0),
            vec![
                solid("hand-r", [60.0, 40.0, 20.0, 200.0]),
                solid("hand-l", [220.0, 40.0, 20.0, 200.0]),
                solid("torso", [90.0, 30.0, 120.0, 180.0]),
            ],
        );
        let split = split_hands(stack);
        let names: Vec<&str> = split.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "hand-r",
                "forearm-r",
                "upper-arm-r",
                "hand-l",
                "forearm-l",
                "upper-arm-l",
                "torso"
            ]
        );
        let upper = split.piece("upper-arm-l").unwrap();
        let forearm = split.piece("forearm-l").unwrap();
        let hand = split.piece("hand-l").unwrap();
        assert_eq!(upper.tag, "topwear");
        assert_eq!(hand.tag, "handwear-l");
        let (u, f, h) = (
            upper.bbox(SOLID).unwrap(),
            forearm.bbox(SOLID).unwrap(),
            hand.bbox(SOLID).unwrap(),
        );
        // Each lower piece reaches under the one above it.
        assert!(f.y0 < u.y1 && h.y0 < f.y1);
        assert!(u.y0 <= 41.0 && h.y1 >= 239.0);
        let elbow = forearm.pivot.unwrap();
        assert!((elbow.y - (40.0 + 0.42 * 200.0)).abs() < 6.0, "{elbow}");
        assert!(upper.pivot.unwrap().y < elbow.y && elbow.y < hand.pivot.unwrap().y);
    }

    #[test]
    fn a_whole_arm_drawn_bent_is_cut_across_its_marked_joints() {
        // Down from the shoulder, then out to the side from the elbow.
        let image = Rgba8::from_fn(100, 120, |y, x| {
            let cloth = x < 20 || y >= 80;
            [90, 90, 90, if cloth { 255 } else { 0 }]
        });
        let arm = Layer::new("arm-l", [200.0, 40.0, 120.0, 100.0], image);
        let mut shade = solid("shade", [200.0, 40.0, 10.0, 10.0]);
        shade.masks = vec!["torso".to_owned(), "arm-l".to_owned()];
        let joints = BTreeMap::from([
            ("shoulder-l".to_owned(), dvec2(210.0, 45.0)),
            ("elbow-l".to_owned(), dvec2(210.0, 130.0)),
            ("wrist-l".to_owned(), dvec2(290.0, 130.0)),
        ]);
        let mut layers = vec![arm.clone(), shade];
        let mut originals = BTreeMap::from([("arm-l".to_owned(), arm.clone())]);
        separate(&mut layers, &mut originals, &joints).unwrap();
        let names: Vec<&str> = layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["hand-l", "forearm-l", "upper-arm-l", "shade"]);
        assert_eq!(layers[3].masks[1..], ["hand-l", "forearm-l", "upper-arm-l"]);
        assert_eq!([0, 1, 2].map(|i| layers[i].cut), [true, true, false]);
        assert!(
            layers[..3]
                .iter()
                .all(|l| originals[&l.name].image == l.image)
        );
        let on = |p: DVec2| [0, 1, 2].map(|i| layers[i].sample(p) > 0.5);
        assert_eq!(on(dvec2(210.0, 60.0)), [false, false, true]);
        assert_eq!(on(dvec2(260.0, 130.0)), [false, true, false]);
        assert_eq!(on(dvec2(310.0, 130.0)), [true, false, false]);
        // The corner is halved, and no paint is lost.
        assert_eq!(on(dvec2(202.0, 125.0)), [false, false, true]);
        assert_eq!(on(dvec2(215.0, 138.0)), [false, true, false]);
        for p in arm.solid_points(SOLID) {
            assert!(on(p).contains(&true), "{p}");
        }
    }

    #[test]
    fn a_leg_beside_its_foot_is_cut_at_the_knee_alone() {
        let mut layers = vec![
            solid("foot-r", [100.0, 290.0, 20.0, 10.0]),
            solid("leg-r", [100.0, 90.0, 20.0, 200.0]),
        ];
        separate(&mut layers, &mut BTreeMap::new(), &BTreeMap::new()).unwrap();
        let names: Vec<&str> = layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["foot-r", "shin-r", "thigh-r"]);
        assert!(!layers[0].cut && layers[1].cut);
        let knee = layers[1].pivot.unwrap();
        assert!((knee.y - 190.0).abs() < 5.0, "{knee}");
        let mut stub = vec![solid("leg-r", [100.0, 90.0, 4.0, 4.0])];
        let error = separate(&mut stub, &mut BTreeMap::new(), &BTreeMap::new()).unwrap_err();
        assert!(error.to_string().contains("mark hip-r, knee-r, ankle-r"));
    }

    #[test]
    fn a_hand_alone_or_an_arm_already_in_pieces_is_left_alone() {
        let hand = Stack::new(
            dvec2(300.0, 300.0),
            vec![
                solid("hand-l", [220.0, 150.0, 20.0, 30.0]),
                solid("torso", [90.0, 30.0, 120.0, 180.0]),
            ],
        );
        assert_eq!(split_hands(hand.clone()), hand);
        let pieces = Stack::new(
            dvec2(300.0, 300.0),
            vec![
                solid("upper-arm-l", [220.0, 40.0, 20.0, 80.0]),
                solid("hand-l", [220.0, 40.0, 20.0, 200.0]),
                solid("torso", [90.0, 30.0, 120.0, 180.0]),
            ],
        );
        assert_eq!(split_hands(pieces.clone()), pieces);
    }
}
