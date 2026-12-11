use crate::grid::{Gray, Grid, Mask, Rgb, Rgba8};
use crate::layers::{Blend, Layers, Part};
use crate::ops::color::{linear, luma, srgb};
use crate::ops::filter::{Edge, gaussian_1d, gaussian_axes, per_channel};
use crate::ops::label::label;
use crate::ops::math::{gradient, interp, median, median_f32, median_rgb, percentile_f32};
use crate::ops::morph::{cross, erode, fill_holes, open, square};
use crate::ops::sample::{inset, nearest, nearest_scaled};

const CHIN_SHADOW_CONTRAST: f64 = 12.0;
const CHIN_SHADOW_BLACK: f64 = 0.15;
const JAW_UNDER: f64 = 0.05;
const JAW_INK_DEPTH: f64 = 0.15;
const JAW_DIP: f32 = 10.0;
const JAW_INK: f32 = 40.0;

fn share(fraction: f64, of: usize) -> i64 {
    (fraction * of as f64).round_ties_even() as i64
}

fn chin_shadow_edge(luma: &Gray, interior: &Mask, face_bottom: &[i64]) -> Option<usize> {
    let (h, w) = luma.shape();
    let profile: Vec<f64> = (0..h)
        .map(|below| {
            let seen: Vec<f32> = face_bottom
                .iter()
                .enumerate()
                .filter_map(|(x, &bottom)| {
                    let y = usize::try_from(bottom + below as i64).ok()?;
                    (y < h && interior[(y, x)]).then(|| luma[(y, x)])
                })
                .collect();
            if seen.len() as f64 >= (0.3 * w as f64).max(3.0) {
                f64::from(median_f32(&seen))
            } else {
                f64::NAN
            }
        })
        .collect();
    let reach = share(0.03, h).max(1) as usize;
    let steep = (reach..h.saturating_sub(reach))
        .map(|y| (y, profile[y + reach] - profile[y - reach]))
        .filter(|(_, rise)| !rise.is_nan())
        .reduce(|best, next| if next.1 > best.1 { next } else { best })?
        .0;
    let dark = profile[..=steep].iter().copied().fold(f64::NAN, f64::min);
    let end = (steep + share(0.25, h).max(2) as usize).min(h);
    let lit = profile[steep..end].iter().copied().fold(f64::NAN, f64::max);
    if lit - dark < CHIN_SHADOW_CONTRAST {
        return None;
    }
    (steep..h).find(|&y| profile[y] >= lit - 0.1 * (lit - dark))
}

#[derive(Clone, Copy, PartialEq)]
enum Fill {
    None,
    Skin,
    Ink,
}

