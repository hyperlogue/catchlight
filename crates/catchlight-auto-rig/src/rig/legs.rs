use glam::{DVec2, dvec2};

use super::frame::SIDES;
use super::layers::{Layer, SOLID, Stack};
use crate::grid::Mask;
use crate::layers::Blend;
use crate::ops::label::runs;
use crate::ops::math::{interp, linspace, median, quantile};
use crate::ops::morph::close_1d;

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

/// How far from where two leg pieces meet, as a share of the narrower
/// one's width in that row, a gap may open and still be the gap between
/// the legs.
const CROTCH_REACH: f64 = 0.35;
/// The most of its paint a leg piece may hand to the other.
const STRAY: f64 = 0.25;

/// Where the legs are cut apart: a canvas x for each row from `top`.
struct Cut {
    top: f64,
    step: f64,
    x: Vec<f64>,
}

impl Cut {
    fn at(&self, y: f64) -> f64 {
        let row = ((y - self.top) / self.step).floor();
        self.x[row.clamp(0.0, (self.x.len() - 1) as f64) as usize]
    }
}

/// `stack` with each thigh, shin and foot pair cut apart along the gap the
/// drawing leaves between the legs, and straight up from where that gap
/// opens. Paint of one leg that its piece's cut left on the other's piece
/// then swings with its own leg.
#[must_use]
pub fn parted(mut stack: Stack) -> Stack {
    for kind in ["thigh", "shin", "foot"] {
        let [Some(left), Some(right)] = SIDES.map(|side| stack.piece(&format!("{kind}-{side}")))
        else {
            continue;
        };
        if left.blend != Blend::Normal || right.blend != Blend::Normal {
            continue;
        }
        let Some(cut) = crotch(left, right) else {
            continue;
        };
        let cut = &cut;
        let keeps = |is_left: bool| move |point: DVec2| (point.x > cut.at(point.y)) == is_left;
        let strays = |layer: &Layer, mine: &dyn Fn(DVec2) -> bool| {
            let (mut stray, mut own) = (0.0, 0.0);
            for (y, x, &alpha) in layer.alpha.cells() {
                own += f64::from(alpha);
                if !mine(layer.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5))) {
                    stray += f64::from(alpha);
                }
            }
            (stray, own)
        };
        let (gives_l, has_l) = strays(left, &keeps(true));
        let (gives_r, has_r) = strays(right, &keeps(false));
        if gives_l + gives_r == 0.0 || gives_l > STRAY * has_l || gives_r > STRAY * has_r {
            continue;
        }
        let pair = [
            (left.rank, handed(left, right, keeps(true))),
            (right.rank, handed(right, left, keeps(false))),
        ];
        for (rank, layer) in pair {
            stack.layers[rank] = layer;
        }
    }
    Stack::new(stack.world, stack.layers)
}

