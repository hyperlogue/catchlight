use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::layers::{Layer, SOLID};
use super::parts::painted_grid;
use super::tree::{Deform, Part};
use crate::ops::math::{median, median_rgb, quantile, smoothstep};

/// A neck layer can include the inside of a collar and even both
/// shoulders. The neck stays nearly upright above them. Measure that run
/// first, before the lapels have a chance to widen the silhouette.
struct Collar {
    sides: [f64; 2],
    outer: Vec<DVec2>,
    inner: Vec<DVec2>,
}

impl Collar {
    fn measure(neck: &Layer, face: Option<&Layer>, chin: DVec2, height: f64) -> Option<Self> {
        let at = neck.to_texel(chin);
        let scale = neck.texels_per_unit();
        let (h, w) = neck.image.shape();
        if !(0.0..w as f64).contains(&at.x) {
            return None;
        }
        let centre = at.x as usize;
        let row = |rise: f64| ((at.y - rise * height * scale.y) as usize).min(h);
        let solid = |y: usize, x: usize| neck.image[(y, x)][3] >= 128;
        let mut widths = [Vec::new(), Vec::new()];
        for y in row(0.145)..row(0.105) {
            if solid(y, centre) {
                let left = (0..centre).rev().take_while(|&x| solid(y, x)).count();
                let right = (centre..w).take_while(|&x| solid(y, x)).count();
                widths[0].push((centre - left) as f64);
                widths[1].push((centre + right) as f64);
            }
        }
        if widths[0].len() < 2 {
            return None;
        }
        let [left, right] = widths.each_ref().map(|v| median(v));
        let radius = (right - left) * 0.5;
        let mid = f64::midpoint(left, right);
        if radius < 6.0 || radius > 0.4 * height * scale.x {
            return None;
        }
        let start = row(0.105);
        let run = (0.06 * radius * scale.y / scale.x).ceil().max(2.0) as usize;
        let contact = |x: usize, marked: &dyn Fn(usize) -> bool| {
            let mut depth = 0;
            for y in start..h {
                if solid(y, x) && marked(y) {
                    depth += 1;
                    if depth == run {
                        return Some(neck.to_canvas(dvec2(x as f64 + 0.5, (y + 1 - run) as f64)));
                    }
                } else {
                    depth = 0;
                }
            }
            None
        };
        let mut outer = Vec::new();
        let mut inner = Vec::new();
        // A turn-down collar can be the same colour as the skin. Hold
        // the outside of the column wherever the paint flares out.
        for (edge, outward) in [(left, -1.), (right, 1.)] {
            let x = edge + outward * (0.04 * radius).max(1.0);
            if (0.0..w as f64).contains(&x)
                && let Some(mut p) = contact(x as usize, &|_| true)
            {
                p.x = neck.to_canvas(dvec2(edge, 0.)).x;
                outer.push(p);
            }
        }
        // Follow the lapels inward, including collars wholly inside the
        // silhouette. Learn the shaded and lit tones from the throat, with
        // less weight on lightness so a cast shadow need not be a seam.
        let lab = |y, x| {
            let [r, g, b, _] = neck.image[(y, x)];
            crate::ops::color::srgb_to_lab([r, g, b].map(f32::from))
        };
        let mut skin = Vec::new();
        for y in [row(0.13), start, row(0.06)] {
            for fraction in [-0.7, -0.35, 0., 0.35, 0.7] {
                let x = (mid + fraction * radius) as usize;
                if y < h && solid(y, x) {
                    skin.push(lab(y, x));
                }
            }
        }
        // The entire upper neck can be in shade. Sample unshadowed
        // skin on either side of the mouth so the light below the cast
        // stays mobile, even when the collar itself is nearly white.
        let lit = face.and_then(|face| {
            let mut cheeks = Vec::new();
            for rise in [0.16, 0.19, 0.22] {
                for side in [-0.9, -0.6, 0.6, 0.9] {
                    let p =
                        neck.to_canvas(dvec2(mid + side * radius, at.y - rise * height * scale.y));
                    let sample = face.to_texel(p);
                    if sample.min_element() >= 0. && sample.cmplt(face.size()).all() {
                        let [r, g, b, alpha] = face.image[(sample.y as usize, sample.x as usize)];
                        if alpha >= 240 {
                            cheeks.push([r, g, b].map(f32::from));
                        }
                    }
                }
            }
            (cheeks.len() >= 4).then(|| crate::ops::color::srgb_to_lab(median_rgb(&cheeks)))
        });
        if !skin.is_empty() {
            for i in -18..=18 {
                let x = (mid + f64::from(i) * 0.05 * radius) as usize;
                let changed = |y| {
                    let [l, a, b] = lab(y, x);
                    let difference = |[v, u, w]: [f32; 3]| {
                        (0.45 * (l - v)).powi(2) + (a - u).powi(2) + (b - w).powi(2)
                    };
                    skin.iter().all(|&tone| difference(tone) > 12.0_f32.powi(2))
                        && lit.is_none_or(|tone| difference(tone) > 8.0_f32.powi(2))
                };
                inner.extend(contact(x, &changed));
            }
        }
        let sides = [left, right].map(|x| neck.to_canvas(dvec2(x, 0.)).x);
        (!(outer.is_empty() && inner.is_empty())).then_some(Self {
            sides,
            outer,
            inner,
        })
    }

