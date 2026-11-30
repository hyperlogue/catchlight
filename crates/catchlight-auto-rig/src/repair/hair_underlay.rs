use crate::grid::{Gray, Rgba8};
use crate::layers::{Layers, Part};
use crate::ops::color::luma;
use crate::ops::filter::gaussian;
use crate::ops::math::{median_rgb, percentiles_f32};
use crate::ops::morph::{disk, erode};

const OVER_FACE_HAIR: [&str; 3] = ["front hair", "side hair", "hair"];
const UNDERLAY_INSET: f64 = 2.0;

fn hair_shade(img: &Rgba8) -> Option<[f32; 3]> {
    let pixels: Vec<[f32; 3]> = img
        .data()
        .iter()
        .filter(|pixel| pixel[3] > 200)
        .map(|&[r, g, b, _]| [r, g, b].map(f32::from))
        .collect();
    if pixels.is_empty() {
        return None;
    }
    let light: Vec<f32> = pixels.iter().map(|&pixel| luma(pixel)).collect();
    let [low, high] = percentiles_f32(&light, [10.0, 40.0]);
    let shaded: Vec<[f32; 3]> = pixels
        .into_iter()
        .zip(light)
        .filter(|&(_, light)| (low..=high).contains(&f64::from(light)))
        .map(|(pixel, _)| pixel)
        .collect();
    Some(median_rgb(&shaded))
}

pub fn hair_underlay(layers: &mut Layers) {
    let over: Vec<Part> = OVER_FACE_HAIR
        .iter()
        .filter_map(|name| layers.get(name).cloned())
        .collect();
    let chin = layers
        .get("face")
        .map_or(f64::INFINITY, |face| face.place[1] + face.place[3]);
    let Some(back) = layers.get_mut("back hair").filter(|_| !over.is_empty()) else {
        return;
    };
    let Some(shade) = hair_shade(&back.image) else {
        return;
    };
    let lowest = |edge: &dyn Fn(&Part) -> f64| over.iter().map(edge).fold(f64::INFINITY, f64::min);
    let x0 = lowest(&|part| part.place[0]);
    let y0 = lowest(&|part| part.place[1]);
    let x1 = -lowest(&|part| -part.place[0] - part.place[2]);
    let y1 = chin.min(-lowest(&|part| -part.place[1] - part.place[3]));
    if y1 > y0 {
        back.widen([x0, y0, x1 - x0, y1 - y0]);
    }
    let scale = back.texels_per_unit().0;
    let mut cover = Gray::new(back.image.h(), back.image.w(), 0.0);
    for part in &over {
        cover.zip_apply(&back.sample_alpha(part), |cover, &alpha| {
            *cover = cover.max(alpha);
        });
    }
    let radius = (UNDERLAY_INSET * scale).round_ties_even().max(1.0) as usize;
    let mut inner = erode(&cover.map(|&alpha| alpha > 0.5), &disk(radius), 1);
    for row in 0..inner.h() {
        if back.place[1] + (row as f64 + 0.5) / scale >= chin {
            inner.row_mut(row).fill(false);
        }
    }
    let under = gaussian(&inner.to_gray(), 0.75 * scale);
    let [r, g, b] = shade.map(|v| v as u8);
    back.image.zip_apply(&under, |pixel, &under| {
        let under = under * 255.0;
        if under > f32::from(pixel[3]) {
            *pixel = [r, g, b, pixel[3].max(under as u8)];
        }
    });
}
