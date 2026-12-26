use std::collections::BTreeMap;
use std::ops::Range;

use super::expr;
use super::frame::{Anchors, Roll};
use super::layers::{Layer, Rect, Stack};
use super::mouth_art::texels;
use crate::error::Result;
use crate::grid::Grid;
use crate::layers::onto;
use crate::ops::filter::{Edge, gaussian_1d};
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

/// What shows of an open eye between its lashes, in each column of the
/// roll-aligned frame.
#[derive(Debug, Clone)]
pub struct Slit {
    xs: Vec<f64>,
    top: Vec<f64>,
    bottom: Vec<f64>,
    lap: Vec<f64>,
    ink: Vec<f64>,
}

impl Slit {
    /// Between the `lashes` over an `opening`, the upper one first.
    pub fn of(opening: &Layer, lashes: &[&Layer], roll: &Roll) -> Option<Self> {
        let bounds = roll.box_to_aligned(&opening.bbox(0.5)?);
        let step = bounds.w() / 256.0;
        let open = |layer| expr::grid(layer, roll, &bounds, step);
        let (xs, ys, whole) = open(opening);
        let stroke = lashes.first().and_then(|lash| {
            let y0 = roll.box_to_aligned(&lash.bbox(0.5)?).y0.min(bounds.y0);
            Some(expr::grid(lash, roll, &Rect { y0, ..bounds }, step))
        });
        // How far the solid ink of the lash goes up from `top`.
        let ink = |column, top: f64| {
            let (_, ys, ink) = stroke.as_ref()?;
            let above = ys.iter().take_while(|y| **y < top).enumerate();
            let rows: Vec<bool> = above.map(|(row, _)| ink[(row, column)] >= 0.5).collect();
            Some(top + 0.5 * step - ys[longest(&rows)?.start])
        };
        let mut shows = whole.clone();
        for lash in lashes {
            shows.zip_apply(&open(lash).2, |open, ink| *open = open.min(1.0 - ink));
        }
        let run = |open: &Grid<f64>, column| {
            let rows: Vec<bool> = (0..ys.len())
                .map(|row| open[(row, column)] >= 0.5)
                .collect();
            longest(&rows)
        };
        let mut found = Vec::new();
        for (column, &x) in xs.iter().enumerate() {
            let runs = run(&shows, column).zip(run(&whole, column));
            // Less than that is a chink in the lash.
            let runs = runs.filter(|(shows, whole)| shows.len() * 5 > whole.len());
            if let Some((shows, whole)) = runs {
                let [top, bottom] =
                    [shows.start, shows.end].map(|row| ys[0] + step * (row as f64 - 0.5));
                let lap = step * shows.start.saturating_sub(whole.start) as f64;
                let ink = ink(column, top).unwrap_or(0.0);
                found.push((x, [top, bottom, lap, ink]));
            }
        }
        if found.is_empty() {
            return None;
        }
        // The round corners of the white must not bend the lash.
        let [top, bottom, lap, ink] = [0, 1, 2, 3].map(|edge| {
            let (at, drawn): (Vec<_>, Vec<_>) = found.iter().map(|(x, y)| (*x, y[edge])).unzip();
            let filled: Vec<f64> = xs.iter().map(|&x| interp(x, &at, &drawn)).collect();
            gaussian_1d(&filled, 8.0, Edge::Nearest)
        });
        Some(Self {
            xs,
            top,
            bottom,
            lap,
            ink,
        })
    }

    /// Where it begins and ends at `x`, how far the eye goes on under the upper
    /// lash, and how thick that lash is there. Past a corner it is as there.
    #[must_use]
    pub fn at(&self, x: f64) -> [f64; 4] {
        [&self.top, &self.bottom, &self.lap, &self.ink].map(|edge| interp(x, &self.xs, edge))
    }
}

/// The longest run of `true`.
fn longest(row: &[bool]) -> Option<Range<usize>> {
    let mut best = 0..0;
    let mut start = 0;
    for (i, &on) in row.iter().enumerate() {
        if !on {
            start = i + 1;
        } else if i + 1 - start > best.len() {
            best = start..i + 1;
        }
    }
    (!best.is_empty()).then_some(best)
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
    fn a_slit_lies_between_the_lashes_and_ends_at_the_corners() {
        let solid = |name, place: [f64; 4]| {
            let image = Rgba8::new(place[3] as usize, place[2] as usize, [255; 4]);
            Layer::new(name, place, image)
        };
        let opening = solid("eye-aperture-r", [100.0, 100.0, 40.0, 20.0]);
        let upper = solid("eyelash-r", [96.0, 96.0, 44.0, 10.0]);
        let lower = solid("eyelash-bottom-r", [100.0, 118.0, 40.0, 6.0]);
        let roll = Roll {
            angle: 0.0,
            pivot: glam::DVec2::ZERO,
        };
        let slit = Slit::of(&opening, &[&upper, &lower], &roll).unwrap();
        for (found, drawn) in slit.at(120.0).into_iter().zip([106.0, 118.0, 6.0, 10.0]) {
            assert!((found - drawn).abs() < 0.3, "{found} for {drawn}");
        }
        assert_eq!(slit.at(90.0), slit.at(100.0));
        let whole = solid("eyelash-r", [90.0, 90.0, 60.0, 40.0]);
        assert!(Slit::of(&opening, &[&whole], &roll).is_none());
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
