use glam::dvec2;

use super::frame::SIDES;
use super::layers::{Layer, SOLID, Stack};
use crate::grid::Mask;
use crate::layers::Blend;
use crate::ops::math::{linspace, median, quantile};

pub(super) const HIP_SWING: f64 = 0.075;

#[derive(Clone, Copy)]
pub(super) struct Stance {
    travel: [f64; 2],
    clearance: f64,
}

impl Stance {
    pub(super) fn measure(stack: &Stack, roots: [f64; 2]) -> Option<Self> {
        let (kind, [left, right]) = ["foot", "shin", "thigh"].into_iter().find_map(|kind| {
            let [l, r] = SIDES.map(|side| stack.piece(&format!("{kind}-{side}")));
            Some((kind, [l?, r?]))
        })?;
        let (l, r) = (left.bbox(SOLID)?, right.bbox(SOLID)?);
        let (top, bottom) = (l.y0.max(r.y0), l.y1.min(r.y1));
        let height = bottom - top;
        if height <= 0.0 || l.cx() <= r.cx() {
            return None;
        }
        let foot = if kind == "foot" { 0.1 } else { 0.65 };
        let rows = linspace(top + foot * height, bottom - 0.02 * height, 49);
        let mut limits = Vec::new();
        let mut travel = [Vec::new(), Vec::new()];
        for y in rows {
            let (Some([li, lo]), Some([ro, ri])) = (ink_span(left, y), ink_span(right, y)) else {
                continue;
            };
            let stride = roots.map(|root| HIP_SWING.sin() * (y - root).max(0.0));
            let gap = li - ri;
            let width = ((lo - li) + (ri - ro)) * 0.5;
            let margin = (0.18 * gap.max(0.0)).min(0.12 * width);
            let both = stride[0] + stride[1];
            if both > 0.0 {
                limits.push((gap - margin) / both);
                for (travel, d) in travel.iter_mut().zip(stride) {
                    travel.push(d);
                }
            }
        }
        if limits.len() < 5 {
            return None;
        }
        let limit = quantile(&limits, 0.05);
        if !(0.0..1.0).contains(&limit) {
            return None;
        }
        let travel = travel.each_ref().map(|rows| median(rows));
        Some(Self {
            travel,
            clearance: limit * (travel[0] + travel[1]),
        })
    }

    pub(super) fn keys(self) -> [f64; 5] {
        let close = (self.clearance / (self.travel[0] + self.travel[1])).clamp(0.02, 0.8);
        [-1.0, -close, 0.0, close, 1.0]
    }

    pub(super) fn swing(self, values: [f64; 2]) -> [f64; 2] {
        let [l, r] = [values[0] * self.travel[0], values[1] * self.travel[1]];
        let approach = r - l;
        if approach <= 0.0 {
            return values;
        }
        // Two feet can translate together. Only their relative approach
        // spends the clearance between the painted inner edges.
        let common = l.min(r).max(0.0) + l.max(r).min(0.0);
        let allowed = self.clearance * (approach / self.clearance.max(f64::EPSILON)).tanh();
        [0, 1].map(|i| {
            if self.travel[i] == 0.0 {
                return values[i];
            }
            (common + ([l, r][i] - common) * (allowed / approach)) / self.travel[i]
        })
    }
}

/// Canvas units a leg's paint reaches on under what covers it.
const UNDERPAINT: f64 = 8.0;
/// Paint above a leg this opaque hides it.
const OPAQUE: f64 = 0.99;

/// `stack` with each thigh and shin painted on, by extending its edge,
/// a little way under whatever covers it opaquely at rest. Where two cut
/// pieces part or shear, the lower one then shows instead of a crack.
#[must_use]
pub fn underpaint(stack: Stack) -> Stack {
    let mut layers = stack.layers.clone();
    for kind in ["thigh", "shin"] {
        for side in SIDES {
            let Some(layer) = stack.piece(&format!("{kind}-{side}")) else {
                continue;
            };
            if layer.blend != Blend::Normal {
                continue;
            }
            let above = &stack.layers[layer.rank + 1..];
            layers[layer.rank] = extended(layer, above);
        }
    }
    Stack::new(stack.world, layers)
}

