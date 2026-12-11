use glam::dvec2;

use super::layers::{Layer, SOLID};
use crate::ops::math::{median, median_rgb, quantile};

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
