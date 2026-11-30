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
