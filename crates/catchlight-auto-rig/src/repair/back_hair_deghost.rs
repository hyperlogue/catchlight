use crate::layers::Layers;
use crate::ops::color::{luma, max_channel, min_channel};
use crate::ops::filter::{blur_rgb, gaussian};
use crate::ops::morph::{dilate, disk};
use crate::paint::nc_fill;

const OCCLUDERS: [&str; 8] = [
    "face",
    "front hair",
    "ears-r",
    "ears-l",
    "neck",
    "topwear",
    "handwear-r",
    "handwear-l",
];

fn chroma(rgb: [f32; 3]) -> f32 {
    max_channel(rgb) - min_channel(rgb)
}

pub fn back_hair_deghost(layers: &mut Layers) {
    if !layers.has("back hair") {
        return;
    }
    let covered = layers.canvas_alpha(&OCCLUDERS).map(|&alpha| alpha > 0.5);
    let covered = gaussian(&dilate(&covered, &disk(6), 1).to_gray(), 8.0);
    let Some(hair) = layers.get_mut("back hair") else {
        return;
    };
    let mut weight = hair.sample_canvas(&covered);
    weight.zip_apply(&hair.image, |weight, pixel| {
        *weight = if pixel[3] < 128 {
            0.0
        } else {
            weight.clamp(0.0, 1.0)
        };
    });
    let valid = weight.zip(&hair.image, |&weight, pixel| {
        weight < 0.15 && pixel[3] > 200
    });
    let rgb = hair.image.rgb();
    let scale = hair.image.w() as f64 / hair.place[2];
    let base = blur_rgb(&rgb, 25.0 * scale / 5.0);
    let target = nc_fill(&rgb, &valid, 90.0 * scale / 5.0);
    for (i, pixel) in hair.image.data_mut().iter_mut().enumerate() {
        let (rgb, base, target) = (rgb.data()[i], base.data()[i], target.data()[i]);
        let lighter = ((luma(base) - luma(target)) / 25.0).clamp(0.0, 1.0);
        let greyer = ((chroma(target) - chroma(base) + 10.0) / 25.0).clamp(0.0, 1.0);
        let amount = weight.data()[i] * (lighter * greyer);
        for c in 0..3 {
            pixel[c] = (rgb[c] + amount * (target[c] - base[c])).clamp(0.0, 255.0) as u8;
        }
    }
}
