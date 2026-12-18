use glam::dvec2;

use super::layers::{Layer, SOLID};
use crate::grid::Rgba8;
use crate::ops::color::luma;
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::math::{Polynomial, percentile, percentile_f32, smoothstep};

// A piece of the ear or neck sometimes stays attached to the cheek as
// a second fork of the outline. Follow the inner ink through the fork,
// leaving a single heavy or softly shaded stroke alone.
pub(super) fn trim_double_line(face: &mut Layer) {
    let Some(bounds) = face.bbox(SOLID) else {
        return;
    };
    let (h, w) = face.image.shape();
    let origin = face.to_texel(dvec2(bounds.x0, bounds.y0));
    let size = face.to_texel(dvec2(bounds.x1, bounds.y1)) - origin;
    let reach = (0.04 * size.x).round() as usize;
    if reach < 8 {
        return;
    }
    let rows = |t: f64| ((origin.y + size.y * t) as usize).min(h);
    for left in [true, false] {
        let x = |i: usize| if left { i } else { w - 1 - i };
        let mut rim = Vec::new();
        for y in rows(0.63)..rows(0.85) {
            let row = face.image.row(y);
            let Some(edge) = (0..w / 2).find(|&i| row[x(i)][3] >= 128) else {
                continue;
            };
            let light = |d| {
                let [r, g, b, _] = row[x(edge + d)];
                luma([r, g, b].map(f32::from))
            };
            let skin = light(reach);
            let mut ink = (0..reach).filter(|&d| light(d) < 0.34 * skin);
            let Some(first) = ink.next() else { continue };
            let last = ink.next_back().unwrap_or(first);
            let split = last >= first + 4 && (first..last).any(|d| light(d) > 0.44 * skin);
            rim.push((y, edge, last as f64, split));
        }
        if rim.len() < 8 {
            continue;
        }
        let inner = rim.iter().map(|r| r.2).collect::<Vec<_>>();
        let normal = percentile(&inner, 50.);
        let doubled = |r: &(usize, usize, f64, bool)| r.3 && r.2 >= normal + 2.5;
        let forks = rim
            .windows(3)
            .filter(|part| part.iter().all(doubled))
            .map(|p| p[1].0)
            .collect::<Vec<_>>();
        if forks.is_empty() {
            continue;
        }
        let feather = normal.max(1.);
        let smooth = gaussian_1d(&inner, feather * 0.5, Edge::Nearest);
        for ((y, edge, last, _), depth) in rim.into_iter().zip(smooth) {
            let distance = forks.iter().fold(h, |d, &row| d.min(y.abs_diff(row))) as f64;
            let weight = smoothstep((0.04 * size.y - distance) / (0.02 * size.y));
            // A fork can end abruptly. Never carry its width into
            // the single stroke on the following row.
            let trim = (depth.min(last) - normal) * weight;
            if trim <= 0.5 {
                continue;
            }
            let cut = edge as f64 + trim;
            for i in edge.saturating_sub(reach)..=(cut.ceil() as usize) {
                let at = (y, x(i));
                let alpha = smoothstep((i as f64 - cut + 1.) * 0.5);
                let pixel = &mut face.image[at];
                pixel[3] = pixel[3].min((255. * alpha).round() as u8);
                face.alpha[at] = f32::from(pixel[3]) / 255.;
            }
        }
    }
}

