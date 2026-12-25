use glam::DVec2;

use crate::facepaint::eye_opening;
use crate::grid::{Gray, Grid, Mask};
use crate::layers::{Layers, Order, Part};
use crate::ops::color::{delta_e, luma, srgb_to_lab};
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::math::{Polynomial, interp, linspace, median, median_f32, median_rgb, range};
use crate::ops::morph::{close, dilate, disk, erode, propagate, square};
use crate::ops::par;
use crate::ops::sample::{distance, inset, nearest};
use crate::paint::nc_fill;

const LASH_INK_LUMA: f32 = 0.45;
const LASH_PIECE_MIN: f64 = 4.0;
const LASH_SKIRT: f64 = 2.0;
const LID_FILL_SIGMA: f64 = 0.08;
const LID_SKIN: f32 = 24.0;

/// Which of a lash's `stroke` goes with the upper lid. The wing at the outer
/// corner does as a whole, down to where it gets as thin as the lower lash.
#[must_use]
pub fn stroke_ownership(alpha: &Gray, upper: &Mask, stroke: &Mask) -> Mask {
    let mask = stroke.zip(alpha, |&stroke, &alpha| stroke && alpha > 0.04);
    let Some(window) = mask.bounds() else {
        return upper.clone();
    };
    let span = (window.w() - 1) as f64;
    let from = (window.x0 as f64 + 0.3 * span) as usize;
    let to = (window.x0 as f64 + 0.7 * span) as usize;
    let middle = mask.like(|(_, x)| (from..=to).contains(&x));
    let ink = mask.zip(alpha, |&mask, &alpha| mask && alpha >= 0.5);
    let below = ink.and(&middle).and_not(upper);
    let mut rows = vec![0.0; to + 1 - from];
    for (_, x) in below.points() {
        rows[x - from] += 1.0;
    }
    rows.retain(|&rows| rows > 0.0);
    let lower = if rows.is_empty() { 0.0 } else { median(&rows) };
    let thick = (0.75 * lower).max(0.012 * span).max(1.0);

    // Halves that were given apart can leave a gap between them.
    let gap = (0.01 * span).round_ties_even().max(1.0) as usize;
    let core = inset(&close(&ink, &disk(gap), 1)).map(|&inset| inset > thick);
    let core = propagate(&core.and(upper).and(&middle), &core, &square(3));
    let wing = if core.any() {
        distance(&core.not())
            .map(|&away| away <= thick + 1.5)
            .and(&mask)
    } else {
        core
    };
    let thin = mask.and_not(&wing).and_not(upper);
    let lower = propagate(&thin.and(&middle), &thin, &square(3));
    let hangs = propagate(&middle.and(upper).and(&mask).or(&wing), &mask, &square(3));
    let owned = upper.or(&wing).or(&hangs.and_not(&lower));

    // The faint rim of a stroke goes with it.
    let (away, stroke) = nearest(&mask.not());
    owned.like(|cell| owned[if away[cell] < 3.0 { stroke[cell] } else { cell }])
}

fn centre(socket: &Part) -> Option<DVec2> {
    let (mut sum, mut total) = (DVec2::ZERO, 0.0);
    for (row, column, pixel) in socket.image.cells() {
        let alpha = f64::from(pixel[3]);
        sum += alpha * DVec2::new(socket.texel_x(column), socket.texel_y(row));
        total += alpha;
    }
    (total > 0.0).then(|| sum / total)
}

#[must_use]
pub fn socket_centre(layers: &Layers, side: &str) -> Option<DVec2> {
    eye_opening(layers, side).and_then(centre)
}

#[must_use]
pub fn socket_tilt(layers: &Layers) -> f64 {
    match (socket_centre(layers, "l"), socket_centre(layers, "r")) {
        (Some(left), Some(right)) => (left.y - right.y).atan2(left.x - right.x),
        _ => 0.0,
    }
}

