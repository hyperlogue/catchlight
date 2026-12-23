//! Takes the arms and what they hold out of the body's drawing, and carries
//! on the paint beneath them.

use glam::dvec2;

use crate::grid::{Grid, Mask, Rgba8};
use crate::ops::color::luma;
use crate::ops::math::{percentile_f32, smoothstep};
use crate::ops::{filter, par, sample};
use crate::rig::layers::Layer;

/// How far paint goes on under a piece, in face heights, and the share of
/// that over which it fades.
const DEPTH: f64 = 0.25;
const FADE: f64 = 0.2;
/// The share of the way through to the far side of the piece above that it
/// may take, so that it never comes out there.
const THROUGH: f64 = 0.62;
/// What evens out the hidden outline, and how wide it is, in face heights.
const EVEN: f64 = 0.01;
const LINE: f64 = 0.0045;
/// An outline at least this bright against what it surrounds is none.
const FAINT: f32 = 0.8;
/// How far from a border its paint is free of the line along it, in texels.
const CLEAR: f64 = 2.5;
/// How far a piece reaches past its border, over paint that is the same.
const FEATHER: f64 = 1.5;
const SOLID: u8 = 254;

/// `layer` as one layer for each of `names`, back to front, the first of them
/// with all that belongs to none.
pub fn cut(layer: &Layer, pieces: &Grid<u8>, names: &[(u8, &str)], unit: f64) -> Vec<Layer> {
    let order = pieces.map(
        |&piece| match names.iter().position(|(name, _)| *name == piece) {
            Some(at) => at + 1,
            None => usize::from(piece > 0),
        },
    );
    let ranks: Vec<usize> = (1..=names.len()).collect();
    let ink = outline(layer, unit);
    let images = par::map(&ranks, |&rank| paint(layer, &order, rank, unit, ink));
    let cut = names.iter().zip(images).enumerate();
    cut.filter_map(|(i, (&(_, name), image))| {
        let whole = Layer {
            name: name.to_owned(),
            alpha: image.alpha_unit(),
            image,
            ..layer.clone()
        };
        if i == 0 {
            return Some(whole);
        }
        let window = whole.image.bounds_where(|pixel| pixel[3] > 0)?;
        let window = window.grown(2, whole.image.shape());
        let image = whole.image.crop(window);
        let corner = layer.to_canvas(dvec2(window.x0 as f64, window.y0 as f64));
        let size = dvec2(window.w() as f64, window.h() as f64) / layer.texels_per_unit();
        Some(Layer {
            place: [corner.x, corner.y, size.x, size.y],
            alpha: image.alpha_unit(),
            image,
            ..whole
        })
    })
    .collect()
}

/// How bright the line around the figure is against the paint inside it.
fn outline(layer: &Layer, unit: f64) -> f32 {
    let inside = sample::inset(&layer.alpha.map(|&alpha| alpha > 0.5));
    let band = |from: f64, to: f64| {
        let [from, to] = [from * unit, to * unit].map(|v| v.max(1.0));
        let paint = layer.image.data().iter().zip(inside.data());
        let band = paint.filter(|&(_, inside)| (from..to).contains(inside));
        let band: Vec<f32> = band
            .map(|(&[r, g, b, _], _)| luma([r, g, b].map(f32::from)))
            .collect();
        if band.is_empty() {
            1.0
        } else {
            percentile_f32(&band, 50.0).max(1.0)
        }
    };
    band(0.0025, 0.006) / band(0.015, 0.025)
}

/// The paint of the piece of that `rank`.
fn paint(layer: &Layer, order: &Grid<usize>, rank: usize, unit: f64, ink: f32) -> Rgba8 {
    let solid = |at| layer.image[at][3] >= SOLID;
    let own = order.map(|&other| other == rank);
    let mut image = layer.image.clone();
    let near = own.bounds().map(|own| {
        let reach = (DEPTH * unit).ceil() as usize + 2;
        own.grown(reach, order.shape())
    });
    let Some(window) = near else {
        return Rgba8::new(image.h(), image.w(), [0; 4]);
    };
    let (h, w) = (window.h(), window.w());
    let at = |y: usize, x: usize| (y + window.y0, x + window.x0);
    let over = Mask::from_fn(h, w, |y, x| order[at(y, x)] > rank);
    let own = own.crop(window);
    let away = sample::distance(&own.not());
    let clear = sample::distance(&over.not());
    let through = sample::inset(&own.or(&over));
    // The outline goes on where this is zero, texels inside it above.
    let within = away.zip(&through, |&away, &through| {
        THROUGH * (away + through) - away
    });
    let within = filter::gaussian(&within, EVEN * unit);
    let inside = |y: usize, x: usize| {
        let down = within[((y + 1).min(h - 1), x)] - within[(y.saturating_sub(1), x)];
        let across = within[(y, (x + 1).min(w - 1))] - within[(y, x.saturating_sub(1))];
        within[(y, x)] / (0.5 * down.hypot(across)).max(0.2)
    };
    let weight = Grid::from_fn(h, w, |y, x| {
        let here = (y, x);
        f32::from(u8::from(
            own[here] && clear[here] >= CLEAR && solid(at(y, x)),
        ))
    });
    let tone = sample::spread(&layer.image.crop(window).rgb(), &weight);

    for (pixel, &other) in image.data_mut().iter_mut().zip(order.data()) {
        if other != rank {
            pixel[3] = 0;
        }
    }
    let depth = DEPTH * unit;
    let hidden = Grid::par_from_fn(h, w, |y, x| {
        let (here, there) = ((y, x), at(y, x));
        let away = away[here];
        if !over[here] || !solid(there) || away >= depth || within[here] <= -1.0 {
            return None;
        }
        let within = inside(y, x);
        let line = (LINE * unit - within + 0.5).clamp(0.0, 1.0) as f32;
        let shade = if ink < FAINT {
            1.0 - line * (1.0 - ink)
        } else {
            1.0
        };
        let rgb = tone[here].map(|value| value * shade);
        let [r, g, b] = rgb.map(|value| value.round() as u8);
        let alpha = (within + 0.5).clamp(0.0, 1.0) * smoothstep((depth - away) / (FADE * depth));
        Some([r, g, b, (255.0 * alpha).round() as u8])
    });
    for (y, x, &away) in away.cells() {
        let (here, there) = ((y, x), at(y, x));
        if own[here] {
            continue;
        }
        if let Some(hidden) = hidden[here] {
            image[there] = hidden;
        } else if !over[here] && away < FEATHER && order[there] > 0 && solid(there) {
            let [r, g, b, _] = layer.image[there];
            image[there] = [r, g, b, (255.0 * (FEATHER - away)).min(255.0) as u8];
        }
    }
    image
}