fn crotch(left: &Layer, right: &Layer) -> Option<Cut> {
    let (l, r) = (left.bbox(SOLID)?, right.bbox(SOLID)?);
    if l.cx() <= r.cx() {
        return None;
    }
    let scale = left.texels_per_unit().max(right.texels_per_unit());
    let (x0, top) = (l.x0.min(r.x0), l.y0.min(r.y0));
    let columns = ((l.x1.max(r.x1) - x0) * scale.x).ceil() as usize;
    let rows = ((l.y1.max(r.y1) - top) * scale.y).ceil() as usize;
    let step = 1.0 / scale.y;
    let found: Vec<Option<f64>> = (0..rows)
        .map(|row| {
            let y = top + (row as f64 + 0.5) * step;
            let [ink_l, ink_r] = [left, right].map(|layer| {
                (0..columns)
                    .map(|column| {
                        let x = x0 + (column as f64 + 0.5) / scale.x;
                        layer.sample(dvec2(x, y)) >= 0.5
                    })
                    .collect::<Vec<_>>()
            });
            let (ll, lr) = (
                ink_l.iter().position(|&v| v)?,
                ink_l.iter().rposition(|&v| v)?,
            );
            let (rl, rr) = (
                ink_r.iter().position(|&v| v)?,
                ink_r.iter().rposition(|&v| v)?,
            );
            let seam = (rr + 1 + ll) as f64 * 0.5;
            let reach = CROTCH_REACH * (lr + 1 - ll).min(rr + 1 - rl) as f64;
            let ink: Vec<bool> = ink_l.iter().zip(&ink_r).map(|(&l, &r)| l || r).collect();
            runs(&ink)
                .windows(2)
                .map(|pair| {
                    let (a, b) = (pair[0].end as f64, pair[1].start as f64);
                    ((a - seam).max(seam - b).max(0.0), (a + b) * 0.5)
                })
                .filter(|&(off, _)| off <= reach)
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, middle)| x0 + middle / scale.x)
        })
        .collect();
    let open: Vec<bool> = found.iter().map(Option::is_some).collect();
    let longest = runs(&close_1d(&open, 5))
        .into_iter()
        .max_by_key(ExactSizeIterator::len)
        .filter(|run| run.len() as f64 >= 0.1 * rows as f64)?;
    let (ys, xs): (Vec<f64>, Vec<f64>) = longest
        .filter_map(|row| Some((row as f64, found[row]?)))
        .unzip();
    Some(Cut {
        top,
        step,
        x: (0..rows).map(|row| interp(row as f64, &ys, &xs)).collect(),
    })
}

/// `own` holding only the paint on its side of the cut, its own and what
/// `other` drew there, laid as they composite at rest.
fn handed(own: &Layer, other: &Layer, mine: impl Fn(DVec2) -> bool) -> Layer {
    let scale = own.texels_per_unit();
    let [x0, y0, w, h] = own.place;
    let (mut low, mut high) = (dvec2(x0, y0), dvec2(x0 + w, y0 + h));
    for (y, x, &alpha) in other.alpha.cells() {
        let point = other.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
        if alpha > 0.0 && mine(point) {
            low = low.min(other.to_canvas(dvec2(x as f64, y as f64)));
            high = high.max(other.to_canvas(dvec2(x as f64 + 1.0, y as f64 + 1.0)));
        }
    }
    let texels = |by: f64, axis: f64| (by * axis - 1e-6).ceil().max(0.0) as usize;
    let (left, top) = (texels(x0 - low.x, scale.x), texels(y0 - low.y, scale.y));
    let (right, bottom) = (
        texels(high.x - (x0 + w), scale.x),
        texels(high.y - (y0 + h), scale.y),
    );
    let mut image = own.image.pad(top, bottom, left, right, [0; 4]);
    let mut alpha = own.alpha.pad(top, bottom, left, right, 0.0);
    let corner = dvec2(x0, y0) - dvec2(left as f64, top as f64) / scale;
    let above = other.rank > own.rank;
    for y in 0..image.h() {
        for x in 0..image.w() {
            let point = corner + dvec2(x as f64 + 0.5, y as f64 + 0.5) / scale;
            if !mine(point) {
                image[(y, x)] = [0; 4];
                alpha[(y, x)] = 0.0;
                continue;
            }
            let at = other.to_texel(point).floor();
            if at.x < 0.0 || at.y < 0.0 {
                continue;
            }
            let (ty, tx) = (at.y as usize, at.x as usize);
            if ty >= other.image.h() || tx >= other.image.w() || other.alpha[(ty, tx)] == 0.0 {
                continue;
            }
            let (theirs, mine_now) = (other.image[(ty, tx)], image[(y, x)]);
            let (top, under) = if above {
                (theirs, mine_now)
            } else {
                (mine_now, theirs)
            };
            image[(y, x)] = over(top, under);
            let (a, b) = (other.alpha[(ty, tx)], alpha[(y, x)]);
            let (a, b) = if above { (a, b) } else { (b, a) };
            alpha[(y, x)] = a + b * (1.0 - a);
        }
    }
    Layer {
        place: [
            corner.x,
            corner.y,
            image.w() as f64 / scale.x,
            image.h() as f64 / scale.y,
        ],
        image,
        alpha,
        ..own.clone()
    }
}

