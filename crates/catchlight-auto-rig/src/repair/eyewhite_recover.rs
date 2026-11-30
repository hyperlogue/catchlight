use crate::grid::{Mask, Rgba8};
use crate::layers::{Layers, Order, Part, Region};
use crate::ops::color::max_channel;
use crate::ops::filter::gaussian;
use crate::ops::label::label;
use crate::ops::math::{argmax, median_f32, polyfit, polyval};
use crate::ops::morph::{disk, open};
use crate::paint::nc_fill;

const RECOVER_STRAND: f64 = 0.02;
const RECOVER_THIN: f64 = 0.1;
const RECOVER_LOW: f64 = 0.3;
const RECOVER_CLEAR: f64 = 0.15;

fn lower_edge(ink: &Mask, reach: usize) -> Option<Vec<f64>> {
    let (mut columns, mut rows) = (Vec::new(), Vec::new());
    for x in 0..ink.w() {
        let Some(first) = (reach..ink.h()).find(|&y| ink[(y, x)]) else {
            continue;
        };
        let end = (first..ink.h())
            .find(|&y| !ink[(y, x)])
            .unwrap_or_else(|| ink.h());
        columns.push(x as f64);
        rows.push(first as f64 + (end - first) as f64 / 2.0);
    }
    if columns.len() < 3 {
        return None;
    }
    let mut keep = vec![true; columns.len()];
    let mut fit = Vec::new();
    for _ in 0..3 {
        let kept = |values: &[f64]| -> Vec<f64> {
            let pairs = values.iter().zip(&keep);
            pairs.filter_map(|(&v, &keep)| keep.then_some(v)).collect()
        };
        fit = polyfit(&kept(&columns), &kept(&rows), 2);
        let pairs = columns.iter().zip(&rows);
        let off: Vec<f64> = pairs.map(|(&x, y)| y - polyval(&fit, x)).collect();
        let held = kept(&off);
        let mean = held.iter().sum::<f64>() / held.len() as f64;
        let variance = held.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / held.len() as f64;
        let limit = 2.5 * variance.sqrt().max(1.0);
        keep = off.iter().map(|off| off.abs() < limit).collect();
    }
    Some((0..ink.w()).map(|x| polyval(&fit, x as f64)).collect())
}

fn recovered_opening(ink: &Mask, disc: &Mask) -> Option<Mask> {
    let window = disc.bounds()?;
    if !ink.any() {
        return None;
    }
    let (h, w) = ink.shape();
    let (width, height) = (window.w() as f64, window.h() as f64);
    let rows: usize = disc.points().iter().map(|&(y, _)| y).sum();
    let reach = rows as f64 / disc.count() as f64 + RECOVER_LOW * height;
    let lower = lower_edge(ink, reach as usize).unwrap_or_else(|| vec![window.y1 as f64; w]);

    let radius = |share: f64| (share * width).round_ties_even().max(1.0) as usize;
    let upper = open(ink, &disk(radius(RECOVER_STRAND)), 1);
    let mut opening = Mask::new(h, w, false);
    for (x, &lower) in lower.iter().enumerate() {
        let clear = (lower - RECOVER_CLEAR * height).clamp(0.0, h as f64) as usize;
        if let Some(lash) = (0..clear).rev().find(|&y| upper[(y, x)]) {
            for y in lash + 1..h {
                opening[(y, x)] = (y as f64) < lower;
            }
        }
    }
    let labels = label(&open(&opening, &disk(radius(RECOVER_THIN)), 1), false);
    let held = labels.counts(disc);
    let best = argmax(&held);
    (*held.get(best)? > 0).then(|| labels.mask(best + 1))
}

fn recovered_eyewhite(layers: &Layers, lash: &Part, iris: &Part) -> Option<Rgba8> {
    let iris = lash.sample_alpha(iris);
    let ink = lash.image.map(|pixel| pixel[3] > 127);
    let opening = recovered_opening(&ink, &iris.map(|&alpha| alpha > 0.5))?;
    let cover = iris.zip(&lash.image, |&iris, pixel| {
        f64::from(iris).max(f64::from(pixel[3]) / 255.0)
    });
    let clear = opening.zip(&cover, |&open, &cover| open && cover < 0.1);
    if !clear.any() {
        return None;
    }
    let rgb = layers.sample_source(lash)?;
    let value = rgb.map(|&pixel| max_channel(pixel));
    let limit = median_f32(&value.select(&clear));
    let trusted = clear.zip(&value, |&clear, &value| clear && value >= limit);
    let fill = nc_fill(&rgb, &trusted, 4.0);
    let alpha = gaussian(&opening.to_gray(), 0.7);
    Some(Rgba8::from_fn(opening.h(), opening.w(), |y, x| {
        let at = (y, x);
        let [r, g, b] = if trusted[at] { rgb[at] } else { fill[at] };
        [r, g, b, alpha[at] * 255.0].map(|v| v.clamp(0.0, 255.0) as u8)
    }))
}

pub fn eyewhite_recover(layers: &mut Layers) {
    for side in ["r", "l"] {
        let name = format!("eyewhite-{side}");
        let iris = format!("irides-{side}");
        let drawn = |part: &Part| part.image.data().iter().any(|pixel| pixel[3] > 127);
        if layers.get(&name).is_some_and(drawn) {
            continue;
        }
        let (Some(lash), Some(disc)) = (layers.get(&format!("eyelash-{side}")), layers.get(&iris))
        else {
            continue;
        };
        let place = lash.place;
        let Some(image) = recovered_eyewhite(layers, lash, disc) else {
            continue;
        };
        layers.mint(&name, image, place, Order::Before(&iris), &[]);
        if let Some(part) = layers.get_mut(&name) {
            part.region = Some(Region::Head);
        }
    }
}
