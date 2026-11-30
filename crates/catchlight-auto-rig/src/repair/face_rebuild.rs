use crate::facepaint::{REBUILD_EDGE, REBUILD_FEATHER};
use crate::grid::{Gray, Rgb};
use crate::layers::Layers;
use crate::ops::color::{delta_e, srgb_to_lab, srgb_to_lab_grid};
use crate::ops::filter::{blur, blur_rgb};
use crate::ops::math::median_f32;
use crate::ops::morph::fill_holes;
use crate::ops::sample::distance;

const REBUILD_SIGMA: f64 = 0.04;
const REBUILD_OUTLIER: f64 = 2.5;

pub fn face_rebuild(layers: &mut Layers) {
    let Some(face) = layers.get_mut("face") else {
        return;
    };
    let (sx, _) = face.texels_per_unit();
    let image = &mut face.image;
    let alpha = image.alpha_unit();
    let depth = distance(&fill_holes(&alpha.map(|&a| a >= 0.5)));
    let (edge, feather) = (REBUILD_EDGE * sx, REBUILD_FEATHER * sx);
    let interior = depth.zip(&alpha, |&depth, &a| depth > edge + feather && a > 0.99);
    if !interior.any() {
        return;
    }
    let rgb = image.rgb();
    let lab = srgb_to_lab_grid(&rgb);
    let sigma = REBUILD_SIGMA * image.w() as f64;
    let fit = |weight: &Gray| -> Rgb {
        let mut field = blur_rgb(&rgb.zip(weight, |p, w| p.map(|v| v * w)), sigma);
        field.zip_apply(&blur(weight, sigma), |p, &mass| {
            *p = p.map(|v| v / mass.max(1e-6));
        });
        field
    };
    let mut field = fit(&interior.to_gray());
    for _ in 0..3 {
        let off = lab.zip(&field, |&lab, &skin| delta_e(lab, srgb_to_lab(skin)));
        let middle = f64::from(median_f32(&off.select(&interior)));
        let spread = (REBUILD_OUTLIER * middle).max(1.5) as f32;
        field = fit(&interior.zip(&off, |&inside, off| {
            if inside {
                (-(off / spread) * (off / spread)).exp()
            } else {
                0.0
            }
        }));
    }
    for (y, x, depth) in depth.cells() {
        let keep = ((edge + feather - depth) / feather).clamp(0.0, 1.0);
        let pixel = &mut image[(y, x)];
        if pixel[3] > 0 {
            for c in 0..3 {
                let skin = f64::from(field[(y, x)][c]);
                let value = f64::from(pixel[c]) * keep + skin * (1.0 - keep);
                pixel[c] = value.clamp(0.0, 255.0).round_ties_even() as u8;
            }
        }
    }
}