fn over(top: [u8; 4], under: [u8; 4]) -> [u8; 4] {
    let (a, b) = (f64::from(top[3]) / 255.0, f64::from(under[3]) / 255.0);
    let out = a + b * (1.0 - a);
    if out <= 0.0 {
        return [0; 4];
    }
    let mix = |i: usize| {
        ((f64::from(top[i]) * a + f64::from(under[i]) * b * (1.0 - a)) / out).round() as u8
    };
    [mix(0), mix(1), mix(2), (out * 255.0).round() as u8]
}

/// Canvas units a leg's paint reaches on under what covers it.
const UNDERPAINT: f64 = 8.0;
/// Paint above a leg this opaque hides it.
const OPAQUE: f64 = 0.99;

/// `stack` with each thigh and shin painted on, by extending its edge,
/// a little way under whatever covers it opaquely at rest. Where two cut
/// pieces part or shear, the lower one then shows instead of a crack.
#[must_use]
pub fn underpaint(mut stack: Stack) -> Stack {
    // All extensions read the same original paint order.
    let mut replacements = Vec::new();
    for kind in ["thigh", "shin"] {
        for side in SIDES {
            let Some(layer) = stack.piece(&format!("{kind}-{side}")) else {
                continue;
            };
            if layer.blend != Blend::Normal {
                continue;
            }
            let above = &stack.layers[layer.rank + 1..];
            replacements.push((layer.rank, extended(layer, above)));
        }
    }
    for (rank, layer) in replacements {
        stack.layers[rank] = layer;
    }
    Stack::new(stack.world, stack.layers)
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
    fn paint_of_one_leg_on_the_other_legs_piece_goes_to_its_own_leg() {
        let world = dvec2(200.0, 200.0);
        let right = Layer::new(
            "thigh-r",
            [60.0, 50.0, 40.0, 100.0],
            Rgba8::new(100, 40, [30, 30, 30, 255]),
        );
        // The left piece also carries the right leg's inner edge, left of
        // the gap that opens between the legs 30 rows down.
        let left = Layer::new(
            "thigh-l",
            [100.0, 50.0, 40.0, 100.0],
            Rgba8::from_fn(100, 40, |y, x| {
                let gap = y >= 30 && (5..11).contains(&x);
                let edge = if x < 5 { 0 } else { 90 };
                [edge, 80, 70, if gap { 0 } else { 255 }]
            }),
        );
        let before = Stack::new(world, vec![left, right]);
        let after = parted(before.clone());
        let [left, right] = ["thigh-l", "thigh-r"].map(|name| after.piece(name).unwrap());
        assert_eq!(right.place, [60.0, 50.0, 48.0, 100.0]);
        assert_eq!(left.place, [100.0, 50.0, 40.0, 100.0]);
        // Cut along the gap, and straight up from where it opens.
        for y in [0, 29, 30, 99] {
            assert_eq!(right.image[(y, 44)], [0, 80, 70, 255]);
            assert_eq!(right.image[(y, 47)][3], if y < 30 { 255 } else { 0 });
            assert_eq!(left.image[(y, 7)][3], 0);
            assert_eq!(left.image[(y, 8)][3], if y < 30 { 255 } else { 0 });
            assert_eq!(left.alpha[(y, 4)], 0.0);
        }
        let paint = |stack: &Stack, point: DVec2| {
            stack.layers.iter().fold([0; 4], |under, layer| {
                let at = layer.to_texel(point).floor();
                let (y, x) = (at.y as usize, at.x as usize);
                if at.min_element() < 0.0 || y >= layer.image.h() || x >= layer.image.w() {
                    return under;
                }
                over(layer.image[(y, x)], under)
            })
        };
        for y in 50..150 {
            for x in 55..145 {
                let point = dvec2(f64::from(x) + 0.5, f64::from(y) + 0.5);
                assert_eq!(paint(&before, point), paint(&after, point), "{point}");
            }
        }
        assert_eq!(parted(after.clone()), after);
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
