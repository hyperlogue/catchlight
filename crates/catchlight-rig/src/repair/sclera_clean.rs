use crate::grid::Mask;
use crate::layers::{Layers, Part};
use crate::ops::color::srgb_to_lab_grid;
use crate::ops::filter::Edge;
use crate::ops::math::{median_rgb, quantile_f32};
use crate::ops::sample::{at_u8, distance};
use crate::paint::nc_fill;

fn opening(white: &Part, aperture: &Part) -> Mask {
    let alpha = aperture.image.alpha();
    let [x, y, w, h] = aperture.place;
    Mask::from_fn(white.image.h(), white.image.w(), |row, column| {
        let u = (white.texel_y(row) - y) / h * alpha.h() as f64 - 0.5;
        let v = (white.texel_x(column) - x) / w * alpha.w() as f64 - 0.5;
        at_u8(&alpha, u, v, Edge::Constant) > 128
    })
}

pub fn sclera_clean(layers: &mut Layers) {
    for side in ["l", "r"] {
        let name = format!("eyewhite-{side}");
        let (Some(white), Some(aperture)) = (
            layers.get(&name),
            layers.get(&format!("eye-aperture-{side}")),
        ) else {
            continue;
        };
        let (th, tw) = (white.image.h() as f64, white.image.w() as f64);
        let [_, _, w, h] = white.place;
        let [_, _, aw, ah] = aperture.place;
        let margin = 0.08 * (aw / w * tw).min(ah / h * th);
        let interior = distance(&opening(white, aperture)).map(|&gap| gap > margin);
        if !interior.any() {
            continue;
        }
        let rgb = white.image.rgb();
        let lab = srgb_to_lab_grid(&rgb);
        let light = quantile_f32(&lab.channel(0).select(&interior), 0.65);
        let mut trusted = interior.zip(&lab, |&interior, lab| interior && lab[0] >= light);
        let [_, a, b] = median_rgb(&lab.select(&trusted));
        trusted.zip_apply(&lab, |trusted, lab| {
            *trusted &= ((lab[1] - a).powi(2) + (lab[2] - b).powi(2)).sqrt() < 8.0;
        });
        if trusted.count() < 4 {
            continue;
        }
        let fill = nc_fill(&rgb, &trusted, 0.12 * th.min(tw));
        if let Some(white) = layers.get_mut(&name) {
            white.image.set_rgb(&fill);
        }
    }
}