fn without_jaw_ink(drawn: Rgb, bottom: &[i64], shown: &Mask) -> Rgb {
    let (h, w) = drawn.shape();
    let luma = drawn.map(|&pixel| luma(pixel));
    let depth = |y: usize, x: usize| y as i64 - bottom[x];
    let deepest = share(JAW_INK_DEPTH, h).max(8);
    let zone = Grid::from_fn(h, w, |y, x| {
        shown[(y, x)] && (1..=deepest).contains(&depth(y, x)) && bottom[x] >= 0
    });
    if zone.count() < 20 {
        return drawn;
    }
    let limit = percentile_f32(&luma.select(&zone), 75.0) - JAW_INK;
    let dark = zone.zip(&luma, |&zone, &luma| zone && luma < limit);
    let rows: Vec<Vec<usize>> = (0..w)
        .map(|x| (0..h).filter(|&y| zone[(y, x)]).collect())
        .collect();
    let mut ends = Vec::new();
    for (x, seen) in rows.iter().enumerate() {
        let light: Vec<f32> = seen.iter().map(|&y| luma[(y, x)]).collect();
        let rest = light
            .windows(4)
            .position(|run| run[0] > median_f32(&run[1..]) - JAW_DIP);
        if let Some(index) = rest.filter(|&index| index > 0) {
            ends.push(depth(seen[index], x) as f64);
        }
    }
    let line = if ends.len() >= 5 {
        median(&ends) as i64
    } else {
        2
    };
    let labels = label(&dark, true);
    let solid = labels.mask_of(&labels.touched(&open(&dark, &square(line as usize + 2), 1)));
    let level: Vec<f64> = bottom.iter().map(|&y| y as f64).collect();
    let slope = gradient(&gaussian_1d(&level, 2.0, Edge::Reflect), 1.0);
    let mut fills = vec![(Fill::None, 0, [0.0; 3]); w];
    for (x, seen) in rows.iter().enumerate() {
        let Some(&first) = seen.first() else {
            continue;
        };
        let clear: Vec<[f32; 3]> = seen
            .iter()
            .filter(|&&y| depth(y, x) > line && !dark[(y, x)])
            .take(3)
            .map(|&y| drawn[(y, x)])
            .collect();
        if solid[(first, x)] {
            fills[x] = (Fill::Ink, first as i64, drawn[(first, x)]);
        } else if !clear.is_empty() {
            let reach = (line as f64 * slope[x].hypot(1.0).min(2.0)).round_ties_even() as i64;
            fills[x] = (Fill::Skin, bottom[x] + reach + 1, median_rgb(&clear));
        }
    }
    let mut out = drawn;
    let up = share(JAW_UNDER, h).max(4);
    for (x, &(kind, end, _)) in fills.iter().enumerate() {
        if kind == Fill::None {
            continue;
        }
        let like: Vec<[f32; 3]> = fills[x.saturating_sub(2)..(x + 3).min(w)]
            .iter()
            .filter(|fill| fill.0 == kind)
            .map(|fill| fill.2)
            .collect();
        let colour = median_rgb(&like);
        for y in (bottom[x] - up).max(0)..end.min(h as i64) {
            out[(y as usize, x)] = colour;
        }
    }
    out
}

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a * (1.0 - t) + b * t
}

fn lit_columns(tex: &Rgb, band: &Mask) -> Option<Grid<[f64; 3]>> {
    let (h, w) = tex.shape();
    let medians: Vec<(f64, [f32; 3])> = (0..w)
        .filter_map(|x| {
            let seen: Vec<[f32; 3]> = (0..h)
                .filter(|&y| band[(y, x)])
                .map(|y| tex[(y, x)])
                .collect();
            (!seen.is_empty()).then(|| (x as f64, median_rgb(&seen)))
        })
        .collect();
    if medians.is_empty() || (medians.len() as f64) < 0.3 * w as f64 {
        return None;
    }
    let columns: Vec<f64> = medians.iter().map(|found| found.0).collect();
    let values: [Vec<f64>; 3] = [0, 1, 2].map(|c| {
        let channel = medians.iter().map(|found| f64::from(found.1[c]));
        channel.collect()
    });
    let mut lit = Grid::from_fn(1, w, |_, x| {
        values
            .each_ref()
            .map(|values| interp(x as f64, &columns, values))
    });
    let light = |pixel: &[f64; 3]| luma(pixel.map(|v| v as f32));
    let level: Vec<f32> = lit.data().iter().map(light).collect();
    let bright = percentile_f32(&level, 60.0);
    let clear = [0, 1, 2].map(|c| {
        let values = lit.data().iter().zip(&level);
        let values = values.filter(|(_, level)| **level >= bright);
        median(&values.map(|(pixel, _)| pixel[c]).collect::<Vec<_>>())
    });
    let floor = 0.92 * light(&clear);
    for (pixel, &level) in lit.data_mut().iter_mut().zip(&level) {
        if level < floor {
            *pixel = clear;
        }
    }
    let sigma = (0.05 * w as f64).max(1.0);
    Some(per_channel(&lit, |row| gaussian_axes(row, 0.0, sigma)))
}

