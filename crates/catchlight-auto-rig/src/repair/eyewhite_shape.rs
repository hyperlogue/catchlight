use crate::grid::{Gray, Rgba8};
use crate::layers::{Layers, Part, laid};
use crate::ops::color::max_channel;
use crate::ops::filter::Edge;
use crate::ops::math::sum_f32;
use crate::ops::morph::{dilate, disk};
use crate::paint::nc_fill;

const EYEWHITE_SCALE: f64 = 1.3;
const EYEWHITE_RIM_V: f32 = 150.0;
const EYEWHITE_SCLERA_V: f32 = 230.0;

fn plant_rim(source: &Part, lash: &mut Part, rim: &Gray) {
    let alpha = source.image.alpha_unit().zip(rim, |alpha, rim| alpha * rim);
    let alpha = lash.sample_grid(source.place, &alpha);
    let rgb = lash.sample_grid(source.place, &source.image.rgb());
    for (i, pixel) in lash.image.data_mut().iter_mut().enumerate() {
        let (above, rgb) = (alpha.data()[i], rgb.data()[i]);
        let below = f32::from(pixel[3]) / 255.0;
        let over = above + below * (1.0 - above);
        for c in 0..3 {
            let mixed = f32::from(pixel[c]) * below + rgb[c] * above * (1.0 - below);
            pixel[c] = (mixed / over.max(1e-6)).clamp(0.0, 255.0) as u8;
        }
        pixel[3] = (over * 255.0).clamp(0.0, 255.0) as u8;
    }
}

pub fn eyewhite_shape(layers: &mut Layers) {
    for side in ["r", "l"] {
        let name = format!("eyewhite-{side}");
        let aperture = format!("eye-aperture-{side}");
        let Some(white) = layers.get(&name).cloned() else {
            continue;
        };
        let alpha = white.image.alpha_unit();
        let inner = alpha.map(|&alpha| alpha > 0.5);
        if !inner.any() {
            continue;
        }
        let rgb = white.image.rgb();
        let value = rgb.map(|&pixel| max_channel(pixel));
        let rim = inner.zip(&value, |&inner, &v| inner && v < EYEWHITE_RIM_V);
        if rim.any()
            && let Some(lash) = layers.get_mut(&format!("eyelash-{side}"))
        {
            let ink = rim.zip(&value, |&rim, v| {
                let ink = ((EYEWHITE_RIM_V - v) / (0.5 * EYEWHITE_RIM_V)).clamp(0.0, 1.0);
                if rim { ink } else { 0.0 }
            });
            plant_rim(&white, lash, &ink);
        }

        let clean = inner.and_not(&dilate(&rim, &disk(3), 1));
        let mut trusted = clean.zip(&value, |&clean, &v| clean && v >= EYEWHITE_SCLERA_V);
        if !trusted.any() {
            trusted = clean;
        }

        let total = f64::from(sum_f32(alpha.data()));
        let (mut cx, mut cy) = (0.0, 0.0);
        for (row, column, &alpha) in alpha.cells() {
            cx += white.texel_x(column) * f64::from(alpha);
            cy += white.texel_y(row) * f64::from(alpha);
        }
        let (cx, cy) = (cx / total, cy / total);
        let away = |x: f64, y: f64| ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
        let reach = inner
            .points()
            .into_iter()
            .map(|(row, column)| away(white.texel_x(column), white.texel_y(row)))
            .fold(0.0, f64::max);
        let r = EYEWHITE_SCALE * reach;

        let (dx, dy) = white.texels_per_unit();
        let density = f64::midpoint(dx, dy);
        let size = (2.0 * r * density).round_ties_even().max(2.0) as usize;
        let place = [cx - r, cy - r, 2.0 * r, 2.0 * r];
        let circle = Part::new(&name, place, Rgba8::new(size, size, [0; 4]));
        let rgb = laid(
            &rgb,
            white.place,
            place,
            (size, size),
            (&[1.0], Edge::Nearest),
        );
        let valid = circle
            .sample_grid(white.place, &trusted.to_gray())
            .map(|&share| share > 0.5);
        let fill = nc_fill(&rgb, &valid, 0.12 * size as f64);
        let image = Rgba8::from_fn(size, size, |row, column| {
            let at = (row, column);
            let d = away(circle.texel_x(column), circle.texel_y(row));
            let edge = ((r - d) * density / 1.5).clamp(0.0, 1.0);
            let colour = if valid[at] { rgb[at] } else { fill[at] };
            let [r, g, b] = colour.map(|v| v.clamp(0.0, 255.0) as u8);
            [r, g, b, (edge * 255.0) as u8]
        });

        let opening = white.image.map(|pixel| [255, 255, 255, pixel[3]]);
        if let Some(part) = layers.get_mut(&aperture) {
            part.image = opening;
            part.place = white.place;
        } else {
            let mut part = Part::new(&aperture, white.place, opening);
            part.opacity = 0.0;
            part.before = Some(name.clone());
            layers.parts.push(part);
        }
        if let Some(part) = layers.get_mut(&name) {
            part.image = image;
            part.place = place;
            part.masks = vec![aperture];
        }
    }
}
