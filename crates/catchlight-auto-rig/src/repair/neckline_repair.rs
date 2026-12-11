use crate::grid::{Grid, Mask, Rgb, Rgb8};
use crate::layers::{Layers, Part};
use crate::ops::color::{delta_e, luma};
use crate::ops::filter::{Edge, gaussian_1d, median, median_1d, per_channel};
use crate::ops::math::{interp, median_rgb, smoothstep};
use crate::ops::sample::distance;

/// Recover the continuous front edge of a collar from columns where its
/// own pigment can be distinguished from the neck in the portrait.
fn trace_collar(
    shirt: &Part,
    src: &Rgb,
    visible: &Mask,
    cloth: &Mask,
    span: f64,
) -> Vec<Option<f64>> {
    let mut result = vec![None; cloth.w()];
    let Some(box_) = visible.bounds() else {
        return result;
    };
    let reach = (0.035 * span).round().max(2.0) as usize;
    let mut samples = Vec::new();
    for x in box_.x0..box_.x1 {
        let cut = (box_.y0.max(1)..box_.y1).find(|&y| {
            cloth[(y, x)] && !cloth[(y - 1, x)] && visible[(y, x)] && visible[(y - 1, x)]
        });
        let Some(cut) = cut else {
            continue;
        };
        let above: Vec<_> = (cut.saturating_sub(2 * reach)..cut.saturating_sub(reach))
            .filter(|&y| visible[(y, x)])
            .map(|y| src[(y, x)])
            .collect();
        if above.len() < 2 {
            continue;
        }
        let skin = median_rgb(&above);
        let coverage = |y: usize| {
            let p = shirt.image[(y, x)];
            let cloth = [p[0], p[1], p[2]].map(f32::from);
            let delta: [f32; 3] = std::array::from_fn(|i| cloth[i] - skin[i]);
            let norm = delta.iter().map(|v| v * v).sum::<f32>();
            if norm < 3.0 * 24.0 * 24.0 {
                return None;
            }
            let drawn = src[(y, x)];
            let alpha = (0..3).map(|i| (drawn[i] - skin[i]) * delta[i]).sum::<f32>() / norm;
            let alpha = alpha.clamp(0.0, 1.0);
            let error = (0..3)
                .map(|i| (drawn[i] - skin[i] - alpha * delta[i]).abs())
                .sum::<f32>()
                / 3.0;
            (error < 14.0).then_some((f64::from(alpha), luma(delta)))
        };
        let mut crossing = None;
        let lo = cut.saturating_sub(reach).max(1);
        for y in lo..(cut + reach + 1).min(box_.y1) {
            if let (Some((a, _)), Some((b, contrast))) = (coverage(y - 1), coverage(y))
                && a < 0.5
                && b >= 0.5
                && b - a > 0.06
            {
                let at = y as f64 - 0.5 + (0.5 - a) / (b - a);
                let off = (at - cut as f64).abs();
                if crossing.is_none_or(|(best, _, _)| off < best) {
                    crossing = Some((off, at, contrast));
                }
            }
        }
        if let Some((_, at, contrast)) = crossing {
            samples.push((x as f64, at, contrast));
        }
    }
    if (samples.len() as f64) < (0.30 * span).max(7.0) {
        return result;
    }
    // Where a dark jaw cast touches a dark collar, the crossing into
    // lighter cloth is the far side of the stroke. Continue the near edge
    // from its two visible flanks if both have the same contrast.
    let direction = |side: &[(f64, f64, f32)]| {
        let dark = side.iter().filter(|s| s.2 < 0.0).count();
        if dark * 3 > side.len() * 2 {
            -1.0
        } else if dark * 3 < side.len() {
            1.0
        } else {
            0.0
        }
    };
    let flank = samples.len() / 3;
    let sign = direction(&samples[..flank]);
    if sign != 0.0 && sign == direction(&samples[samples.len() - flank..]) {
        samples.retain(|&(_, _, contrast)| contrast * sign >= 0.0);
    }
    let (xs, ys): (Vec<_>, Vec<_>) = samples.into_iter().map(|(x, y, _)| (x, y)).unzip();
    let first = xs[0] as usize;
    let last = xs[xs.len() - 1] as usize;
    let line: Vec<_> = (first..=last).map(|x| interp(x as f64, &xs, &ys)).collect();
    let line = gaussian_1d(
        &median_1d(&line, 3, Edge::Nearest),
        (0.012 * span).max(0.65),
        Edge::Nearest,
    );
    for (i, y) in line.into_iter().enumerate() {
        let x = first + i;
        let right = xs.partition_point(|&v| v < x as f64);
        if xs[right] == x as f64 || xs[right] - xs[right - 1] < 0.22 * span {
            result[x] = Some(y);
        }
    }
    result
}

