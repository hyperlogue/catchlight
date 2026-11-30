use crate::figure::figure_mask;
use crate::grid::{Grid, Mask, Rgb8};
use crate::layers::{Layers, Part};
use crate::ops::filter::Edge;
use crate::ops::morph::{cross, erode};
use crate::ops::sample::{at, at_rgb, distance, inset, nearest};
use crate::paint::page_colour;

struct Outline<'a> {
    source: &'a Rgb8,
    page: [f32; 3],
    inside: Grid<f64>,
    away: Grid<f64>,
    ink: Grid<(usize, usize)>,
}

pub fn hair_edge_unmatte(layers: &mut Layers) {
    let Some(source) = layers.source.take() else {
        return;
    };
    if let Some(outline) = Outline::new(&source) {
        for name in ["front hair", "back hair"] {
            if let Some(part) = layers.get_mut(name) {
                outline.unmatte(part);
            }
        }
    }
    layers.source = Some(source);
}

fn index(at: f64, size: usize) -> usize {
    (at.round_ties_even().max(0.0) as usize).min(size - 1)
}

fn widest(values: [f32; 3]) -> f32 {
    values.into_iter().fold(0.0, |most, v| most.max(v.abs()))
}

impl<'a> Outline<'a> {
    fn new(source: &'a Rgb8) -> Option<Self> {
        let page = page_colour(source);
        let light = |[r, g, b]: [f32; 3]| r * 0.2126 + g * 0.7152 + b * 0.0722;
        let figure = figure_mask(source).0;
        let inside = distance(&figure);
        let dark: Mask = source.map(|pixel| light(page) - light(pixel.map(f32::from)) > 110.0);
        let mut ink = erode(&dark, &cross(), 1).and(&figure);
        ink.zip_apply(&inside, |ink, &inside| *ink &= inside <= 5.0);
        if !ink.any() {
            return None;
        }
        let (away, ink) = nearest(&ink.not());
        Some(Self {
            source,
            page,
            inside,
            away,
            ink,
        })
    }

    fn unmatte(&self, part: &mut Part) {
        let before = part.image.clone();
        let (h, w) = before.shape();
        let (dx, dy) = part.texels_per_unit();
        let edge = inset(&before.map(|pixel| pixel[3] > 32));
        for (row, column, &[r, g, b, alpha]) in before.cells() {
            if alpha == 0 || edge[(row, column)] >= 4.0 * dx.min(dy) {
                continue;
            }
            let (y, x) = (part.texel_y(row) - 0.5, part.texel_x(column) - 0.5);
            let away = at(&self.away, y, x, Edge::Nearest) as f32;
            let depth = at(&self.inside, y, x, Edge::Nearest) as f32;
            if away > 4.5 || depth > 3.0 {
                continue;
            }
            let ink = self.ink[(index(y, self.ink.h()), index(x, self.ink.w()))];
            let stroke = self.source[ink].map(f32::from);
            let anchor_y = (ink.0 as f64 + 0.5 - part.place[1]) * dy - 0.5;
            let anchor_x = (ink.1 as f64 + 0.5 - part.place[0]) * dx - 0.5;
            let anchor = before[(index(anchor_y, h), index(anchor_x, w))].map(f32::from);
            let paint = [r, g, b].map(f32::from);
            let drawn = at_rgb(self.source, y, x, Edge::Nearest).map(|v| v as f32);
            let direction: [f32; 3] = std::array::from_fn(|c| self.page[c] - stroke[c]);
            let length: f32 = direction.iter().map(|v| v * v).sum();
            let paper_share = |colour: [f32; 3]| {
                let along: f32 = (0..3).map(|c| (colour[c] - stroke[c]) * direction[c]).sum();
                (along / length).clamp(0.0, 1.0)
            };
            let error = |colour: [f32; 3], share: f32| {
                widest(std::array::from_fn(|c| {
                    colour[c] - stroke[c] - share * direction[c]
                }))
            };
            let (spill, paper) = (paper_share(paint), paper_share(drawn));
            let error = error(paint, spill).max(error(drawn, paper));
            let strange = widest(std::array::from_fn(|c| anchor[c] - stroke[c]));
            if anchor[3] < 192.0 {
                continue;
            }
            let weight = ((24.0 - error) / 12.0).clamp(0.0, 1.0)
                * ((spill - 0.04) / 0.12).clamp(0.0, 1.0)
                * ((75.0 - strange) / 35.0).clamp(0.0, 1.0)
                * (self.inside[ink] as f32 - depth + 0.5).clamp(0.0, 1.0)
                * (4.5 - away).clamp(0.0, 1.0);
            let alpha = f32::from(alpha);
            let target = [
                stroke[0],
                stroke[1],
                stroke[2],
                alpha.min(255.0 * (1.0 - paper)),
            ];
            for (value, target) in part.image[(row, column)].iter_mut().zip(target) {
                let held = f32::from(*value);
                *value = (held + (target - held) * weight).round_ties_even() as u8;
            }
        }
    }
}
