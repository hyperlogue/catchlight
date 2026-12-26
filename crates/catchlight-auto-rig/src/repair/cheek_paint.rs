use glam::dvec2;

use crate::facepaint::light;
use crate::figure::cut;
use crate::grid::{Grid, Rgba8};
use crate::layers::{Layers, Part};
use crate::ops::color::{linear_u8, srgb};
use crate::ops::filter::maximum;
use crate::ops::resample::{gaussian, resize_linear};
use crate::rig::layers::rest_blush;

pub fn cheek_paint(layers: &mut Layers) {
    let (Some(source), Some(index)) = (&layers.source, layers.position("face")) else {
        return;
    };
    let centres: Vec<_> = layers
        .parts
        .iter()
        .filter(|part| part.name.starts_with("irides-"))
        .map(|Part { place, .. }| dvec2(place[0] + place[2] / 2.0, place[1] + place[3] / 2.0))
        .collect();
    let [a, b] = centres[..] else {
        return;
    };
    let span = a.distance(b);
    if span < 2.0 {
        return;
    }
    let face = &layers.parts[index];
    let [fx, fy, fw, fh] = face.place;
    let [w, h] = [fw, fh].map(|side| side.round_ties_even().max(1.0) as usize);
    let sample = |part: &Part| -> Rgba8 { cut(&part.image, part.place, face.place, (h, w)) };
    let base = sample(face);
    let mut rendered = light(&base);
    let mut support = Grid::from_fn(h, w, |y, x| {
        let wx = fx + (x as f64 + 0.5) * fw / w as f64;
        let wy = fy + (y as f64 + 0.5) * fh / h as f64;
        let cheek = |x: f64, y: f64| {
            let across = (wx - x) / (0.56 * span);
            let down = (wy - y - 0.42 * span) / (0.37 * span);
            ((1.0 - (across.powi(2) + down.powi(2))) * 3.0).clamp(0.0, 1.0)
        };
        cheek(a.x, a.y).max(cheek(b.x, b.y))
    });
    for part in &layers.parts[index + 1..] {
        if part.name.starts_with("blush-deep") {
            continue;
        }
        let image = sample(part);
        if part.name.starts_with("blush-") {
            let strength = part.opacity * rest_blush(&part.name, &part.image);
            rendered.zip_apply(&image, |under, over| {
                let a = f64::from(over[3]) / 255.0 * strength;
                for c in 0..3 {
                    under[c] = (1.0 - a) * under[c] + a * linear_u8(over[c]);
                }
            });
        } else {
            support.zip_apply(&maximum(&image.alpha(), (5, 5)), |support, &alpha| {
                if alpha > 8 {
                    *support = 0.0;
                }
            });
        }
    }
    let canvas = [0.0, 0.0, layers.width as f64, layers.height as f64];
    let drawing = cut(source, canvas, face.place, (h, w));
    let mut gap = drawing.zip(&rendered, |drawn, under| -> [f64; 3] {
        std::array::from_fn(|c| f64::from(drawn[c]) - 255.0 * srgb(under[c]))
    });
    for ((support, gap), base) in support
        .data_mut()
        .iter_mut()
        .zip(gap.data_mut())
        .zip(base.data())
    {
        let worst = gap.iter().fold(0.0, |worst: f64, v| worst.max(v.abs()));
        if base[3] > 250 {
            *support *= ((22.0 - worst) / 8.0).clamp(0.0, 1.0);
        } else {
            *support = 0.0;
        }
        *gap = gap.map(|v| v * *support);
    }
    let sigma = (span * 0.026).max(0.8);
    let support = support.map(|&v| v as f32);
    let mass = gaussian(&support, sigma);
    let soft = gaussian(&gap.map(|v| v.map(|v| v as f32)), sigma);
    let change = soft.like(|i| {
        let share = support[i].min(mass[i]) / mass[i].max(0.001);
        soft[i].map(|v| v * share)
    });
    let change = resize_linear(&change, face.image.shape());
    let image = &mut layers.parts[index].image;
    image.zip_apply(&change, |pixel, change| {
        for c in 0..3 {
            let value = f32::from(pixel[c]) + change[c];
            pixel[c] = value.clamp(0.0, 255.0).round_ties_even() as u8;
        }
    });
}
