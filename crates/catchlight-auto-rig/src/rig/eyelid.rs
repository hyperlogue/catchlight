use std::collections::BTreeMap;

use super::expr;
use super::frame::{Anchors, Roll};
use super::layers::{Layer, Rect, Stack, onto};
use super::mouth_art::texels;
use crate::error::Result;
use crate::ops::math::{interp, smoothstep};

#[must_use]
pub fn lower_edge(layer: &Layer, roll: &Roll) -> Option<(Vec<f64>, Vec<f64>)> {
    let bounds = roll.box_to_aligned(&layer.bbox(0.5)?).pad(0.02, 0.2);
    let step = bounds.w() / 384.0;
    let (xs, ys, alpha) = expr::grid(layer, roll, &bounds, step);
    let edge = |(column, &x): (usize, &f64)| {
        let row = (0..ys.len()).rfind(|&row| alpha[(row, column)] >= 0.5)?;
        let (a, b) = (
            alpha[(row, column)],
            alpha[((row + 1).min(ys.len() - 1), column)],
        );
        let past = ((a - 0.5) / (a - b).max(1e-8)).clamp(0.0, 1.0);
        Some((x, ys[row] + step * past))
    };
    let edges: (Vec<f64>, Vec<f64>) = xs.iter().enumerate().filter_map(edge).unzip();
    (!edges.0.is_empty()).then_some(edges)
}

pub fn with_lower_edges(stack: Stack, anchors: &Anchors) -> Result<Stack> {
    let Some(face) = stack.get("face") else {
        return Ok(stack);
    };
    let mut additions = BTreeMap::new();
    for (&side, eye) in &anchors.eyes {
        let name = format!("eyelid-edge-{side}");
        let aperture = stack.get(&format!("eye-aperture-{side}"));
        if let Some((xs, bottom)) = aperture.and_then(|layer| lower_edge(layer, &anchors.roll))
            && stack.get(&name).is_none()
        {
            let unit = eye.opening.w() / 50.0;
            let edge = edge_paint(face, &name, &anchors.roll, unit, &xs, &bottom)?;
            additions.insert(side, edge);
        }
    }
    let mut out = Vec::with_capacity(stack.layers.len() + additions.len());
    for layer in stack.layers {
        let side = ["eyelash-bottom-", "eyelash-"]
            .iter()
            .find_map(|tag| layer.tag.strip_prefix(tag));
        out.extend(side.and_then(|side| additions.remove(side)));
        out.push(layer);
    }
    Ok(Stack::new(stack.world, out))
}

fn edge_paint(
    face: &Layer,
    name: &str,
    roll: &Roll,
    unit: f64,
    xs: &[f64],
    bottom: &[f64],
) -> Result<Layer> {
    let (first, last) = (xs[0], xs[xs.len() - 1]);
    let top = bottom.iter().copied().fold(f64::INFINITY, f64::min);
    let low = bottom.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let bounds = Rect::new(first - unit, top - unit, last + unit, low + 1.5 * unit);
    let (place, points) = texels(roll, &bounds, 24.0 / unit)?;
    let skin = face.image.map(|p| p.map(|v| f32::from(v) / 255.0));
    let mut skin = onto(&skin, face.place, place, points.shape());
    let shares = points.par_map(|p| {
        let distance = (interp(p.x, xs, bottom) - p.y) / unit;
        (1.0 - smoothstep((distance - 0.18) / 0.35))
            * (1.0 - smoothstep((-distance - 0.3) / 0.7))
            * smoothstep((p.x - first + unit) / unit)
            * smoothstep((last + unit - p.x) / unit)
    });
    skin.zip_apply(&shares, |pixel, share| {
        pixel[3] = (f64::from(pixel[3]) * share) as f32;
    });
    let image = skin.map(|pixel| pixel.map(|v| (v * 255.0).round_ties_even() as u8));
    Ok(Layer::new(name, place, image))
}

#[cfg(test)]
mod tests {
    use super::super::frame::{measure, tests::portrait};
    use super::*;
    use crate::grid::Rgba8;

    #[test]
    fn the_lower_edge_follows_the_opening_and_sits_under_the_lashes() {
        let place = [112.0, 90.0, 24.0, 12.0];
        let opening = Rgba8::new(12, 24, [255; 4]);
        let mut stack = portrait();
        let anchors = measure(&stack).unwrap();
        stack.layers.extend([
            Layer::new("eye-aperture-r", place, opening),
            Layer::new(
                "eyelash-r",
                [110.0, 88.0, 28.0, 3.0],
                Rgba8::new(3, 28, [0, 0, 0, 255]),
            ),
        ]);
        let (xs, ys) = lower_edge(stack.get("eye-aperture-r").unwrap(), &anchors.roll).unwrap();
        assert!(xs.len() > 100 && ys.iter().all(|y| (y - 102.0).abs() < 0.6));

        let stack = with_lower_edges(Stack::new(stack.world, stack.layers), &anchors).unwrap();
        let edge = stack.position("eyelid-edge-r").unwrap();
        assert_eq!(stack.layers[edge + 1].tag, "eyelash-r");
        assert!(stack.layers[edge].alpha.data().iter().any(|a| *a > 0.5));
        assert!(stack.get("eyelid-edge-l").is_none());
    }

    #[test]
    fn a_blank_opening_has_no_edge() {
        let layer = Layer::new(
            "eye-aperture-r",
            [0.0, 0.0, 4.0, 4.0],
            Rgba8::new(4, 4, [0; 4]),
        );
        let anchors = measure(&portrait()).unwrap();
        assert!(lower_edge(&layer, &anchors.roll).is_none());
    }
}
