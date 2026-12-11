use crate::grid::{Grid, Rgb8};
use crate::layers::Layers;
use crate::ops::color::delta_e;
use crate::ops::filter::{Edge, median, per_channel};
use crate::ops::math::median_rgb;
use crate::ops::sample::distance;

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
    let image = &mut layers.parts[index].image;
    for y in 0..h {
        for x in 0..w {
            let at = (y, x);
            if !visible[at] || inside[at] >= radius || outside[at] >= radius {
                continue;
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
    use crate::grid::{Rgb8, Rgba8};
    use crate::repair::drawn::layers;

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