fn socket_divider(socket: &Part, centre: DVec2, tilt: f64, lash: &Part) -> Grid<f64> {
    let (h, w) = lash.image.shape();
    let (s, c) = tilt.sin_cos();
    let turned = |part: &Part, row: usize, column: usize| {
        let (x, y) = (part.texel_x(column), part.texel_y(row));
        (x * c + y * s, y * c - x * s)
    };
    let solid: Vec<(f64, f64)> = socket
        .image
        .cells()
        .filter(|(_, _, pixel)| pixel[3] >= 128)
        .map(|(row, column, _)| turned(socket, row, column))
        .collect();
    let (low, high) = range(solid.iter().map(|(u, _)| *u));
    if solid.len() < 2 || high <= low {
        return Grid::from_fn(h, w, |row, _| lash.texel_y(row) - centre.y);
    }
    let count = socket.image.w().max(2);
    let mut spans: Vec<Option<(f64, f64)>> = vec![None; count];
    for (u, v) in solid {
        let at = ((u - low) / (high - low) * (count - 1) as f64).round_ties_even() as usize;
        let span = spans[at.min(count - 1)].get_or_insert((v, v));
        *span = (span.0.min(v), span.1.max(v));
    }
    let (xs, middle): (Vec<f64>, Vec<f64>) = linspace(low, high, count)
        .into_iter()
        .zip(spans)
        .filter_map(|(x, span)| span.map(|(top, bottom)| (x, (top + bottom) / 2.0)))
        .unzip();
    let middle = gaussian_1d(&middle, 1.0, Edge::Reflect);
    let last = xs.len() - 1;
    let edge = (xs.len() as f64 * 0.12).round_ties_even().max(2.0) as usize;
    let edge = edge.min(xs.len());
    let before = Polynomial::fit(&xs[..edge], &middle[..edge], 1);
    let after = Polynomial::fit(&xs[xs.len() - edge..], &middle[xs.len() - edge..], 1);
    Grid::from_fn(h, w, |row, column| {
        let (x, y) = turned(lash, row, column);
        let divider = if x < xs[0] {
            before.at(x)
        } else if x > xs[last] {
            after.at(x)
        } else {
            interp(x, &xs, &middle)
        };
        y - divider
    })
}

fn skin(layers: &Layers) -> Option<[f32; 3]> {
    let face = &layers.get("face")?.image;
    let solid = face.map(|pixel| pixel[3] > 250);
    let found = face.rgb().select(&solid);
    let lab = par::range(found.len(), |i| srgb_to_lab(found[i]));
    (!lab.is_empty()).then(|| median_rgb(&lab))
}

