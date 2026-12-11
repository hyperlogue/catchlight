use glam::Vec3;

use crate::grid::{Grid, Mask, Rgb};
use crate::layers::{Blend, Layers, Part};
use crate::ops::filter::Edge;
use crate::ops::math::{median_f32, median_rgb, smoothstep_f32};
use crate::ops::sample::distance;

/// An extracted nose sometimes carries a dark perimeter absent in the
/// portrait. Compare the straight-alpha composite with the artist's skin.
pub fn refine(layers: &mut Layers) {
    let (Some(i), Some(face)) = (layers.position("nose"), layers.get("face")) else {
        return;
    };
    let nose = &layers.parts[i];
    if [nose, face]
        .iter()
        .any(|p| p.opacity != 1.0 || p.blend != Blend::Normal)
    {
        return;
    }
    let Some(source) = layers.sample_source(nose) else {
        return;
    };
    let skin = nose.sample_grid_rgb(face.place, &face.image.rgb(), Edge::Nearest);
    let mut visible = nose.sample_alpha(face).map(|&a| a > 0.9);
    for tag in ["front hair", "side hair", "headwear"] {
        if let Some(part) = layers.get(tag) {
            visible.zip_apply(&nose.sample_alpha(part), |v, a| {
                *v &= *a * (part.opacity as f32) < 0.1;
            });
        }
    }
    if let Some(alpha) = matte(nose, &source, &skin, &visible) {
        layers.parts[i].image.zip_apply(&alpha, |p, a| p[3] = *a);
    }
}

fn matte(nose: &Part, source: &Rgb, skin: &Rgb, visible: &Mask) -> Option<Grid<u8>> {
    let image = &nose.image;
    let solid = image.map(|p| p[3] > 56);
    let bounds = solid.bounds()?;
    if bounds.w() < 3 {
        return None;
    }
    let (h, w) = image.shape();
    let span = bounds.w() as f32;
    let depth = distance(&solid);
    let unit = |rgb: [f32; 3]| Vec3::from_array(rgb) / 255.0;
    let samples: Vec<_> = image
        .cells()
        .filter_map(|(y, x, p)| {
            let at = (y, x);
            let difference = unit(source[at]) - unit(skin[at]);
            (p[3] < 38 && visible[at] && difference.abs().max_element() < 0.14)
                .then_some(difference.to_array())
        })
        .collect();
    let bias = if samples.len() >= 6 {
        Vec3::from_array(median_rgb(&samples)).clamp(Vec3::splat(-0.07), Vec3::splat(0.07))
    } else {
        Vec3::ZERO
    };
    let (ys, xs): (Vec<_>, Vec<_>) = solid
        .cells()
        .filter(|&(_, _, &on)| on)
        .map(|(y, x, _)| (y as f32, x as f32))
        .unzip();
    let (cx, cy) = (median_f32(&xs), median_f32(&ys));
    let (mut perimeter, mut unsupported) = (0usize, [0usize; 4]);
    let mut result = image.map(|p| p[3]);
    for (y, x, &[r, g, b, a]) in image.cells() {
        let at = (y, x);
        let alpha = f32::from(a) / 255.0;
        let rim = smoothstep_f32((0.34 * span + 1.0 - depth[at] as f32) / (0.15 * span + 1.0));
        if !visible[at] || a < 4 || rim == 0.0 {
            continue;
        }
        let background = unit(skin[at]);
        let pigment = unit([r, g, b].map(f32::from)) - background;
        let contrast = pigment.length() / 3.0_f32.sqrt();
        let painted = alpha * contrast;
        if painted <= 0.022 {
            continue;
        }
        // Allow one texel of registration error. A matching stroke in any
        // adjacent source sample is evidence for keeping the original ink.
        let (mut coverage, mut residual) = (0.0_f32, f32::INFINITY);
        for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
            for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                let colour = unit(source[(yy, xx)]) - bias - background;
                let share = (colour.dot(pigment) / pigment.length_squared()).clamp(0.0, 1.0);
                let error = (colour - share * pigment).length() / 3.0_f32.sqrt();
                if error < 0.09 {
                    coverage = coverage.max(share);
                }
                residual = residual.min(error);
            }
        }
        let trust =
            smoothstep_f32((painted - 0.022) / 0.087) * smoothstep_f32((0.09 - residual) / 0.060);
        let excess = (alpha - coverage).max(0.0);
        if rim > 0.5 {
            perimeter += usize::from(painted > 0.055);
            if excess * contrast > 0.050 && trust > 0.5 && alpha > 0.12 {
                let quadrant = usize::from(x as f32 > cx) + 2 * usize::from(y as f32 > cy);
                unsupported[quadrant] += 1;
            }
        }
        result[at] = ((alpha - excess * trust * rim) * 255.0).round() as u8;
    }
    // An isolated nostril, a one-sided cast or a differently drawn highlight
    // cannot establish that the extracted perimeter is spurious.
    let total: usize = unsupported.iter().sum();
    let quorum = (0.025 * perimeter as f32).ceil().max(2.0) as usize;
    let sides = unsupported.iter().filter(|&&count| count >= quorum).count();
    (sides >= 3 && total >= 7 && total * 4 > perimeter).then_some(result)
}

#[cfg(test)]
mod tests {
    use crate::grid::{Rgb8, Rgba8};
    use crate::repair::drawn::layers;

    #[test]
    fn an_extraction_rim_yields_to_the_portrait_but_drawn_details_survive() {
        let skin = [232, 190, 177];
        let nose = Rgba8::from_fn(36, 36, |y, x| {
            let radius = ((x as f64 - 17.5).powi(2) + (y as f64 - 17.5).powi(2)).sqrt();
            if (10.0..=13.0).contains(&radius) {
                [118, 96, 102, 255]
            } else if (21..24).contains(&y) && (16..20).contains(&x) {
                [76, 47, 55, 255]
            } else {
                [0; 4]
            }
        });
        let face = Rgba8::new(80, 80, [skin[0], skin[1], skin[2], 255]);
        for (drawn, fringe) in [(false, false), (true, false), (false, true)] {
            let mut layers = layers([
                ("face", [60., 60., 80., 80.], face.clone()),
                ("nose", [82., 82., 36., 36.], nose.clone()),
            ]);
            if fringe {
                layers.parts.push(crate::layers::Part::new(
                    "front hair",
                    [82., 82., 18., 18.],
                    Rgba8::new(18, 18, [36, 27, 40, 255]),
                ));
            }
            layers.source = Some(Rgb8::from_fn(200, 200, |y, x| {
                if (82..118).contains(&x) && (82..118).contains(&y) {
                    let [r, g, b, a] = nose[(y - 82, x - 82)];
                    if a > 0 && (drawn || r == 76) {
                        return [r, g, b];
                    }
                }
                skin
            }));
            super::refine(&mut layers);
            let corrected = &layers.get("nose").unwrap().image;
            assert_eq!(corrected[(17, 5)][3], if drawn || fringe { 255 } else { 0 });
            assert_eq!(corrected[(19, 30)][3], if drawn { 255 } else { 0 });
            assert_eq!(corrected[(21, 17)], nose[(21, 17)]);
            if drawn {
                assert_eq!(*corrected, nose);
            }
        }
    }
}
