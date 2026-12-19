use crate::grid::{Gray, Grid, Mask, Rgb, Rgba8, Window};
use crate::layers::{Blend, Layers, Part};
use crate::ops::color::{linear, linear_u8, luma, srgb};
use crate::ops::filter::{Edge, gaussian_1d, gaussian_axes, per_channel};
use crate::ops::label::label;
use crate::ops::math::{
    gradient, interp, median, median_f32, median_rgb, percentile_f32, smoothstep,
};
use crate::ops::morph::{cross, erode, fill_holes, open, open_1d, square};
use crate::ops::sample::inset;
use crate::repair::head_cast::HeadCast;

const CHIN_SHADOW_CONTRAST: f64 = 12.0;
/// How far short of fully lit the skin below the cast may be. A pointed cast
/// over graded skin brightens slowly, and the strictest edge can fall past the
/// end of the neck.
const LIT_SLACK: [f64; 3] = [0.1, 0.2, 0.3];
/// Share of the neck's width a shadow down one side covers at least.
const SIDE_WIDTH: f64 = 0.2;
/// A neck narrower than this share of its layer is painted with the body.
const WIDE_NECK: f64 = 0.7;
const JAW_UNDER: f64 = 0.05;
const JAW_INK_DEPTH: f64 = 0.15;
const JAW_DIP: f32 = 10.0;
const JAW_INK: f32 = 40.0;

fn share(fraction: f64, of: usize) -> i64 {
    (fraction * of as f64).round_ties_even() as i64
}

fn chin_shadow_edge(
    luma: &Gray,
    interior: &Mask,
    face_bottom: &[i64],
    slack: f64,
) -> Option<usize> {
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
    (steep..h).find(|&y| profile[y] >= lit - slack * (lit - dark))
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
    // A shadow down one side of the neck is wider than a tendon and stays.
    let dark: Vec<bool> = level.iter().map(|&level| level < floor).collect();
    let side = open_1d(&dark, (SIDE_WIDTH * w as f64) as usize);
    for (pixel, (&dark, &side)) in lit.data_mut().iter_mut().zip(dark.iter().zip(&side)) {
        if dark && !side {
            *pixel = clear;
        }
    }
    let sigma = (0.05 * w as f64).max(1.0);
    Some(per_channel(&lit, |row| gaussian_axes(row, 0.0, sigma)))
}

fn neck_interior(img: &Rgba8, margin: f64) -> Mask {
    // Near-opaque pinholes in otherwise solid skin are valid shadow samples.
    // Only the edge of the painted neck needs an inset.
    let solid = fill_holes(&img.map(|p| p[3] > 250)).zip(img, |&inside, p| inside && p[3] >= 240);
    inset(&solid).map(|&depth| depth > margin)
}

/// The part of a wide neck layer that receives the cast. A neck painted in one
/// piece with the shoulders or chest would otherwise be measured across them.
fn throat(neck: &Part, face: &Part) -> Option<Window> {
    let (h, w) = neck.image.shape();
    let (row, columns) = (0..face.image.h()).rev().find_map(|y| {
        let solid: Vec<usize> = (0..face.image.w())
            .filter(|&x| face.image[(y, x)][3] > 127)
            .collect();
        (!solid.is_empty()).then_some((y, solid))
    })?;
    let (sx, sy) = neck.texels_per_unit();
    let chin = (face.texel_y(row) - neck.place[1]) * sy;
    let x = (face.texel_x(columns[columns.len() / 2]) - neck.place[0]) * sx;
    if !(0.0..h as f64).contains(&chin) || !(0.0..w as f64).contains(&x) {
        return None;
    }
    let x = x as usize;
    let above = (chin - 0.15 * face.place[3] * sy).max(0.0) as usize;
    let solid = |y: usize, x: usize| neck.image[(y, x)][3] > 127;
    let (x0, x1) = (above..=chin as usize)
        .filter(|&y| solid(y, x))
        .map(|y| {
            let x0 = (0..x).rev().find(|&x| !solid(y, x)).map_or(0, |x| x + 1);
            let x1 = (x..w).find(|&x| !solid(y, x)).unwrap_or(w);
            (x0, x1)
        })
        .min_by_key(|(x0, x1)| x1 - x0)?;
    let width = x1 - x0;
    (width >= 12 && (width as f64) < WIDE_NECK * w as f64).then(|| Window {
        y0: 0,
        y1: h.min(chin as usize + width),
        x0,
        x1,
    })
}