    /// Keep a whole cell diagonal still around every contact. Otherwise
    /// a moving vertex inside the skin pulls adjacent cloth along with it.
    fn follow(&self, mut p: DVec2, diagonal: f64) -> f64 {
        let [left, right] = self.sides;
        p.x = p.x.clamp(left, right);
        let radius = 0.5 * (right - left);
        let distance = |contacts: &[DVec2], vertical: f64| {
            contacts
                .iter()
                .map(|seam| {
                    let gap = *seam - p;
                    gap.x.powi(2) + (vertical * gap.y.max(0.)).powi(2)
                })
                .fold(f64::INFINITY, f64::min)
                .sqrt()
        };
        // Spread the bend up the upright sides but leave room for the
        // throat to move inside the narrower opening between the lapels.
        let outside =
            (distance(&self.outer, 0.6) - diagonal) / (radius - diagonal).max(0.5 * radius);
        let inside = (distance(&self.inner, 1.0) - diagonal) / (0.55 * radius);
        // A long linear section distributes strain evenly. Round off
        // both ends so the skin meets the collar with zero slope.
        let t = outside.min(inside).clamp(0.0, 1.0);
        let ease = 0.2;
        let end = |x: f64| x * x / (2.0 * ease * (1.0 - ease));
        if t < ease {
            end(t)
        } else if t > 1.0 - ease {
            1.0 - end(1.0 - t)
        } else {
            (t - 0.5 * ease) / (1.0 - ease)
        }
    }
}

pub(super) fn apply_head_motion<'a>(
    part: &mut Part<'a>,
    face: Option<&Layer>,
    chin: DVec2,
    height: f64,
    tracked: bool,
    mut motion: [Deform<'a>; 2],
) {
    if let Some(collar) = Collar::measure(part.layer, face, chin, height) {
        // Only the head controls stop at the collar. The rest
        // of the torso motion still carries the entire layer.
        let [_, _, w, h] = part.layer.place;
        let cells = 56;
        part.mesh = painted_grid(part.layer, cells);
        let diagonal = std::f64::consts::SQRT_2 * w.max(h) / cells as f64;
        let collar = Arc::new(collar);
        motion = motion.map(|deform| {
            let collar = Arc::clone(&collar);
            Deform::new(deform.axes, move |points, keys| {
                let mut posed = (deform.field)(points, keys);
                for (&p, q) in points.iter().zip(&mut posed) {
                    let mut follow = collar.follow(p, diagonal);
                    if !tracked {
                        // The single-image rig attaches the hidden neck
                        // rigidly to the cheeks. Restore that attachment
                        // above the band where the collar was measured.
                        let socket = smoothstep(((chin.y - p.y) / height - 0.12) / 0.18);
                        follow += (1.0 - follow) * socket;
                    }
                    *q = p.lerp(*q, follow);
                }
                posed
            })
        });
    }
    part.deforms.extend(motion);
}

