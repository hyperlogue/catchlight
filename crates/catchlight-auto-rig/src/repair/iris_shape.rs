use std::f64::consts::TAU;

use glam::DVec2;

use crate::grid::{Grid, Rgba8};
use crate::layers::{Layers, Part};
use crate::ops::filter::Edge;
use crate::ops::math::{interp_periodic, linspace, median};
use crate::ops::sample::{at, at_rgb};
use crate::paint::{POLAR_THETA, column_span, polar_fill};

const IRIS_ARC_DEG: f64 = 50.0;
const IRIS_RY_MIN: f64 = 1.0;
const IRIS_RY_MAX: f64 = 1.25;
const IRIS_FADE_IN: f64 = 0.8;
const IRIS_FADE_OUT: f64 = 0.9;

fn on_side(angle: f64) -> bool {
    angle.cos().abs() > IRIS_ARC_DEG.to_radians().cos()
}

fn fit_ry(points: &[DVec2], cx: f64, rx: f64) -> (f64, f64) {
    let count = points.len() as f64;
    let middle = median(&points.iter().map(|p| p.y).collect::<Vec<_>>());
    let arc: Vec<(f64, f64)> = points
        .iter()
        .map(|p| {
            let u = ((p.x - cx) / rx).powi(2);
            let s = (1.0 - u).clamp(0.0, 1.0).sqrt();
            (p.y, if p.y > middle { s } else { -s })
        })
        .collect();
    let mut best = (f64::INFINITY, 0.0, 0.0);
    for ry in linspace(0.7 * rx, 1.6 * rx, 181) {
        let cy = arc.iter().map(|(y, s)| y - ry * s).sum::<f64>() / count;
        let error = arc.iter().map(|(y, s)| (y - (cy + ry * s)).powi(2));
        let error = error.sum::<f64>() / count;
        if error < best.0 {
            best = (error, cy, ry);
        }
    }
    (best.1, best.2)
}

fn rounded(iris: &mut Part) {
    let inner = iris.image.map(|pixel| pixel[3] > 128);
    let Some(window) = inner.bounds() else {
        return;
    };
    let points = inner.points();
    let middle = points.iter().map(|&(y, _)| y).sum::<usize>() as f64 / points.len() as f64 + 0.5;
    let mut cx = (window.x0 + window.x1) as f64 / 2.0;
    let rx = window.w() as f64 / 2.0;
    let mut arc = Vec::new();
    for (x, span) in column_span(&inner).into_iter().enumerate() {
        let x = x as f64 + 0.5;
        for y in span.into_iter().flat_map(|(first, last)| [first, last + 1]) {
            let y = y as f64;
            if on_side((y - middle).atan2(x - cx)) && ((x - cx) / rx).powi(2) < 0.98 {
                arc.push(DVec2::new(x, y));
            }
        }
    }
    if arc.len() < 4 {
        return;
    }
    let (mut cy, ry) = fit_ry(&arc, cx, rx);
    let ry = ry
        .clamp(IRIS_RY_MIN * rx, IRIS_RY_MAX * rx)
        .max(cy - window.y0 as f64)
        .max(window.y1 as f64 - cy);

    let (th, tw) = iris.image.shape();
    let pad = |by: f64| by.ceil().max(0.0) as usize;
    let (top, left) = (pad(2.0 - (cy - ry)), pad(2.0 - (cx - rx)));
    let bottom = pad(cy + ry + 2.0 - th as f64);
    let right = pad(cx + rx + 2.0 - tw as f64);
    if top + bottom + left + right > 0 {
        let (dx, dy) = iris.texels_per_unit();
        iris.image = iris.image.pad(top, bottom, left, right, [0; 4]);
        iris.place = [
            iris.place[0] - left as f64 / dx,
            iris.place[1] - top as f64 / dy,
            iris.image.w() as f64 / dx,
            iris.image.h() as f64 / dy,
        ];
        cx += left as f64;
        cy += top as f64;
    }
    let (th, tw) = iris.image.shape();
    let inner = iris.image.map(|pixel| pixel[3] > 128);
    let rgb = iris.image.rgb();

    let polar = Grid::from_fn(th, tw, |y, x| {
        let offset = DVec2::new((x as f64 + 0.5 - cx) / rx, (y as f64 + 0.5 - cy) / ry);
        (offset.length(), offset.y.atan2(offset.x))
    });
    let shape = inner.to_gray();
    let march = linspace(0.0, 1.4, 141);
    let theta: Vec<f64> = (0..POLAR_THETA)
        .map(|i| i as f64 * (TAU / POLAR_THETA as f64))
        .collect();
    let reach: Vec<f64> = theta
        .iter()
        .map(|theta| {
            let inside = |&out: &f64| {
                let y = cy + out * ry * theta.sin() - 0.5;
                let x = cx + out * rx * theta.cos() - 0.5;
                at(&shape, y, x, Edge::Constant) as f32 > 0.5
            };
            march.iter().copied().rev().find(inside).unwrap_or(1.0)
        })
        .collect();
    let angles: Vec<f64> = polar.data().iter().map(|&(_, angle)| angle).collect();
    let reach = interp_periodic(&angles, &theta, &reach, TAU);

    let trusted = inner.zip(&polar, |&inner, &(_, angle)| inner && on_side(angle));
    let ring = polar_fill(&rgb, &trusted, (cx, cy), rx, ry);
    iris.image = Rgba8::from_fn(th, tw, |y, x| {
        let cell = (y, x);
        let (rho, angle) = polar[cell];
        let edge = ((1.0 - rho) * rx.min(ry) / 1.5).clamp(0.0, 1.0);
        let colour = if trusted[cell] {
            rgb[cell].map(f64::from)
        } else {
            let rho_source = rho * reach[y * tw + x];
            let sy = cy + rho_source * ry * angle.sin() - 0.5;
            let sx = cx + rho_source * rx * angle.cos() - 0.5;
            let stretched = at_rgb(&rgb, sy, sx, Edge::Nearest).map(|v| f64::from(v as f32));
            let blend = ((rho - IRIS_FADE_IN) / (IRIS_FADE_OUT - IRIS_FADE_IN)).clamp(0.0, 1.0);
            std::array::from_fn(|c| stretched[c] * (1.0 - blend) + f64::from(ring[cell][c]) * blend)
        };
        let [r, g, b] = colour.map(|v| v.clamp(0.0, 255.0) as u8);
        [r, g, b, (edge * 255.0) as u8]
    });
}

pub fn iris_shape(layers: &mut Layers) {
    for side in ["r", "l"] {
        if let Some(iris) = layers.get_mut(&format!("irides-{side}")) {
            rounded(iris);
        }
    }
}