fn spread_sheet(sheet: &mut Grid<[f64; 3]>, known: &Mask, jaw: &[i64], frame: [usize; 3]) {
    let (h, w) = sheet.shape();
    let [top, left, right] = frame;
    let lowest = jaw.iter().copied().min().unwrap_or(0);
    let lift: Vec<usize> = jaw.iter().map(|&y| (y - lowest) as usize).collect();
    let highest = lift.iter().copied().max().unwrap_or(0);
    let span = h + highest;
    let row = |y: usize, x: usize| (y + lift[x]).checked_sub(highest).filter(|&y| y < h);
    let unseen = Grid::from_fn(span, w, |y, x| !row(y, x).is_some_and(|y| known[(y, x)]));
    let (_, at) = nearest_scaled(&unseen, (1e3, 1.0));
    let carried = at.map(|&(y, x)| {
        let held = (y + lift[x]).saturating_sub(highest).min(h - 1);
        sheet[(held, x)]
    });
    let smooth = per_channel(&carried, |plane| gaussian_axes(plane, 2.0, 1.0));
    for y in 0..h {
        for x in 0..w {
            if known[(y, x)] {
                continue;
            }
            let from = (y + highest - lift[x], x);
            let rim = y >= top && (left..right).contains(&x);
            sheet[(y, x)] = if rim { carried[from] } else { smooth[from] };
        }
    }
}

fn neck_interior(img: &Rgba8, margin: f64) -> Mask {
    // Near-opaque pinholes in otherwise solid skin are valid shadow samples.
    // Only the edge of the painted neck needs an inset.
    let solid = fill_holes(&img.map(|p| p[3] > 250)).zip(img, |&inside, p| inside && p[3] >= 240);
    inset(&solid).map(|&depth| depth > margin)
}

