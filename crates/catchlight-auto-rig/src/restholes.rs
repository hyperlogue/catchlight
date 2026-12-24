use crate::grid::{Gray, Mask, Rgb8, Window};
use crate::ops::label::label;
use crate::ops::morph::{cross, dilate, disk, erode, open, propagate};
use crate::ops::pil::{self, Filter};
use crate::paint::page_colour;

const PAGE_LEVELS: f32 = 12.0;
const INSET: usize = 5;
const OPEN: usize = 2;
const CLEAR: f32 = 0.25;
/// Farther than filling a hole reaches past it, in texels.
const MARGIN: usize = 12;

#[derive(Debug, Clone)]
pub struct Hole {
    pub window: Window,
    /// Only the part of the canvas in `window`.
    pub mask: Mask,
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
pub fn find(drawn: &Mask, alpha: &Gray) -> Vec<Hole> {
    let open_ = drawn.zip(alpha, |&drawn, &alpha| drawn && alpha < CLEAR);
    let inner = erode(drawn, &disk(INSET), 1);
    let seed = open(&open_.and(&inner), &disk(OPEN), 1);
    let labels = label(&propagate(&seed, &open_, &cross()), false);
    let mut holes: Vec<Hole> = (1..)
        .zip(labels.windows())
        .map(|(found, bounds)| {
            let window = bounds.grown(MARGIN, drawn.shape());
            let mask = labels.map.crop(window).map(|&label| label == found);
            Hole { window, mask }
        })
        .collect();
    holes.sort_by_key(|hole| std::cmp::Reverse(hole.mask.count()));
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
        let holes = find(&drawn, &alpha);
        let seen: Vec<_> = holes.iter().map(|hole| hole.mask.count()).collect();
        assert_eq!(seen, [120, 64]);
        assert_eq!(ring(&holes[1].mask, 1).count(), 32);
    }
}
