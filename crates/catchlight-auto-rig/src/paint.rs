pub mod contact;

use std::f64::consts::TAU;

use crate::grid::{Grid, Mask, Rgb, Rgb8, Rgba8};
use crate::ops::filter::Edge;
use crate::ops::math::{interp_periodic, median_rgb};
use crate::ops::resample::gaussian;
use crate::ops::sample;

const POLAR_RHO: usize = 256;
pub const POLAR_THETA: usize = 720;
const CORNER_BAND: f64 = 0.1;

#[must_use]
pub fn nc_fill(rgb: &Rgb, valid: &Mask, sigma: f64) -> Rgb {
    let mut out = Rgb::new(rgb.h(), rgb.w(), [0.0; 3]);
    let seeds = rgb.select(valid);
    if seeds.is_empty() {
        return out;
    }
    let mut seen = rgb.clone();
    seen.fill_where(&valid.not(), [0.0; 3]);
    let weight = valid.to_gray();
    let mut left = weight.map(|_| 1.0_f32);
    let mut sigma = sigma;
    while left.data().iter().any(|&v| v != 0.0) {
        let colour = gaussian(&seen, sigma);
        let density = gaussian(&weight, sigma);
        for (((out, left), colour), &density) in out
            .data_mut()
            .iter_mut()
            .zip(left.data_mut())
            .zip(colour.data())
            .zip(density.data())
        {
            let reach = ((density - 1e-4) / (1e-3 - 1e-4)).clamp(0.0, 1.0);
            let gain = *left * reach;
            for c in 0..3 {
                out[c] += gain * colour[c] / density.max(1e-6);
            }
            *left *= 1.0 - reach;
        }
        if sigma >= rgb.h().max(rgb.w()) as f64 {
            break;
        }
        sigma *= 2.0;
    }
    let count = seeds.len() as f64;
    let mean = [0, 1, 2].map(|c| {
        let sum: f64 = seeds.iter().map(|seed| f64::from(seed[c])).sum();
        (sum / count) as f32
    });
    out.zip_apply(&left, |out, &left| {
        for c in 0..3 {
            out[c] += left * mean[c];
        }
    });
    out
}

#[must_use]
pub fn polar_fill(rgb: &Rgb, valid: &Mask, (cx, cy): (f64, f64), rx: f64, ry: f64) -> Rgb {
    let weight = valid.to_gray();
    let at = |rho: usize, theta: usize| {
        let radius = (rho as f64 + 0.5) / POLAR_RHO as f64;
        let angle = theta as f64 * (TAU / POLAR_THETA as f64);
        (
            cy + radius * ry * angle.sin() - 0.5,
            cx + radius * rx * angle.cos() - 0.5,
        )
    };
    let ok = Mask::from_fn(POLAR_RHO, POLAR_THETA, |rho, theta| {
        let (y, x) = at(rho, theta);
        sample::at(&weight, y, x, Edge::Constant) as f32 > 0.5
    });
    let rows: Vec<usize> = (0..POLAR_RHO)
        .filter(|&rho| ok.row(rho).contains(&true))
        .collect();
    if rows.is_empty() {
        return rgb.clone();
    }
    let polar = Rgb::from_fn(POLAR_RHO, POLAR_THETA, |rho, theta| {
        let (y, x) = at(rho, theta);
        sample::at_rgb(rgb, y, x, Edge::Nearest).map(|v| v as f32)
    });
    let angles: Vec<f64> = (0..POLAR_THETA).map(|theta| theta as f64).collect();
    let mut wrapped = Rgb::new(POLAR_RHO, POLAR_THETA + 2, [0.0; 3]);
    for rho in 0..POLAR_RHO {
        let nearest = rows.iter().copied().min_by_key(|row| row.abs_diff(rho));
        let Some(source) = nearest else { continue };
        let known: Vec<usize> = (0..POLAR_THETA).filter(|&t| ok[(source, t)]).collect();
        let xs: Vec<f64> = known.iter().map(|&t| t as f64).collect();
        let row = wrapped.row_mut(rho);
        for c in 0..3 {
            let ys: Vec<f64> = known
                .iter()
                .map(|&t| f64::from(polar[(source, t)][c]))
                .collect();
            let filled = interp_periodic(&angles, &xs, &ys, POLAR_THETA as f64);
            for (theta, value) in filled.into_iter().enumerate() {
                row[theta + 1][c] = value as f32;
            }
        }
        row[0] = row[POLAR_THETA];
        row[POLAR_THETA + 1] = row[1];
    }
    rgb.like(|(y, x)| {
        if valid[(y, x)] {
            return rgb[(y, x)];
        }
        let dx = (x as f64 + 0.5 - cx) / rx;
        let dy = (y as f64 + 0.5 - cy) / ry;
        let rho = (dx * dx + dy * dy).sqrt() * POLAR_RHO as f64 - 0.5;
        let theta = dy.atan2(dx).rem_euclid(TAU) / TAU * POLAR_THETA as f64 + 1.0;
        sample::at_rgb(&wrapped, rho, theta, Edge::Nearest).map(|v| v as f32)
    })
}

/// Colours times their alpha.
#[must_use]
pub fn premultiplied(image: &Rgba8) -> Grid<[f64; 4]> {
    image.map(|pixel| {
        let [r, g, b, a] = pixel.map(|v| f64::from(v) / 255.0);
        [r * a, g * a, b * a, a]
    })
}

#[must_use]
pub fn column_span(mask: &Mask) -> Vec<Option<(usize, usize)>> {
    let mut out: Vec<Option<(usize, usize)>> = vec![None; mask.w()];
    for (y, x, &set) in mask.cells() {
        if set {
            out[x] = Some((out[x].map_or(y, |span| span.0), y));
        }
    }
    out
}

#[must_use]
pub fn corner_line(aperture: &Mask) -> Option<Vec<f64>> {
    let window = aperture.bounds()?;
    let band = (CORNER_BAND * window.w() as f64).round_ties_even().max(1.0) as usize;
    let end = |start: usize, stop: usize| {
        let (mut sum_x, mut sum_y, mut count) = (0.0, 0.0, 0.0);
        for y in window.y0..window.y1 {
            for x in start..stop {
                if aperture[(y, x)] {
                    sum_x += (x - start) as f64;
                    sum_y += y as f64;
                    count += 1.0;
                }
            }
        }
        (start as f64 + sum_x / count, sum_y / count)
    };
    let (x0, y0) = end(window.x0, window.x0 + band);
    let (x1, y1) = end(window.x1 - band, window.x1);
    let slope = if x1 == x0 { 0.0 } else { (y1 - y0) / (x1 - x0) };
    Some(
        (0..aperture.w())
            .map(|x| y0 + (x as f64 - x0) * slope)
            .collect(),
    )
}

#[must_use]
pub fn page_colour(source: &Rgb8) -> [f32; 3] {
    let (h, w) = source.shape();
    let mut border = source.row(0).to_vec();
    border.extend_from_slice(source.row(h - 1));
    border.extend(source.column(0));
    border.extend(source.column(w - 1));
    let border: Vec<[f32; 3]> = border.iter().map(|p| p.map(f32::from)).collect();
    median_rgb(&border)
}