pub fn neck_shadow_split(layers: &mut Layers) {
    let (Some(neck_index), Some(_), None) = (
        layers.position("neck"),
        layers.position("face"),
        layers.position("face-shadow"),
    ) else {
        return;
    };
    let neck = &layers.parts[neck_index];
    let img = &neck.image;
    let (h, w) = img.shape();
    let margin = share(0.04, w).max(2) as f64;
    let interior = neck_interior(img, margin);
    if interior.count() < 20 {
        return;
    }
    let (pad_x, pad_y) = (share(0.5, w) as usize, share(0.5, h) as usize);
    let (sheet_h, sheet_w) = (h + pad_y, w + 2 * pad_x);
    let [x, y, pw, ph] = neck.place;
    let (sx, sy) = (pw / w as f64, ph / h as f64);
    let place = [
        x - pad_x as f64 * sx,
        y - pad_y as f64 * sy,
        sheet_w as f64 * sx,
        sheet_h as f64 * sy,
    ];
    let mut shadow = Part::new("face-shadow", place, Rgba8::new(sheet_h, sheet_w, [0; 4]));
    shadow.blend = Blend::Multiply;
    shadow.masks = vec!["neck".to_owned()];
    shadow.after = Some("neck".to_owned());
    let face = shadow
        .sample_canvas(&layers.canvas_alpha(&["face"]))
        .map(|&alpha| alpha > 0.5);
    let over_neck = (pad_x..pad_x + w)
        .filter(|&x| (pad_y..sheet_h).any(|y| face[(y, x)]))
        .count();
    if (over_neck as f64) < 0.5 * w as f64 {
        return;
    }
    let (columns, chin): (Vec<f64>, Vec<f64>) = (0..sheet_w)
        .filter_map(|x| {
            let last = (0..sheet_h).rev().find(|&y| face[(y, x)])?;
            Some((x as f64, last as f64 - pad_y as f64))
        })
        .unzip();
    let jaw: Vec<i64> = (0..sheet_w)
        .map(|x| interp(x as f64, &columns, &chin).round_ties_even() as i64)
        .collect();
    let bottom = &jaw[pad_x..pad_x + w];

    let front: Vec<&str> = layers.parts[neck_index + 1..]
        .iter()
        .filter(|part| part.blend == Blend::Normal && part.opacity > 0.0 && part.masks.is_empty())
        .map(|part| part.name.as_str())
        .collect();
    let clear = neck
        .sample_canvas(&layers.canvas_alpha(&front))
        .map(|&alpha| alpha < 0.02);
    let shown = erode(&clear, &cross(), 1).and(&interior);
    let tex = img.rgb();
    let drawn = match layers.sample_source(neck) {
        Some(mut drawn) => {
            for (y, x, &shown) in shown.cells() {
                if !shown {
                    drawn[(y, x)] = tex[(y, x)];
                }
            }
            without_jaw_ink(drawn, bottom, &shown)
        }
        None => tex.clone(),
    };
    let Some(edge) = chin_shadow_edge(&drawn.map(|&pixel| luma(pixel)), &interior, bottom) else {
        return;
    };
    let ramp = share(0.05, h).max(2);
    let below = |y: usize, x: usize| y as i64 - (bottom[x] + edge as i64 + ramp);
    let deep = share(0.12, h).max(3);
    let band = Grid::from_fn(h, w, |y, x| {
        interior[(y, x)] && (0..deep).contains(&below(y, x))
    });
    let Some(lit) = lit_columns(&tex, &band) else {
        return;
    };

    let fade = |y: usize, x: usize| (below(y, x) as f64 / (2 * ramp) as f64).clamp(0.0, 1.0);
    let toward = |from: [f64; 3], y: usize, x: usize| {
        let t = fade(y, x);
        std::array::from_fn(|c| linear(mix(from[c], f64::from(tex[(y, x)][c]), t) / 255.0))
    };
    let target: Grid<[f64; 3]> =
        Grid::from_fn(h, w, |y, x| toward(drawn[(y, x)].map(f64::from), y, x));
    let base: Grid<[f64; 3]> = Grid::from_fn(h, w, |y, x| toward(lit[(0, x)], y, x));
    let reach = |y: usize, x: usize| below(y, x) < 2 * ramp;
    let inner = Grid::from_fn(h, w, |y, x| interior[(y, x)] && reach(y, x));
    let mut sheet = Grid::new(sheet_h, sheet_w, [1.0; 3]);
    let mut known = Mask::new(sheet_h, sheet_w, false);
    let mut shaded = false;
    for (y, x) in inner.points() {
        let (target, base) = (target[(y, x)], base[(y, x)]);
        let factor: [f64; 3] =
            std::array::from_fn(|c| (target[c] / base[c].max(1e-6)).clamp(0.0, 1.0));
        shaded |= factor.iter().any(|&v| v < 0.97);
        sheet[(pad_y + y, pad_x + x)] = factor;
        known[(pad_y + y, pad_x + x)] = true;
    }
    if !shaded {
        return;
    }
    spread_sheet(&mut sheet, &known, &jaw, [pad_y, pad_x, pad_x + w]);

    let (_, near) = nearest(&inner.not());
    let encode = |v: f64| (255.0 * srgb(v)).round_ties_even() as u8;
    let mut out = img.clone();
    for (y, x, pixel) in img.cells() {
        let at = (y, x);
        if !reach(y, x) || pixel[3] == 0 {
            continue;
        }
        for c in 0..3 {
            let lifted = if inner[at] {
                target[at][c].max(base[at][c])
            } else {
                let paint = f64::from(linear(tex[at][c] / 255.0));
                let factor = sheet[(pad_y + y, pad_x + x)][c].max(CHIN_SHADOW_BLACK);
                (paint / factor).min(paint.max(base[near[at]][c]))
            };
            out[at][c] = encode(lifted.clamp(0.0, 1.0));
        }
    }
    shadow.image = sheet.map(|pixel| {
        let [r, g, b] = pixel.map(encode);
        [r, g, b, 255]
    });
    if layers.source.is_some() {
        super::neck_shadow_fill::complete(&mut shadow.image, &shown, img, &jaw, pad_x, pad_y);
    }
    layers.parts[neck_index].image = out;
    layers.parts.push(shadow);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearly_opaque_skin_inside_a_cast_does_not_make_a_false_neck_edge() {
        let mut image = Rgba8::from_fn(25, 25, |y, x| {
            let alpha = if (2..23).contains(&x) && (2..23).contains(&y) {
                255
            } else {
                0
            };
            [180, 135, 110, alpha]
        });
        image[(12, 12)][3] = 249;
        image[(6, 12)][3] = 0;
        let seen = neck_interior(&image, 2.0);
        assert!(seen[(12, 12)]);
        assert!(seen[(13, 12)]);
        assert!(!seen[(6, 12)]);
        assert!(!seen[(7, 12)]);
        assert!(!seen[(2, 12)]);
    }
}
