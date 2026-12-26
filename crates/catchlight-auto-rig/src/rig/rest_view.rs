//! What the layers of a figure make at rest, beside the drawing they were cut
//! from.

use glam::{DVec2, dvec2};

use super::jaw_shadow::CHEST;
use super::layers::{
    FACE_LINE, FACE_OUT, HEADBACK, HairPiece, Layer, Stack, opacity, rest_blush, span,
};
use crate::grid::{Grid, Rgb, Rgb8, Window};
use crate::layers::{Blend, Place};
use crate::ops::color::linear_u8;
use crate::ops::par;

/// What hair can lie over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Under {
    Face,
    Ears,
    Body,
}

/// What shows at a pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Top {
    Bare(Under),
    /// What lies on the face, such as an eye.
    Mark,
    /// Hair of the layer with this rank.
    Hair(usize),
    Other,
}

impl Top {
    /// What shows where `layer` covers a pixel, unless it only tints it.
    pub fn of(layer: &Layer) -> Option<Self> {
        let tag = layer.tag.as_str();
        let any = |starts: &[&str]| starts.iter().any(|start| tag.starts_with(start));
        if layer.opacity == 0.0 || layer.blend != Blend::Normal || any(&["blush", FACE_OUT]) {
            return None;
        }
        Some(if HairPiece::of(layer).is_some() {
            Self::Hair(layer.rank)
        } else if tag == "face" || any(&[FACE_LINE]) {
            Self::Bare(Under::Face)
        } else if any(&["ears"]) {
            Self::Bare(Under::Ears)
        } else if any(&["eye", "irides", "nose", "mouth"]) {
            Self::Mark
        } else if any(&["ear", "head", HEADBACK]) || tag.contains("hair") {
            Self::Other
        } else {
            Self::Bare(Under::Body)
        })
    }
}

/// A part of the canvas, with a cell for each pixel.
pub struct RestView {
    pub window: Window,
    /// Both in linear light, the layers' over white.
    pub drawn: Rgb,
    pub laid: Rgb,
    pub top: Grid<Top>,
}

impl RestView {
    pub fn of(stack: &Stack, picture: &Rgb8, window: Window) -> Self {
        let (h, w) = (window.h(), window.w());
        let place = [window.x0, window.y0, w, h].map(|v| v as f64);
        let mut laid = Rgb::new(h, w, [1.0; 3]);
        let mut top = Grid::new(h, w, Top::Other);
        let paint = par::map(&stack.layers, |layer| light(stack, layer, place, (h, w)));
        for (layer, paint) in stack.layers.iter().zip(paint) {
            let Some((at, paint)) = paint else { continue };
            let covered = Top::of(layer);
            for (y, x, &[r, g, b, alpha]) in paint.cells() {
                let cell = at.at((y, x));
                for (under, paint) in laid[cell].iter_mut().zip([r, g, b]) {
                    *under = layer.blend.over(paint, alpha, *under);
                }
                if let Some(covered) = covered.filter(|_| alpha > 0.5) {
                    top[cell] = covered;
                }
            }
        }
        let drawn = picture.crop(window);
        Self {
            window,
            drawn: drawn.map(|pixel| pixel.map(|v| linear_u8(v) as f32)),
            laid,
            top,
        }
    }

    /// The part of it in `window`, which counts its own cells.
    pub fn crop(&self, window: Window) -> Self {
        let from = self.window;
        Self {
            window: Window {
                y0: from.y0 + window.y0,
                y1: from.y0 + window.y1,
                x0: from.x0 + window.x0,
                x1: from.x0 + window.x1,
            },
            drawn: self.drawn.crop(window),
            laid: self.laid.crop(window),
            top: self.top.crop(window),
        }
    }
}

/// The light of `layer` with every slider at rest, where its masks let it show.
fn light(
    stack: &Stack,
    layer: &Layer,
    to: Place,
    shape: (usize, usize),
) -> Option<(Window, Grid<[f32; 4]>)> {
    let shown = match layer.tag.as_str() {
        CHEST => 0.0,
        tag if tag.starts_with("blush") => layer.opacity * rest_blush(tag, &layer.image),
        _ => layer.opacity,
    };
    if shown == 0.0 {
        return None;
    }
    let (at, paint) = layer.light(to, shape)?;
    let mut paint = paint.map(|paint| paint.map(|v| v * shown as f32));
    if !layer.masks.is_empty() {
        let masks = layer.masks.iter().filter_map(|mask| stack.piece(mask));
        let corner = dvec2(to[0] + at.x0 as f64, to[1] + at.y0 as f64);
        let shape = paint.shape();
        let clip = opacity(masks, span(corner, DVec2::ONE, shape), shape);
        paint.fill_where(&clip.map(|&clip| clip <= 0.5), [0.0; 4]);
    }
    Some((at, paint))
}
