use crate::grid::{Grid, Mask, Rgb8};
use crate::layers::Place;
use crate::ops::label::label;
use crate::ops::math::median_rgb;
use crate::ops::pil;

pub const PAGE_TOLERANCE: u8 = 12;

#[must_use]
pub fn figure_mask(drawing: &Rgb8) -> (Mask, Grid<f32>) {
    let (h, w) = drawing.shape();
    let rim: Vec<[f32; 3]> = drawing
        .cells()
        .filter(|&(y, x, _)| y == 0 || x == 0 || y + 1 == h || x + 1 == w)
        .map(|(_, _, pixel)| pixel.map(f32::from))
        .collect();
    let page = median_rgb(&rim);
    let distance = drawing.map(|pixel| {
        (0..3)
            .map(|c| (f32::from(pixel[c]) - page[c]).abs())
            .fold(0.0, f32::max)
    });
    let labels = label(&distance.map(|&d| d <= f32::from(PAGE_TOLERANCE)), true);
    let edge = Mask::from_fn(h, w, |y, x| y == 0 || x == 0 || y + 1 == h || x + 1 == w);
    (labels.mask_of(&labels.touched(&edge)).not(), distance)
}

#[must_use]
pub fn cut<P: pil::Pixel>(
    image: &Grid<P>,
    place: Place,
    window: Place,
    size: (usize, usize),
) -> Grid<P> {
    let sx = image.w() as f64 / place[2];
    let sy = image.h() as f64 / place[3];
    let [x, y, w, h] = window;
    let matrix = [
        sx * w / size.1 as f64,
        0.0,
        sx * (x - place[0]),
        0.0,
        sy * h / size.0 as f64,
        sy * (y - place[1]),
    ];
    pil::affine(image, matrix, size)
}