/// Some separated necks end in two prongs tracing the jaw. Join the prongs
/// underneath opaque face paint before extending the neck toward the ears.
pub(super) fn fill_cut(neck: &Layer, face: &Layer) -> Option<Layer> {
    let head = face.bbox(SOLID)?;
    let (h, w) = neck.image.shape();
    if neck.rank >= face.rank || w < 6 || h < 3 {
        return None;
    }
    let chin: Vec<_> = face
        .solid_points(SOLID)
        .into_iter()
        .filter(|p| p.y > head.y1 - 0.05 * head.h())
        .map(|p| p.x)
        .collect();
    let at = neck.to_texel(dvec2(median(&chin), head.y1 + 0.015 * head.h()));
    if !(0.0..w as f64).contains(&at.x) || !(0.0..h as f64).contains(&at.y) {
        return None;
    }
    let solid = |y: usize, x: usize| neck.image[(y, x)][3] >= 150;
    let (cx, row) = (at.x as usize, at.y as usize);
    if !solid(row, cx) {
        return None;
    }
    let lo = (0..=cx).rev().take_while(|&x| solid(row, x)).last()?;
    let hi = (cx..w).take_while(|&x| solid(row, x)).last()?;
    let width = (hi - lo + 1) as f64;
    let tops: Vec<_> = (0..w).map(|x| (0..=row).find(|&y| solid(y, x))).collect();
    let heights = |l: usize, r: usize, q: f64| {
        let ys: Vec<_> = tops[l..=r].iter().flatten().map(|&y| y as f64).collect();
        quantile(&ys, q)
    };
    let wing = (0.3 * width) as usize;
    let middle = (0.13 * width) as usize;
    let sides = heights(lo, (lo + wing).min(hi), 0.2).max(heights(
        hi.saturating_sub(wing).max(lo),
        hi,
        0.2,
    ));
    let centre = heights(
        cx.saturating_sub(middle).max(lo),
        (cx + middle).min(hi),
        0.5,
    );
    let scale = neck.texels_per_unit();
    if centre - sides < (0.06 * head.h() * scale.y).max(2.0) {
        return None;
    }
    let band = (0.025 * head.h() * scale.y).round().max(2.0) as usize;
    let colours: Vec<_> = tops
        .iter()
        .enumerate()
        .map(|(x, top)| {
            let top = (*top)?;
            let samples: Vec<_> = ((top + band).min(h - 1)..=(top + 2 * band).min(h - 1))
                .filter(|&y| solid(y, x))
                .map(|y| neck.image[(y, x)].map(f32::from))
                .collect();
            (!samples.is_empty()).then(|| median_rgb(&samples))
        })
        .collect();
    let mut result = neck.clone();
    let mut changed = false;
    let pad = (0.08 * width) as usize;
    for y in 0..row {
        let cols = lo.saturating_sub(pad)..=(hi + pad).min(w - 1);
        let mut seen = cols.filter(|&x| solid(y, x));
        let Some(left) = seen.next() else { continue };
        let Some(right) = seen.next_back() else {
            continue;
        };
        if left as f64 > at.x - 0.22 * width || (right as f64) < at.x + 0.22 * width {
            continue;
        }
        for x in left + 1..right {
            let (Some(top), Some(colour)) = (tops[x], colours[x]) else {
                continue;
            };
            if y >= top {
                continue;
            }
            let point = neck.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
            if face.sample(point) < 0.99 {
                continue;
            }
            let pixel = &mut result.image[(y, x)];
            let alpha = f32::from(pixel[3]) / 255.0;
            for (c, ink) in pixel[..3].iter_mut().zip(colour) {
                *c = (f32::from(*c) * alpha + ink * (1.0 - alpha)).round() as u8;
            }
            pixel[3] = 255;
            result.alpha[(y, x)] = 1.0;
            changed = true;
        }
    }
    changed.then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::layers::Stack;

    #[test]
    fn a_neck_cut_at_the_jaw_gains_backing_only_beneath_the_face() {
        let colour = [150, 110, 86, 255];
        let neck = Layer::new(
            "neck",
            [2.0, 8.0, 30.0, 32.0],
            Rgba8::from_fn(32, 30, |y, x| {
                let top = 12.0 - (x as f64 - 14.5).abs() * 0.8;
                if (y as f64) < top { [0; 4] } else { colour }
            }),
        );
        let face = Layer::new(
            "face",
            [0.0, 0.0, 34.0, 28.0],
            Rgba8::from_fn(28, 34, |y, x| {
                let chin = 27. - (x as f64 - 17.).abs() * 0.35;
                if y as f64 <= chin && (4..31).contains(&x) {
                    [216, 180, 150, 255]
                } else {
                    [0; 4]
                }
            }),
        );
        let stack = Stack::new(dvec2(34.0, 45.0), vec![neck, face]);
        let neck = &stack.layers[0];
        let face = &stack.layers[1];
        let filled = fill_cut(neck, face).unwrap();
        assert_eq!(neck.image[(6, 14)][3], 0);
        assert_eq!(filled.image[(6, 14)], colour);
        for (y, x, p) in neck.image.cells() {
            let point = neck.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
            if p[3] == 255 || face.sample(point) < 0.99 {
                assert_eq!(*p, filled.image[(y, x)]);
            }
        }
        assert!(fill_cut(&filled, face).is_none());
    }
}