fn extended(layer: &Layer, above: &[Layer]) -> Layer {
    let scale = layer.texels_per_unit();
    let by = (UNDERPAINT * scale.x.max(scale.y)).ceil() as usize;
    let mut image = layer.image.pad(by, by, by, by, [0; 4]);
    let (h, w) = image.shape();
    let [x0, y0, ..] = layer.place;
    let corner = dvec2(x0, y0) - dvec2(by as f64, by as f64) / scale;
    let at = |y: usize, x: usize| corner + dvec2(x as f64 + 0.5, y as f64 + 0.5) / scale;
    let covers: Vec<&Layer> = above
        .iter()
        .filter(|cover| cover.blend == Blend::Normal && cover.opacity >= OPAQUE)
        .collect();
    let hidden = Mask::from_fn(h, w, |y, x| {
        covers.iter().any(|cover| cover.sample(at(y, x)) >= OPAQUE)
    });
    let mut grew = false;
    for _ in 0..by {
        let mut grown = Vec::new();
        for y in 0..h {
            for x in 0..w {
                if image[(y, x)][3] == u8::MAX || !hidden[(y, x)] {
                    continue;
                }
                let mut sum = [0.0; 3];
                let mut count = 0.0;
                for (dy, dx) in [(0, 1), (2, 1), (1, 0), (1, 2)] {
                    let (ny, nx) = ((y + dy).wrapping_sub(1), (x + dx).wrapping_sub(1));
                    if ny < h && nx < w && image[(ny, nx)][3] == u8::MAX {
                        for (total, value) in sum.iter_mut().zip(image[(ny, nx)]) {
                            *total += f64::from(value);
                        }
                        count += 1.0;
                    }
                }
                if count > 0.0 {
                    let [r, g, b] = sum.map(|total| (total / count).round() as u8);
                    grown.push(((y, x), [r, g, b, u8::MAX]));
                }
            }
        }
        if grown.is_empty() {
            break;
        }
        grew = true;
        for (at, pixel) in grown {
            image[at] = pixel;
        }
    }
    if !grew {
        return layer.clone();
    }
    let size = dvec2(w as f64, h as f64) / scale;
    Layer {
        place: [corner.x, corner.y, size.x, size.y],
        alpha: image.alpha_unit(),
        image,
        ..layer.clone()
    }
}

fn ink_span(layer: &Layer, y: f64) -> Option<[f64; 2]> {
    let [x0, y0, _, _] = layer.place;
    let scale = layer.texels_per_unit();
    let row = ((y - y0) * scale.y).floor();
    if !(0.0..layer.image.h() as f64).contains(&row) {
        return None;
    }
    let pixels = layer.image.row(row as usize);
    let solid = |p: &[u8; 4]| p[3] >= 155;
    let (left, right) = (
        pixels.iter().position(solid)?,
        pixels.iter().rposition(solid)?,
    );
    Some([
        x0 + left as f64 / scale.x,
        x0 + (right + 1) as f64 / scale.x,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use glam::dvec2;
    #[test]
    fn only_relative_inward_swing_spends_the_gap_between_two_shoes() {
        let world = dvec2(200.0, 200.0);
        let shoe = |side, x| {
            let image = Rgba8::from_fn(22, 25, |_, col| {
                [22, 28, 35, if (2..23).contains(&col) { 255 } else { 0 }]
            });
            Layer::new(format!("foot-{side}"), [x, 160.0, 25.0, 22.0], image)
        };
        let roots = [45.0; 2];
        let pair = |l, r| Stack::new(world, vec![shoe("l", l), shoe("r", r)]);
        let stance = Stance::measure(&pair(102.0, 76.0), roots).unwrap();
        assert!(stance.keys().windows(2).all(|p| p[0] < p[1]));
        for v in [[0.0, 0.0], [1.0, -1.0], [0.4, 0.4], [-0.8, -0.8]] {
            assert_eq!(stance.swing(v), v);
        }
        for v in [[-1.0, 1.0], [-1.0, 0.0], [0.0, 1.0]] {
            let [l, r] = stance.swing(v);
            assert!(r * stance.travel[1] - l * stance.travel[0] <= stance.clearance);
            assert_eq!(l.signum(), v[0].signum());
            assert_eq!(r.signum(), v[1].signum());
        }
        assert!(Stance::measure(&pair(145.0, 35.0), roots).is_none());
        assert!(Stance::measure(&pair(76.0, 102.0), roots).is_none());
        assert!(Stance::measure(&Stack::new(world, vec![shoe("l", 102.0)]), roots).is_none());
    }

    #[test]
    fn a_thigh_is_painted_on_under_the_other_but_not_into_the_open() {
        let world = dvec2(200.0, 200.0);
        let cloth = |name: &str, x: f64, colour: [u8; 3]| {
            let [r, g, b] = colour;
            Layer::new(
                name,
                [x, 50.0, 40.0, 100.0],
                Rgba8::new(100, 40, [r, g, b, 255]),
            )
        };
        let left = cloth("thigh-l", 100.0, [90, 80, 70]);
        let right = cloth("thigh-r", 60.0, [30, 30, 30]);
        let stack = underpaint(Stack::new(world, vec![left, right]));
        let [left, right] = ["thigh-l", "thigh-r"].map(|name| stack.piece(name).unwrap());
        assert_eq!(right.place, [60.0, 50.0, 40.0, 100.0]);
        // Under the right thigh, the left one reaches on with its own paint,
        // a little short of the cover's edge.
        assert_eq!(left.place, [92.0, 42.0, 56.0, 116.0]);
        let paint = |x: f64, y: f64| left.image[(y as usize, x as usize)];
        assert_eq!(paint(8.0 - 5.0, 58.0), [90, 80, 70, 255]);
        assert_eq!(paint(0.0, 58.0)[3], 255);
        assert_eq!(paint(8.0, 4.0)[3], 0);
        assert_eq!(paint(53.0, 58.0)[3], 0);
        assert_eq!(left.alpha[(58, 3)], 1.0);
    }
}
