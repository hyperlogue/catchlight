//! Arms painted whole on the hand's layer, as a See-through export paints
//! its `handwear`: the sleeve, the forearm and the hand on one layer, which
//! would leave only the wrist to swing the arm from the shoulder.
//!
//! Each such arm is cut across its shoulder-to-fingertip axis at the elbow
//! and at the wrist, the narrowest section near it, into an upper arm, a
//! forearm and a hand with drawn joints. The pieces are stacked hand, forearm,
//! upper arm, back to front, and each lower piece keeps a band of the paint
//! above its cut under the piece above, so a bend opens no gap, while at rest
//! the upper piece covers that band and the arm draws as it was.

use glam::{DVec2, dvec2};

use super::frame::SIDES;
use super::layers::{Layer, SOLID, Stack, cut_layer, default_tag};
use crate::grid::Grid;

/// Where the elbow is, as a share of the way from the shoulder to the
/// fingertips.
const ELBOW: f64 = 0.42;
/// Where the wrist is looked for, the narrowest section in this span.
const WRIST: (f64, f64) = (0.7, 0.9);
/// The band of the axis a lower piece keeps under the piece above.
const UNDER: f64 = 0.04;
/// A hand layer is a whole arm when it is at least this share of the
/// torso's height, and starts within this share of it from the torso's top.
const ARM_LENGTH: f64 = 0.6;
const SHOULDER_DROP: f64 = 0.25;

/// `stack` with each arm painted whole on its hand's layer cut into an
/// upper arm, a forearm and a hand. A side that already has an upper arm or
/// a forearm, a hand with a drawn wrist, or a hand too short to be an arm is
/// left as it is.
#[must_use]
pub fn split(stack: Stack) -> Stack {
    let Some(torso) = stack.piece("torso").and_then(|t| t.bbox(SOLID)) else {
        return stack;
    };
    let mut layers = stack.layers.clone();
    let mut changed = false;
    for side in SIDES {
        let piece = |name: &str| format!("{name}-{side}");
        if stack.piece(&piece("upper-arm")).is_some() || stack.piece(&piece("forearm")).is_some() {
            continue;
        }
        let Some(at) = layers.iter().position(|l| l.name == piece("hand")) else {
            continue;
        };
        let hand = &layers[at];
        let Some(bounds) = hand.bbox(SOLID) else {
            continue;
        };
        if hand.pivot.is_some()
            || bounds.h() < ARM_LENGTH * torso.h()
            || bounds.y0 > torso.y0 + SHOULDER_DROP * torso.h()
        {
            continue;
        }
        let Some(pieces) = cut(hand, side) else {
            continue;
        };
        let names: Vec<String> = pieces.iter().map(|p| p.name.clone()).collect();
        layers.splice(at..=at, pieces);
        for layer in &mut layers {
            if layer.masks.contains(&piece("hand")) {
                for name in &names {
                    if !layer.masks.contains(name) {
                        layer.masks.push(name.clone());
                    }
                }
            }
        }
        changed = true;
    }
    if changed {
        Stack::new(stack.world, layers)
    } else {
        stack
    }
}

/// The hand, forearm and upper arm cut from `arm`, back to front, each with
/// its joint; `None` when the arm has no length.
fn cut(arm: &Layer, side: &str) -> Option<[Layer; 3]> {
    let points = arm.solid_points(SOLID);
    let top = points.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let bottom = points.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
    let near_top: Vec<DVec2> = points
        .iter()
        .copied()
        .filter(|p| p.y <= top + 0.05 * (bottom - top))
        .collect();
    let shoulder = near_top.iter().copied().sum::<DVec2>() / near_top.len().max(1) as f64;
    let tip = points.iter().copied().max_by(|a, b| {
        a.distance_squared(shoulder)
            .total_cmp(&b.distance_squared(shoulder))
    })?;
    let axis = tip - shoulder;
    let length = axis.length();
    if length < 8.0 {
        return None;
    }
    let along = |p: DVec2| (p - shoulder).dot(axis) / (length * length);
    let across = |p: DVec2| (p - shoulder).perp_dot(axis) / length;

    let bins = 100;
    let mut spans = vec![(f64::INFINITY, f64::NEG_INFINITY); bins];
    let mut sums = vec![(DVec2::ZERO, 0.0); bins];
    for &p in &points {
        let t = along(p);
        if !(0.0..1.0).contains(&t) {
            continue;
        }
        let bin = (t * bins as f64) as usize;
        let c = across(p);
        spans[bin] = (spans[bin].0.min(c), spans[bin].1.max(c));
        sums[bin] = (sums[bin].0 + p, sums[bin].1 + 1.0);
    }
    let width = |bin: usize| {
        let (low, high) = spans[bin];
        if high >= low {
            high - low
        } else {
            f64::INFINITY
        }
    };
    let span = (WRIST.0 * bins as f64) as usize..(WRIST.1 * bins as f64) as usize;
    let wrist_bin = span.min_by(|&a, &b| width(a).total_cmp(&width(b)))?;
    let wrist = (wrist_bin as f64 + 0.5) / bins as f64;
    let centre = |t: f64| {
        let bin = ((t * bins as f64) as usize).min(bins - 1);
        let (sum, count) = sums[bin];
        if count > 0.0 {
            sum / count
        } else {
            shoulder + axis * t
        }
    };

    let (h, w) = arm.alpha.shape();
    let t: Grid<f64> = Grid::from_fn(h, w, |y, x| {
        along(arm.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5)))
    });
    // Only opaque paint goes under the piece above: an edge texel drawn
    // twice would darken the outline at rest.
    let piece = |name: &str, keep: &dyn Fn(f64, bool) -> bool, pivot: DVec2| {
        let mask = Grid::from_fn(h, w, |y, x| {
            let alpha = arm.alpha[(y, x)];
            alpha > 0.0 && keep(t[(y, x)], alpha >= 1.0)
        });
        let mut layer = cut_layer(arm, &mask, &format!("{name}-{side}"))?;
        layer.tag = default_tag(&layer.name).to_owned();
        layer.pivot = Some(pivot);
        Some(layer)
    };
    Some([
        piece(
            "hand",
            &|t, opaque| t >= wrist || (opaque && t >= wrist - UNDER),
            centre(wrist),
        )?,
        piece(
            "forearm",
            &|t, opaque| {
                (ELBOW..wrist).contains(&t) || (opaque && (ELBOW - UNDER..wrist).contains(&t))
            },
            centre(ELBOW),
        )?,
        piece("upper-arm", &|t, _| t < ELBOW, shoulder)?,
    ])
}

#[cfg(test)]
mod tests {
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
        let split = split(stack);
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
    fn a_hand_alone_or_an_arm_already_in_pieces_is_left_alone() {
        let hand = Stack::new(
            dvec2(300.0, 300.0),
            vec![
                solid("hand-l", [220.0, 150.0, 20.0, 30.0]),
                solid("torso", [90.0, 30.0, 120.0, 180.0]),
            ],
        );
        assert_eq!(split(hand.clone()), hand);
        let pieces = Stack::new(
            dvec2(300.0, 300.0),
            vec![
                solid("upper-arm-l", [220.0, 40.0, 20.0, 80.0]),
                solid("hand-l", [220.0, 40.0, 20.0, 200.0]),
                solid("torso", [90.0, 30.0, 120.0, 180.0]),
            ],
        );
        assert_eq!(split(pieces.clone()), pieces);
    }
}