/// Continue a straight medial cut under the cheek. The painted outer rim,
/// cartilage and lobe stay in their original texels.
pub(super) fn underlap(ear: &Layer, face: &Layer) -> Option<Layer> {
    let (h, w) = ear.image.shape();
    let left = ear.bbox(SOLID)?.cx() < face.bbox(SOLID)?.cx();
    let src_x = |x: usize| if left { x } else { w - 1 - x };
    let spans: Vec<_> = (0..h)
        .map(|y| {
            let solid = |&x: &usize| ear.image[(y, src_x(x))][3] > 153;
            Some(((0..w).find(solid)?, (0..w).rfind(solid)?))
        })
        .collect();
    let top = spans.iter().position(Option::is_some)?;
    let bottom = spans.iter().rposition(Option::is_some)?;
    let height = (bottom - top) as f64;
    if height < 8.0 {
        return None;
    }
    let scale = ear.texels_per_unit();
    let pad = ((0.14 * height * scale.x / scale.y).ceil() as usize).min(w.div_ceil(2));
    let rows = (top..=bottom).filter(|&y| (0.18..0.90).contains(&((y - top) as f64 / height)));
    let (ys, ends): (Vec<_>, Vec<_>) = rows
        .filter_map(|y| Some((y as f64, spans[y]?.1 as f64)))
        .unzip();
    if ys.len() < 5 || pad == 0 {
        return None;
    }
    let line = Polynomial::fit(&ys, &ends, 1);
    let residual: Vec<_> = ys
        .iter()
        .zip(&ends)
        .map(|(&y, &x)| (line.at(y) - x).abs())
        .collect();
    if percentile(&residual, 85.0) > (0.032 * height * scale.x / scale.y).max(1.5) {
        return None;
    }
    // A detached accessory or a complete ear can also have a straight side.
    // A cut root runs into the face along most of its height.
    let inward = if left { pad as f64 } else { -(pad as f64) };
    let contact = ys
        .iter()
        .zip(&ends)
        .filter(|&(&y, &x)| {
            face.sample(ear.to_canvas(dvec2(src_x(x as usize) as f64 + 0.5 + inward, y + 0.5)))
                > 0.75
        })
        .count();
    if 3 * contact < 2 * ys.len() {
        return None;
    }

    let inked = ys
        .iter()
        .filter(|&&y| {
            let y = y as usize;
            let Some((outer, end)) = spans[y] else {
                return false;
            };
            let level = |x| {
                let [r, g, b, _] = ear.image[(y, src_x(x))];
                luma([r, g, b].map(f32::from))
            };
            let edge = level(end).min(level(end.saturating_sub(1).max(outer)));
            let middle = [0.15, 0.25, 0.35, 0.45]
                .map(|t| f64::from(level(end - (t * (end - outer) as f64).round() as usize)));
            let skin = percentile(&middle, 65.0) as f32;
            edge < 0.78 * skin && skin - edge > 26.0
        })
        .count();
    if inked * 2 > ys.len() {
        return None;
    }

    // A horizontal strip can consist entirely of cartilage. Select skin
    // across the joint before estimating its gradual change along the ear.
    let rows: Vec<Vec<[f32; 3]>> = spans
        .iter()
        .enumerate()
        .map(|(y, span)| {
            let Some((outer, end)) = *span else {
                return Vec::new();
            };
            let reach = (0.55 * (end - outer) as f64).round() as usize;
            (end - reach..=end)
                .filter_map(|x| {
                    let [r, g, b, a] = ear.image[(y, src_x(x))];
                    (a > 219).then(|| [r, g, b].map(f32::from))
                })
                .collect()
        })
        .collect();
    let levels: Vec<_> = rows.iter().flatten().copied().map(luma).collect();
    if levels.is_empty() {
        return None;
    }
    let floor = percentile_f32(&levels, 60.0) - 15.0;
    let range = (percentile_f32(&levels, 96.0) - floor).max(10.0);
    let sums: Vec<_> = rows
        .iter()
        .map(|row| {
            let mut sum = [0.0; 4];
            for &rgb in row {
                let weight = f64::from(((luma(rgb) - floor) / range).clamp(0.0, 1.0));
                for c in 0..3 {
                    sum[c] += weight * f64::from(rgb[c]);
                }
                sum[3] += weight;
            }
            sum
        })
        .collect();
    let bands = [0, 1, 2, 3].map(|c| {
        let values: Vec<_> = sums.iter().map(|row| row[c]).collect();
        gaussian_1d(&values, (0.13 * height).max(1.0), Edge::Nearest)
    });
    let dx = pad as f64 / scale.x;
    let [x, y, width, height_world] = ear.place;
    let place = [if left { x } else { x - dx }, y, width + dx, height_world];
    let image = Rgba8::from_fn(h, w + pad, |y, output_x| {
        let x = if left {
            output_x
        } else {
            w + pad - 1 - output_x
        };
        let old = if x < w {
            ear.image[(y, src_x(x))]
        } else {
            [0; 4]
        };
        let Some((outer, end)) = spans[y] else {
            return old;
        };
        if x < end || old[3] == 255 {
            return old;
        }
        let t = (y - top) as f64 / height;
        let taper = smoothstep(t.min(1.0 - t) / 0.10);
        let reach = (pad as f64).min(0.48 * (end - outer) as f64) * taper;
        let edge = (end as f64 + reach + 0.5 - x as f64).clamp(0.0, 1.0);
        // Let the added skin meet the cheek gradually. The helix and lobe
        // still need a solid backing where their outlines meet the air.
        let middle = smoothstep((t.min(1.0 - t) - 0.16) / 0.14);
        let along = (x - end) as f64 / reach.max(1.0);
        let alpha = edge * (1.0 - middle * smoothstep(along));
        if alpha == 0.0 {
            return old;
        }
        let weight = bands[3][y];
        if weight <= f64::EPSILON {
            return old;
        }
        let top = f64::from(old[3]) / 255.0;
        let under = (1.0 - top) * alpha;
        let cover = top + under;
        if cover == 0.0 {
            return old;
        }
        let rgb: [u8; 3] = std::array::from_fn(|c| {
            ((top * f64::from(old[c]) + under * bands[c][y] / weight) / cover).round() as u8
        });
        [rgb[0], rgb[1], rgb[2], (cover * 255.0).round() as u8]
    });
    Some(Layer {
        place,
        alpha: image.alpha_unit(),
        image,
        ..ear.clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extra_ear_stroke_comes_off_without_cutting_the_main_cheek_ink() {
        let skin = [228, 193, 177, 255];
        let ink = [35, 22, 18, 255];
        let image = Rgba8::from_fn(300, 240, |y, x| match (x, y) {
            (5..7 | 222..228, 218..234) | (10..13 | 228..230, _) => ink,
            (7..10, 218..234) | (13..228, _) => skin,
            _ => [0; 4],
        });
        let mut face = Layer::new("face", [0., 0., 240., 300.], image.clone());
        trim_double_line(&mut face);
        assert_eq!(face.image[(225, 5)][3], 0);
        assert_eq!(face.sample(dvec2(5.5, 225.5)), 0.);
        for y in 0..300 {
            assert_eq!(&face.image.row(y)[11..], &image.row(y)[11..]);
        }
    }

    fn sample(ink: bool, on_right: bool) -> (Layer, Layer) {
        let image = Rgba8::from_fn(36, 16, |y, x| {
            let u = if on_right { 15 - x } else { x };
            let outer = ((y as f64 - 17.5).powi(2) / 27.0) as usize;
            if u < outer || u > 13 {
                [0; 4]
            } else if ink && u >= 12 {
                [36, 15, 20, 255]
            } else {
                [227, 177, 156, 255]
            }
        });
        let x = if on_right { 72.0 } else { 12.0 };
        let ear = Layer::new("ear", [x, 12.0, 16.0, 36.0], image);
        let face = Layer::new(
            "face",
            [24.0, 0.0, 52.0, 64.0],
            Rgba8::new(64, 52, [240; 4]),
        );
        (ear, face)
    }

    #[test]
    fn a_cut_ear_grows_only_under_the_cheek() {
        for on_right in [false, true] {
            let (ear, face) = sample(false, on_right);
            let grown = underlap(&ear, &face).unwrap();
            let pad = grown.image.w() - ear.image.w();
            let origin = if on_right { pad } else { 0 };
            for (y, x, &pixel) in ear.image.cells().filter(|(_, _, p)| p[3] == 255) {
                assert_eq!(grown.image[(y, x + origin)], pixel);
            }
            let beyond = if on_right { origin } else { 15 };
            let [r, g, b, a] = grown.image[(18, beyond)];
            assert_eq!([r, g, b], [227, 177, 156]);
            assert!((1..255).contains(&a));
            assert_eq!(
                grown.to_canvas(dvec2(origin as f64, 0.0)),
                ear.to_canvas(glam::DVec2::ZERO)
            );
        }
    }

    #[test]
    fn an_ink_stroke_ending_at_the_cut_is_not_repeated_in_the_underpaint() {
        let (mut ear, face) = sample(false, false);
        for x in 10..=13 {
            ear.image[(18, x)] = [36, 15, 20, 255];
        }
        let grown = underlap(&ear, &face).unwrap();
        assert_eq!(grown.image[(18, 13)], [36, 15, 20, 255]);
        assert_eq!(grown.image[(18, 15)][..3], [227, 177, 156]);
    }

    #[test]
    fn a_band_of_cartilage_is_not_carried_sideways_across_the_joint() {
        let (mut ear, face) = sample(false, false);
        for y in 13..22 {
            for x in 8..=13 {
                ear.image[(y, x)] = [174, 103, 78, 255];
            }
        }
        let grown = underlap(&ear, &face).unwrap();
        assert_eq!(grown.image[(17, 13)], [174, 103, 78, 255]);
        assert_eq!(grown.image[(17, 15)][..3], [227, 177, 156]);
        assert!(grown.image[(17, 14)][3] > grown.image[(17, 15)][3]);
    }

    #[test]
    fn a_continuous_inked_rim_or_a_detached_ear_is_preserved() {
        let (inked, face) = sample(true, false);
        assert!(underlap(&inked, &face).is_none());
        let (mut detached, _) = sample(false, false);
        detached.place[0] -= 25.0;
        assert!(underlap(&detached, &face).is_none());
    }
}