pub fn neck_shadow_split(layers: &mut Layers) {
    let (Some(at), Some(face), None) = (
        layers.position("neck"),
        layers.get("face"),
        layers.position("face-shadow"),
    ) else {
        return;
    };
    let window = throat(&layers.parts[at], face);
    split(layers);
    let Some(window) = window.filter(|_| !layers.has("face-shadow")) else {
        return;
    };
    let whole = layers.parts[at].clone();
    let (sx, sy) = whole.texels_per_unit();
    let neck = &mut layers.parts[at];
    neck.image = whole.image.crop(window);
    neck.place = [
        whole.place[0] + window.x0 as f64 / sx,
        whole.place[1] + window.y0 as f64 / sy,
        window.w() as f64 / sx,
        window.h() as f64 / sy,
    ];
    split(layers);
    let lit = std::mem::replace(&mut layers.parts[at], whole).image;
    layers.parts[at].image.paste(window.y0, window.x0, &lit);
}

fn split(layers: &mut Layers) {
    let Some(neck_index) = layers.position("neck") else {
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
    // The shadow can fall past the end of the neck as the head nods.
    let (sheet_h, sheet_w) = (h + pad_y + share(0.35, h) as usize, w + 2 * pad_x);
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
    let level = drawn.map(|&pixel| luma(pixel));
    let ramp = share(0.05, h).max(2);
    let deep = share(0.12, h).max(3);
    let found = LIT_SLACK.into_iter().find_map(|slack| {
        let edge = chin_shadow_edge(&level, &interior, bottom, slack)?;
        let band = Grid::from_fn(h, w, |y, x| {
            let below = y as i64 - (bottom[x] + edge as i64 + ramp);
            interior[(y, x)] && (0..deep).contains(&below)
        });
        Some((edge, lit_columns(&tex, &band)?))
    });
    let Some((edge, lit)) = found else {
        return;
    };
    let skin: Vec<[f64; 3]> = (0..w)
        .map(|x| lit[(0, x)].map(|v| linear(v / 255.0)))
        .collect();
    let paint: Grid<[f64; 3]> = Grid::from_fn(h, w, |y, x| {
        let below = y as i64 - (bottom[x] + edge as i64 + ramp);
        let t = (below as f64 / (2 * ramp) as f64).clamp(0.0, 1.0);
        let (drawn, own) = (drawn[(y, x)], tex[(y, x)]);
        std::array::from_fn(|c| linear(mix(f64::from(drawn[c]), f64::from(own[c]), t) / 255.0))
    });
    let light = Grid::from_fn(h, w, |y, x| {
        std::array::from_fn(|c| paint[(y, x)][c] / skin[x][c].max(1e-6))
    });
    let visible = shown.count() >= 20 && layers.source.is_some();
    let seen = if visible { &shown } else { &interior };
    let Some(cast) = HeadCast::fit(&light, seen, &jaw, pad_x, edge)
        .or_else(|| HeadCast::fit(&light, &interior, &jaw, pad_x, edge))
    else {
        return;
    };
    let encode = |v: f64| (255.0 * srgb(v)).round_ties_even() as u8;
    let depth = inset(&interior);
    shadow.image = Grid::from_fn(sheet_h, sheet_w, |row, column| {
        let y = row as f64 - pad_y as f64;
        let on_neck = row.checked_sub(pad_y).zip(column.checked_sub(pad_x));
        let light = match on_neck.filter(|&(y, x)| y < h && x < w && interior[(y, x)]) {
            Some((y, x)) => {
                let feather = smoothstep(depth[(y, x)] / margin);
                cast.own(light[(y, x)], y as f64, (pad_x, x), feather)
            }
            None => cast.at(y, column),
        };
        let [r, g, b] = light.map(encode);
        [r, g, b, 255]
    });
    let mut out = img.clone();
    for (y, x, pixel) in img.cells() {
        let at = (pad_y + y, pad_x + x);
        let [r, g, b, _] = shadow.image[at];
        if pixel[3] == 0 || [r, g, b] == [255; 3] {
            continue;
        }
        let hidden = y as i64 <= bottom[x];
        // Nothing of the skin can be read through near-black ink.
        let light = [r, g, b].map(linear_u8);
        let clear = smoothstep((light.iter().sum::<f64>() / 3.0 - 0.06) / 0.12);
        for (c, light) in light.into_iter().enumerate() {
            let ceiling = skin[x][c].max(paint[(y, x)][c]);
            let lifted = if hidden && interior[(y, x)] {
                skin[x][c]
            } else {
                mix(
                    skin[x][c],
                    (paint[(y, x)][c] / light.max(0.02)).min(ceiling),
                    clear,
                )
            };
            out[(y, x)][c] = encode(lifted.clamp(0.0, 1.0));
        }
    }
    layers.parts[neck_index].image = out;
    layers.parts.push(shadow);
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKIN: [f32; 3] = [240.0, 205.0, 180.0];

    /// A pointed face over a neck layer `left..right` down to `end`, whose skin takes
    /// `light(x, depth below the jaw)` of its full colour.
    fn portrait(
        (left, right, end): (usize, usize, usize),
        shown: impl Fn(usize, usize) -> bool,
        light: impl Fn(f64, f64) -> f64,
    ) -> Layers {
        let jaw = |x: f64| 110.0 - 0.6 * (x - 100.0).abs();
        let face = Rgba8::from_fn(100, 100, |y, x| {
            let inside = (y as f64 + 20.5) < jaw(x as f64 + 50.5);
            [240, 205, 180, if inside { 255 } else { 0 }]
        });
        let neck = Rgba8::from_fn(end - 60, right - left, |y, x| {
            let (cx, cy) = ((left + x) as f64 + 0.5, y as f64 + 60.5);
            let [r, g, b] = SKIN.map(|c| (f64::from(c) * light(cx, cy - jaw(cx))) as u8);
            [r, g, b, if shown(y + 60, left + x) { 255 } else { 0 }]
        });
        let place = [left as f64, 60.0, (right - left) as f64, (end - 60) as f64];
        crate::repair::drawn::layers([
            ("neck", place, neck),
            ("face", [50.0, 20.0, 100.0, 100.0], face),
        ])
    }

    fn green(layers: &Layers, (y, x): (usize, usize)) -> f64 {
        let neck = layers.get("neck").unwrap();
        f64::from(neck.image[(y - 60, x - neck.place[0] as usize)][1])
    }

    #[test]
    fn a_pointed_cast_over_graded_skin_on_a_short_neck_is_lifted() {
        let mut layers = portrait(
            (60, 140, 132),
            |_, _| true,
            |x, depth| {
                let tip = 26.0 - 0.3 * (x - 100.0).abs();
                if depth < tip {
                    0.78
                } else {
                    0.86 + 0.14 * ((depth - tip) / 25.0).min(1.0)
                }
            },
        );
        neck_shadow_split(&mut layers);
        assert!(layers.has("face-shadow"));
        assert!(green(&layers, (118, 100)) > 0.85 * 205.0);
    }

    #[test]
    fn a_neck_painted_with_the_shoulders_gives_up_its_cast_and_keeps_them() {
        let shown = |y: usize, x: usize| (75..125).contains(&x) || y >= 135;
        let cast = |_, depth| if depth < 12.0 { 0.7 } else { 1.0 };
        let mut layers = portrait((10, 190, 160), shown, cast);
        let before = layers.clone();
        neck_shadow_split(&mut layers);
        assert!(layers.has("face-shadow"));
        assert!(green(&layers, (115, 100)) > 0.95 * 205.0);
        assert_eq!(layers.parts[0].place, before.parts[0].place);
        for at in [(140, 20), (150, 100), (140, 180)] {
            assert_eq!(green(&layers, at), green(&before, at));
        }
    }

    #[test]
    fn a_shadow_down_one_side_of_the_neck_continues_behind_the_cast() {
        let side = |x: f64| if x > 112.0 { 0.75 } else { 1.0 };
        let mut layers = portrait(
            (60, 140, 160),
            |_, _| true,
            |x, depth| if depth < 12.0 { 0.5 } else { side(x) },
        );
        neck_shadow_split(&mut layers);
        assert!(layers.has("face-shadow"));
        assert!(green(&layers, (108, 90)) > 0.95 * 205.0);
        let shaded = green(&layers, (100, 126)) / 205.0;
        assert!((0.7..0.8).contains(&shaded), "{shaded}");
    }

    #[test]
    fn a_tendon_crossing_the_cast_stays_on_the_neck() {
        let tendon = |x: f64| (84.0..88.0).contains(&x);
        let mut layers = portrait(
            (60, 140, 160),
            |_, _| true,
            |x, depth| {
                let cast = if depth < 14.0 { 0.75 } else { 1.0 };
                cast * if tendon(x) && depth < 45.0 { 0.8 } else { 1.0 }
            },
        );
        neck_shadow_split(&mut layers);
        let shadow = layers.get("face-shadow").unwrap();
        let cast = |y: f64, x: f64| {
            let [left, top, _, _] = shadow.place;
            f64::from(shadow.image[((y - top) as usize, (x - left) as usize)][1])
        };
        // Nine rows below the jaw at both columns.
        assert!((cast(110.0, 86.0) - cast(115.0, 94.0)).abs() < 6.0);
        let mark = green(&layers, (110, 86)) / green(&layers, (115, 94));
        assert!((0.75..0.9).contains(&mark), "{mark}");
    }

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
