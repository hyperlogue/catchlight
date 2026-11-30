use crate::figure::cut;
use crate::grid::{Grid, Rgba8};
use crate::layers::Place;
use crate::ops::cv::{self, Border};

#[must_use]
pub fn throw_distance(face: Option<Place>, height: f64) -> f64 {
    face.map_or(0.005 * height, |[_, _, _, h]| 0.035 * h)
        .max(1.0)
}

fn bounds([x, y, w, h]: Place, margin: f64) -> Place {
    let (x0, y0) = ((x - margin).floor(), (y - margin).floor());
    let (x1, y1) = ((x + w + margin).ceil(), (y + h + margin).ceil());
    [x0, y0, x1 - x0, y1 - y0]
}

fn sample(alpha: &Grid<u8>, from: Place, to: Place) -> Grid<f32> {
    let size = (to[3] as usize, to[2] as usize);
    cut(alpha, from, to, size).map(|&v| f32::from(v) / 255.0)
}

#[must_use]
pub fn texture(
    alpha: &Grid<u8>,
    place: Place,
    length: f64,
    masks: &[(Grid<u8>, Place)],
) -> (Rgba8, Place) {
    if masks.is_empty() {
        return cast(alpha, place, length);
    }
    let grid = bounds(place, 0.0);
    let mut clip = Grid::new(grid[3] as usize, grid[2] as usize, 0.0_f32);
    for (stencil, stencil_place) in masks {
        clip.zip_apply(&sample(stencil, *stencil_place, grid), |clip, &v| {
            *clip = clip.max(v);
        });
    }
    let clipped = sample(alpha, place, grid).zip(&clip, |&alpha, &clip| {
        (255.0 * alpha * clip).round_ties_even() as u8
    });
    cast(&clipped, grid, length)
}

fn cast(alpha: &Grid<u8>, [x, y, w, h]: Place, length: f64) -> (Rgba8, Place) {
    let soften = (0.22 * length).max(0.45);
    let dropped = [x, y + length, w, h];
    let grid = bounds(dropped, 3.0 * soften);
    let blurred = cv::gaussian_blur(&sample(alpha, dropped, grid), soften, Border::Zero);
    let shade = |&v: &f32| {
        [
            84,
            65,
            77,
            (v * (0.20 * 255.0) as f32).round_ties_even() as u8,
        ]
    };
    (blurred.map(shade), grid)
}