pub fn neckline_repair(layers: &mut Layers) {
    let (Some(index), Some(neck)) = (layers.position("topwear"), layers.get("neck")) else {
        return;
    };
    let shirt = &layers.parts[index];
    let Some(src) = layers.sample_source(shirt) else {
        return;
    };
    let (h, w) = shirt.image.shape();
    let skin = shirt.sample_canvas(&layers.canvas_alpha(&["neck"]));
    let cover = shirt.sample_canvas(&layers.canvas_alpha(&["front hair", "face"]));
    let visible = skin.zip(&cover, |&skin, &cover| skin > 0.65 && cover < 0.05);
    let cloth = shirt.image.map(|pixel| pixel[3] > 128);
    let radius = 0.15 * neck.place[2] * w as f64 / shirt.place[2];
    let radius = radius.round_ties_even().max(3.0);
    let inside = distance(&cloth);
    let outside = distance(&cloth.not());
    let chroma = src.map(|&[r, g, b]| {
        let level = ((r + g + b) / 3.0).max(1.0);
        [r / level, g / level, b / level]
    });
    let colour = |distance: &Grid<f64>| {
        let band = visible.zip(distance, |&visible, away| {
            visible && (3.0..=radius).contains(away)
        });
        let colours = chroma.select(&band);
        (colours.len() >= 12).then(|| median_rgb(&colours))
    };
    let (Some(neck), Some(fabric)) = (colour(&outside), colour(&inside)) else {
        return;
    };
    let reach = delta_e(fabric, neck);
    if reach < 0.12 {
        return;
    }
    // Colour can refine either side of the matte near its edge. Farther
    // inside the neckline, grey cloth and a black chin shadow can have
    // identical chromaticity. That shadow must stay on the moving neck.
    let fringe = (1.5 * shirt.texels_per_unit().0).max(1.0);
    let collar = trace_collar(shirt, &src, &visible, &cloth, radius / 0.15);
    let image = &mut layers.parts[index].image;
    for y in 0..h {
        for (x, &edge) in collar.iter().enumerate() {
            let at = (y, x);
            if !visible[at] || inside[at] >= radius || outside[at] >= radius {
                continue;
            }
            if let Some(edge) = edge {
                let depth = y as f64 + 0.5 - edge;
                let along = smoothstep((0.50 * radius - depth.abs()) / (0.22 * radius));
                if along > 0.0 {
                    let original = f64::from(image[at][3]);
                    let coverage = (depth + 0.5).clamp(0.0, 1.0);
                    image[at][3] = (original + along * (255.0 * coverage - original)).round() as u8;
                    continue;
                }
            }
            let weight = (radius - inside[at].max(outside[at])).clamp(0.0, 1.0);
            let along: f32 = (0..3)
                .map(|c| (chroma[at][c] - neck[c]) * (fabric[c] - neck[c]))
                .sum();
            let share = ((along / (reach * reach) - 0.25) * 2.0).clamp(0.0, 1.0);
            let original = f64::from(image[at][3]) / 255.0;
            let weight = if f64::from(share) > original {
                weight * (fringe + 0.5 - outside[at]).clamp(0.0, 1.0)
            } else {
                weight
            };
            let [r, g, b] = src[at];
            for (value, target) in image[at].iter_mut().zip([r, g, b, 255.0 * share]) {
                let mixed = f64::from(*value) * (1.0 - weight) + f64::from(target) * weight;
                *value = mixed.round_ties_even() as u8;
            }
        }
    }
    if let Some(shadow) = layers.get_mut("face-shadow") {
        let smooth: Rgb8 = per_channel(&shadow.image.rgb8(), |plane| {
            median(plane, (3, 3), Edge::Reflect)
        });
        shadow.image.zip_apply(&smooth, |pixel, smooth| {
            for c in 0..3 {
                pixel[c] = pixel[c].max(smooth[c]);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::grid::{Mask, Rgb8, Rgba8};
    use crate::layers::Part;
    use crate::repair::drawn::layers;

    #[test]
    fn both_sides_of_a_collar_recover_its_edge_beneath_the_chin_shadow() {
        for (skin, ink, fabric) in [
            ([235, 185, 160], [14, 14, 14], [116, 110, 125]),
            ([70, 59, 55], [235, 235, 235], [115, 120, 126]),
        ] {
            let hidden = |x| (53..67).contains(&x);
            let image = Rgba8::from_fn(42, 120, |y, x| {
                let [r, g, b] = if y < 24 { ink } else { fabric };
                [
                    r,
                    g,
                    b,
                    if y >= if hidden(x) { 24 } else { 20 } {
                        255
                    } else {
                        0
                    },
                ]
            });
            let shirt = Part::new("topwear", [0., 0., 120., 42.], image);
            let src = Rgb8::from_fn(42, 120, |y, x| match y {
                0..20 if !hidden(x) => skin,
                0..24 => ink,
                _ => fabric,
            })
            .to_rgb();
            let cloth = shirt.image.map(|p| p[3] > 128);
            let edge = super::trace_collar(&shirt, &src, &Mask::new(42, 120, true), &cloth, 120.0);
            assert!(edge[60].is_some_and(|y| (y - 20.0).abs() < 0.1));
            let hidden_neck = Mask::new(42, 120, false);
            assert!(
                super::trace_collar(&shirt, &src, &hidden_neck, &cloth, 120.0)
                    .iter()
                    .all(Option::is_none)
            );
        }
    }

    #[test]
    fn the_cast_under_the_chin_does_not_become_part_of_the_shirt() {
        let neck = Rgba8::new(82, 60, [235, 170, 135, 255]);
        let shirt = Rgba8::from_fn(62, 70, |y, _| [65, 66, 70, if y >= 22 { 255 } else { 0 }]);
        let mut layers = layers([
            ("neck", [64., 40., 60., 82.], neck),
            ("topwear", [59., 67., 70., 62.], shirt),
        ]);
        let src = Rgb8::from_fn(200, 200, |y, x| {
            if y >= 89 {
                [65, 66, 70]
            } else if (82..85).contains(&y) && (85..105).contains(&x) {
                [16, 16, 17]
            } else {
                [235, 170, 135]
            }
        });
        layers.source = Some(src);
        super::neckline_repair(&mut layers);
        let shirt = &layers.get("topwear").unwrap().image;
        for y in 82..85 {
            for x in 85..105 {
                assert_eq!(shirt[(y - 67, x - 59)][3], 0);
            }
        }
        assert_eq!(shirt[(25, 35)][3], 255);
    }
}