fn split(layers: &mut Layers, side: &str, tilt: f64, skin: Option<[f32; 3]>) {
    let name = format!("eyelash-{side}");
    let (Some(lash), Some(socket)) = (layers.get(&name), eye_opening(layers, side)) else {
        return;
    };
    let Some(centre) = centre(socket) else {
        return;
    };
    let image = &lash.image;
    let alpha = image.alpha_unit();
    let body = alpha.map(|&alpha| alpha >= 0.5);
    if !body.any() {
        return;
    }
    let (dx, dy) = lash.texels_per_unit();
    let density = f64::midpoint(dx, dy);
    let area = |mask: &Mask| mask.count() as f64 / density.powi(2);
    let disk = |by: f64| disk((by * density).round_ties_even().max(1.0) as usize);

    let rgb = image.rgb();
    let seen = alpha.map(|&alpha| alpha > 0.0);
    let light = rgb.map(|&pixel| luma(pixel) / 255.0);
    let ink = body.zip(&light, |&body, &light| body && light < LASH_INK_LUMA);
    let clean = body.and_not(&dilate(&ink, &disk(1.0), 1));
    let like_skin = skin.is_none_or(|skin| {
        let off: Vec<f32> = rgb
            .select(&clean)
            .into_iter()
            .map(|pixel| delta_e(srgb_to_lab(pixel), skin))
            .collect();
        median_f32(&off) < LID_SKIN
    });
    let stroke = if like_skin && area(&erode(&clean, &disk(1.0), 1)) >= LASH_PIECE_MIN {
        let skirt = dilate(&ink, &disk(LASH_SKIRT), 1);
        let limit = median_f32(&light.select(&clean));
        seen.and(&skirt)
            .zip(&light, |&skirt, &light| skirt && light < limit)
    } else {
        seen.clone()
    };
    let lid = seen.and_not(&stroke);
    let fill = lid.any().then(|| {
        let kept = lid.and(&body);
        let (h, w) = image.shape();
        let mut fill = nc_fill(&rgb, &kept, LID_FILL_SIGMA * h.min(w) as f64);
        for cell in kept.points() {
            fill[cell] = rgb[cell];
        }
        fill
    });

    let top = socket_divider(socket, centre, tilt, lash).map(|&s| s < -1e-6 / density);
    let top = stroke_ownership(&alpha, &top, &stroke);
    let bottom = top.not();
    let cut = |mask: &Mask| {
        image.zip(mask, |&[r, g, b, a], &kept| {
            [r, g, b, if kept { a } else { 0 }]
        })
    };
    let large = |mask: &Mask| area(&mask.and(&body)) >= LASH_PIECE_MIN;
    let lid_part = |half: &Mask| {
        let mask = half.and(&seen);
        let fill = fill.as_ref().filter(|_| large(&mask))?;
        let mut out = cut(&mask);
        for cell in half.and(&stroke).points() {
            let [r, g, b] = fill[cell].map(|v| v.clamp(0.0, 255.0) as u8);
            let a = if out[cell][3] == 255 { 255 } else { 0 };
            out[cell] = [r, g, b, a];
        }
        Some(out)
    };
    let lower = bottom.and(&stroke);
    let made = [
        ("eyelid-bottom", lid_part(&bottom)),
        ("eyelash-bottom", large(&lower).then(|| cut(&lower))),
        ("eyelid-top", lid_part(&top)),
    ];
    let upper = cut(&top.and(&stroke));
    let place = lash.place;
    for (tag, image) in made {
        if let Some(image) = image {
            let tag = format!("{tag}-{side}");
            layers.mint(&tag, image, place, Order::Before(&name), &[]);
        }
    }
    if let Some(lash) = layers.get_mut(&name) {
        lash.image = upper;
    }
}

pub fn eyelash_split(layers: &mut Layers) {
    let tilt = socket_tilt(layers);
    let skin = skin(layers);
    for side in ["r", "l"] {
        split(layers, side, tilt, skin);
    }
}

#[cfg(test)]
mod tests {
    use super::stroke_ownership;
    use crate::grid::Mask;
    use crate::repair::drawn::{DARK, SKIN, layers, oval, paint};

    #[test]
    fn the_wing_goes_with_the_upper_lash_and_the_thin_line_with_the_lower() {
        let mask = Mask::from_fn(60, 120, |y, x| {
            let arch = (10..16).contains(&y) && (10..110).contains(&x);
            let wing = (10..40).contains(&y) && (104..110).contains(&x);
            arch || wing || (38..40).contains(&y) && (20..110).contains(&x)
        });
        let ink = mask.map(|&ink| f32::from(u8::from(ink)));
        let upper = mask.like(|(y, _)| y < 25);
        let owned = stroke_ownership(&ink, &upper, &upper.or(&upper.not()));
        assert!(owned[(12, 60)] && owned[(30, 107)] && owned[(39, 107)]);
        assert!(!owned[(38, 60)] && !owned[(39, 95)]);
    }

    #[test]
    fn only_skin_coloured_paint_becomes_a_lid() {
        let lash = |fill| {
            paint(40, 60, |y, x| {
                let ink = (12..16).contains(&y);
                (
                    if ink { DARK } else { fill },
                    y < 16 && (5..55).contains(&x),
                )
            })
        };
        for (fill, lid) in [(SKIN, true), ([216, 110, 90], false)] {
            let white = paint(40, 60, |y, x| {
                ([245, 245, 245], oval((y, x), (20.0, 30.0), (10.0, 25.0)))
            });
            let mut layers = layers([
                (
                    "face",
                    [0.0, 0.0, 100.0, 100.0],
                    paint(100, 100, |_, _| (SKIN, true)),
                ),
                ("eyewhite-l", [20.0, 20.0, 60.0, 40.0], white),
                ("eyelash-l", [20.0, 20.0, 60.0, 40.0], lash(fill)),
            ]);
            super::eyelash_split(&mut layers);
            assert_eq!(layers.has("eyelid-top-l"), lid, "{fill:?}");
        }
    }
}
