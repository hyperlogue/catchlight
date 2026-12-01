use crate::grid::{Gray, Mask, Rgb8, Window};
use crate::ops::label::label;
use crate::ops::morph::{cross, dilate, disk, erode, open, propagate};
use crate::ops::pil::{self, Filter};
use crate::paint::page_colour;

const PAGE_LEVELS: f32 = 12.0;
const INSET_PX: f64 = 5.0;
const OPEN_PX: f64 = 2.0;
const CLEAR: f32 = 0.25;
/// Farther than filling a hole reaches past it, in texels.
const MARGIN: usize = 12;

#[derive(Debug, Clone)]
pub struct Hole {
    pub window: Window,
    /// Only the part of the canvas in `window`.
    pub mask: Mask,
    pub area: f64,
    pub centre: (f64, f64),
}

#[must_use]
pub fn drawn(source: &Rgb8, shape: (usize, usize)) -> Mask {
    let page = page_colour(source);
    let off = source.map(|pixel| {
        let drawn = (0..3).any(|c| (f32::from(pixel[c]) - page[c]).abs() > PAGE_LEVELS);
        f32::from(u8::from(drawn))
    });
    pil::resize(&off, shape, Filter::Box).map(|&share| share > 0.5)
}

#[must_use]
pub fn find(drawn: &Mask, alpha: &Gray, px_per_canvas: f64) -> Vec<Hole> {
    let texels = |px: f64| (px * px_per_canvas).round_ties_even() as usize;
    let open_ = drawn.zip(alpha, |&drawn, &alpha| drawn && alpha < CLEAR);
    let inner = erode(drawn, &disk(texels(INSET_PX)), 1);
    let seed = open(&open_.and(&inner), &disk(texels(OPEN_PX).max(1)), 1);
    let labels = label(&propagate(&seed, &open_, &cross()), false);
    let mut holes: Vec<Hole> = (1..)
        .zip(labels.windows())
        .map(|(found, bounds)| {
            let window = bounds.grown(MARGIN, drawn.shape());
            let mask: Mask = labels.map.crop(window).map(|&label| label == found);
            let points = mask.points();
            let count = points.len() as f64;
            let mean = |total: usize| (total as f64 / count + 0.5) / px_per_canvas;
            Hole {
                area: count / px_per_canvas.powi(2),
                centre: (
                    mean(points.iter().map(|at| window.x0 + at.1).sum()),
                    mean(points.iter().map(|at| window.y0 + at.0).sum()),
                ),
                window,
                mask,
            }
        })
        .collect();
    holes.sort_by(|a, b| b.area.total_cmp(&a.area));
    holes
}

#[must_use]
pub fn ring(mask: &Mask, px: usize) -> Mask {
    dilate(mask, &disk(px), 1).and_not(mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Grid;

    #[test]
    fn holes_are_found_inside_the_drawing() {
        let ink = |y: usize, x: usize| (4..56).contains(&y) && (4..76).contains(&x);
        let source = Grid::from_fn(60, 80, |y, x| if ink(y, x) { [40; 3] } else { [255; 3] });
        let alpha = Grid::from_fn(60, 80, |y, x| {
            let small = (20..28).contains(&y) && (20..28).contains(&x);
            let large = (30..42).contains(&y) && (50..60).contains(&x);
            let edge = (4..7).contains(&y);
            f32::from(u8::from(!(small || large || edge)))
        });
        let drawn = drawn(&source, source.shape());
        assert_eq!(drawn.count(), 52 * 72);
        let holes = find(&drawn, &alpha, 1.0);
        let seen: Vec<_> = holes.iter().map(|hole| (hole.area, hole.centre)).collect();
        assert_eq!(seen, [(120.0, (55.0, 36.0)), (64.0, (24.0, 24.0))]);
        assert_eq!(ring(&holes[1].mask, 1).count(), 32);
    }
}
