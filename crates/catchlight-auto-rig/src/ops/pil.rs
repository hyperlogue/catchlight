use crate::error::Result;
use crate::grid::{Grid, Rgb8, Rgba8};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageReader};
use std::f64::consts::PI;
use std::io::Cursor;

const WEIGHT_BITS: u32 = 22;

pub trait Pixel: Copy {
    const BLANK: Self;
    const START: Self::Sum;
    type Sum: Copy;
    type Weight: Copy;

    fn weight(value: f64) -> Self::Weight;

    #[must_use]
    fn add(self, sum: Self::Sum, weight: Self::Weight) -> Self::Sum;

    fn finish(sum: Self::Sum) -> Self;

    fn blend(corners: [Self; 4], x: f64, y: f64) -> Self;

    #[must_use]
    fn premultiply(self) -> Self {
        self
    }

    #[must_use]
    fn unmultiply(self) -> Self {
        self
    }
}

impl Pixel for f32 {
    const BLANK: Self = 0.0;
    const START: f64 = 0.0;
    type Sum = f64;
    type Weight = f64;

    fn weight(value: f64) -> f64 {
        value
    }

    fn add(self, sum: f64, weight: f64) -> f64 {
        sum + f64::from(self) * weight
    }

    fn finish(sum: f64) -> Self {
        sum as Self
    }

    fn blend([a, b, c, d]: [Self; 4], x: f64, y: f64) -> Self {
        let row = |a: Self, b: Self| f64::from(a) + f64::from(b - a) * x;
        mix(row(a, b), row(c, d), y) as Self
    }
}

impl Pixel for u8 {
    const BLANK: Self = 0;
    const START: i32 = 1 << (WEIGHT_BITS - 1);
    type Sum = i32;
    type Weight = i32;

    fn weight(value: f64) -> i32 {
        (value * f64::from(1 << WEIGHT_BITS)).round() as i32
    }

    fn add(self, sum: i32, weight: i32) -> i32 {
        sum + i32::from(self) * weight
    }

    fn finish(sum: i32) -> Self {
        (sum >> WEIGHT_BITS).clamp(0, 255) as Self
    }

    fn blend(corners: [Self; 4], x: f64, y: f64) -> Self {
        let [a, b, c, d] = corners.map(f64::from);
        mix(mix(a, b, x), mix(c, d, x), y) as Self
    }
}

impl<const N: usize> Pixel for [u8; N] {
    const BLANK: Self = [0; N];
    const START: [i32; N] = [u8::START; N];
    type Sum = [i32; N];
    type Weight = i32;

    fn weight(value: f64) -> i32 {
        u8::weight(value)
    }

    fn add(self, mut sum: [i32; N], weight: i32) -> [i32; N] {
        for (total, value) in sum.iter_mut().zip(self) {
            *total = value.add(*total, weight);
        }
        sum
    }

    fn finish(sum: [i32; N]) -> Self {
        sum.map(u8::finish)
    }

    fn blend(corners: [Self; 4], x: f64, y: f64) -> Self {
        std::array::from_fn(|c| u8::blend(corners.map(|p| p[c]), x, y))
    }

    fn premultiply(mut self) -> Self {
        if N == 4 {
            let alpha = u32::from(self[3]);
            for value in &mut self[..3] {
                *value = div_255(u32::from(*value) * alpha + 128) as u8;
            }
        }
        self
    }

    fn unmultiply(mut self) -> Self {
        if N == 4 && self[3] != 0 {
            let alpha = u32::from(self[3]);
            for value in &mut self[..3] {
                *value = (255 * u32::from(*value) / alpha).min(255) as u8;
            }
        }
        self
    }
}

const fn div_255(value: u32) -> u32 {
    (value + (value >> 8)) >> 8
}

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    Box,
    Bilinear,
    Bicubic,
    Lanczos,
}

impl Filter {
    const fn support(self) -> f64 {
        match self {
            Self::Box => 0.5,
            Self::Bilinear => 1.0,
            Self::Bicubic => 2.0,
            Self::Lanczos => 3.0,
        }
    }

    fn at(self, x: f64) -> f64 {
        let d = x.abs();
        let sinc = |x: f64| {
            if x == 0.0 {
                1.0
            } else {
                (x * PI).sin() / (x * PI)
            }
        };
        match self {
            Self::Box if x > -0.5 && x <= 0.5 => 1.0,
            Self::Bilinear if d < 1.0 => 1.0 - d,
            Self::Bicubic if d < 1.0 => (1.5 * d - 2.5) * d * d + 1.0,
            Self::Bicubic if d < 2.0 => ((-0.5 * d + 2.5) * d - 4.0) * d + 2.0,
            Self::Lanczos if (-3.0..3.0).contains(&x) => sinc(x) * sinc(x / 3.0),
            _ => 0.0,
        }
    }
}

fn taps<P: Pixel>(from: usize, to: usize, filter: Filter) -> Vec<(usize, Vec<P::Weight>)> {
    let scale = from as f64 / to as f64;
    let stretch = scale.max(1.0);
    let support = filter.support() * stretch;
    let shrink = 1.0 / stretch;
    (0..to)
        .map(|i| {
            let centre = (i as f64 + 0.5) * scale;
            let first = (centre - support + 0.5).max(0.0) as usize;
            let last = ((centre + support + 0.5) as usize).min(from);
            let weights: Vec<f64> = (first..last)
                .map(|x| filter.at((x as f64 - centre + 0.5) * shrink))
                .collect();
            let total: f64 = weights.iter().sum();
            let by = if total == 0.0 { 1.0 } else { 1.0 / total };
            let weights = weights.iter().map(|w| P::weight(w * by)).collect();
            (first, weights)
        })
        .collect()
}

fn resize_rows<P: Pixel>(image: &Grid<P>, w: usize, filter: Filter) -> Grid<P> {
    let taps = taps::<P>(image.w(), w, filter);
    let mut out = Grid::new(image.h(), w, P::BLANK);
    for y in 0..image.h() {
        let row = image.row(y);
        for (value, (first, weights)) in out.row_mut(y).iter_mut().zip(&taps) {
            let pixels = row[*first..].iter().zip(weights);
            *value = P::finish(pixels.fold(P::START, |sum, (p, &k)| p.add(sum, k)));
        }
    }
    out
}

fn resize_columns<P: Pixel>(image: &Grid<P>, h: usize, filter: Filter) -> Grid<P> {
    let mut out = Grid::new(h, image.w(), P::BLANK);
    let mut sums = vec![P::START; image.w()];
    for (y, (first, weights)) in taps::<P>(image.h(), h, filter).iter().enumerate() {
        sums.fill(P::START);
        for (row, &weight) in (*first..).zip(weights) {
            for (sum, p) in sums.iter_mut().zip(image.row(row)) {
                *sum = p.add(*sum, weight);
            }
        }
        for (value, &sum) in out.row_mut(y).iter_mut().zip(&sums) {
            *value = P::finish(sum);
        }
    }
    out
}

#[must_use]
pub fn resize<P: Pixel>(image: &Grid<P>, (h, w): (usize, usize), filter: Filter) -> Grid<P> {
    if image.is_empty() || image.shape() == (h, w) {
        return image.clone();
    }
    // Pillow 13 picks the order of the two passes, and each one rounds, by this rule.
    let columns_first = h < image.h() && image.h() + 2 * w > h + 2 * image.w();
    let mut out = image.map(|p| p.premultiply());
    for columns in [columns_first, !columns_first] {
        if columns && h != image.h() {
            out = resize_columns(&out, h, filter);
        } else if !columns && w != image.w() {
            out = resize_rows(&out, w, filter);
        }
    }
    out.map(|p| p.unmultiply())
}

#[must_use]
pub fn affine<P: Pixel>(image: &Grid<P>, matrix: [f64; 6], (h, w): (usize, usize)) -> Grid<P> {
    let source = image.map(|p| p.premultiply());
    let (rows, cols) = image.shape();
    let [a, b, c, d, e, f] = matrix;
    Grid::from_fn(h, w, |y, x| {
        let (x, y) = (x as f64 + 0.5, y as f64 + 0.5);
        let (u, v) = (a * x + b * y + c, d * x + e * y + f);
        if !(u >= 0.0 && v >= 0.0 && u < cols as f64 && v < rows as f64) {
            return P::BLANK;
        }
        let (u, v) = (u - 0.5, v - 0.5);
        let (left, top) = (u.floor(), v.floor());
        let (x0, x1) = (
            left.max(0.0) as usize,
            ((left + 1.0) as usize).min(cols - 1),
        );
        let (y0, y1) = (top.max(0.0) as usize, ((top + 1.0) as usize).min(rows - 1));
        let corners = [(y0, x0), (y0, x1), (y1, x0), (y1, x1)].map(|at| source[at]);
        P::blend(corners, u - left, v - top).unmultiply()
    })
}

#[must_use]
pub fn extent<P: Pixel>(
    image: &Grid<P>,
    [x0, y0, x1, y1]: [f64; 4],
    (h, w): (usize, usize),
) -> Grid<P> {
    let (sx, sy) = ((x1 - x0) / w as f64, (y1 - y0) / h as f64);
    affine(image, [sx, 0.0, x0, 0.0, sy, y0], (h, w))
}

#[must_use]
pub fn thumbnail_size((h, w): (usize, usize), (max_h, max_w): (usize, usize)) -> (usize, usize) {
    if max_w >= w && max_h >= h {
        return (h, w);
    }
    let aspect = w as f64 / h as f64;
    let nearest = |value: f64, error: &dyn Fn(f64) -> f64| {
        let (low, high) = (value.floor(), value.ceil());
        let best = if error(high) < error(low) { high } else { low };
        best.max(1.0) as usize
    };
    let (bound_h, bound_w) = (max_h as f64, max_w as f64);
    if bound_w / bound_h >= aspect {
        let error = |n: f64| (aspect - n / bound_h).abs();
        (max_h, nearest(bound_h * aspect, &error))
    } else {
        let error = |n: f64| {
            if n == 0.0 {
                0.0
            } else {
                (aspect - bound_w / n).abs()
            }
        };
        (nearest(bound_w / aspect, &error), max_w)
    }
}

#[must_use]
pub fn thumbnail<P: Pixel>(image: &Grid<P>, bound: (usize, usize), filter: Filter) -> Grid<P> {
    resize(image, thumbnail_size(image.shape(), bound), filter)
}

fn over(below: [u8; 4], above: [u8; 4]) -> [u8; 4] {
    if above[3] == 0 {
        return below;
    }
    let alpha = u32::from(above[3]);
    let total = alpha * 255 + u32::from(below[3]) * (255 - alpha);
    let front = alpha * 255 * 255 * 128 / total;
    let back = 255 * 128 - front;
    let mut out = [div_255(total + 128) as u8; 4];
    for c in 0..3 {
        let mixed = u32::from(above[c]) * front + u32::from(below[c]) * back;
        out[c] = (div_255(mixed + (128 << 7)) >> 7) as u8;
    }
    out
}

pub fn alpha_composite(page: &mut Rgba8, image: &Rgba8, (y0, x0): (usize, usize)) {
    let rows = page.h().saturating_sub(y0).min(image.h());
    for y in 0..rows {
        let below = page.row_mut(y0 + y).iter_mut().skip(x0);
        for (below, &above) in below.zip(image.row(y)) {
            *below = over(*below, above);
        }
    }
}

#[must_use]
pub fn on_white(image: &Rgba8) -> Rgb8 {
    let mut page = Rgba8::new(image.h(), image.w(), [255; 4]);
    alpha_composite(&mut page, image, (0, 0));
    page.rgb8()
}

pub fn fill_convex_polygon<T: Copy>(canvas: &mut Grid<T>, points: &[(i32, i32)], value: T) {
    let (Some(top), Some(bottom)) = (
        points.iter().map(|p| p.1).min(),
        points.iter().map(|p| p.1).max(),
    ) else {
        return;
    };
    let edges = || {
        let next = points.iter().cycle().skip(1);
        points.iter().zip(next).map(|(&a, &b)| (a, b))
    };
    let crossings = |y: i32| {
        edges()
            .filter(move |(a, b)| a.1 != b.1 && (a.1.min(b.1)..=a.1.max(b.1)).contains(&y))
            .map(move |(a, b)| {
                let slope = (f64::from(b.0 - a.0) / f64::from(b.1 - a.1)) as f32;
                (y - a.1) as f32 * slope + a.0 as f32
            })
            .fold((f32::MAX, f32::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)))
    };
    for y in top.max(0)..=bottom.min(canvas.h() as i32 - 1) {
        let (mut lo, mut hi) = crossings(y);
        for (a, b) in edges().filter(|(a, b)| a.1 == y && b.1 == y) {
            lo = lo.min(a.0.min(b.0) as f32);
            hi = hi.max(a.0.max(b.0) as f32);
        }
        if lo == hi && top < bottom && (y == top || y == bottom) {
            let (near, far) = crossings(if y == bottom { y - 1 } else { y + 1 });
            if near > hi + 1.0 {
                hi = near.round() - 1.0;
            } else if far < lo - 1.0 {
                lo = far.round() + 1.0;
            }
        }
        let start = (lo + 0.5).floor().max(0.0) as usize;
        let end = ((hi - 0.5).ceil() + 1.0).clamp(0.0, canvas.w() as f32) as usize;
        if start < end {
            canvas.row_mut(y as usize)[start..end].fill(value);
        }
    }
}

fn encode(
    image: &Rgba8,
    encoder: impl FnOnce(&mut Vec<u8>) -> PngEncoder<&mut Vec<u8>>,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    encoder(&mut out).write_image(
        image.data().as_flattened(),
        image.w() as u32,
        image.h() as u32,
        ExtendedColorType::Rgba8,
    )?;
    Ok(out)
}

pub fn encode_png(image: &Rgba8) -> Result<Vec<u8>> {
    encode(image, |out| PngEncoder::new(out))
}

pub fn encode_small_png(image: &Rgba8) -> Result<Vec<u8>> {
    encode(image, |out| {
        PngEncoder::new_with_quality(out, CompressionType::Fast, FilterType::Adaptive)
    })
}

pub fn encode_rgb_png(image: &Rgb8) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    PngEncoder::new(&mut out).write_image(
        image.data().as_flattened(),
        image.w() as u32,
        image.h() as u32,
        ExtendedColorType::Rgb8,
    )?;
    Ok(out)
}

pub fn shape(data: &[u8]) -> Result<(usize, usize)> {
    let reader = ImageReader::new(Cursor::new(data)).with_guessed_format()?;
    let (w, h) = reader.into_dimensions()?;
    Ok((h as usize, w as usize))
}

fn decode(data: &[u8]) -> Result<DynamicImage> {
    Ok(image::load_from_memory(data)?)
}

pub fn decode_rgba(data: &[u8]) -> Result<Rgba8> {
    let image = decode(data)?.into_rgba8();
    let (w, h) = image.dimensions();
    let pixels = image.as_raw().as_chunks().0.to_vec();
    Ok(Grid::from_vec(h as usize, w as usize, pixels).unwrap_or_default())
}

pub fn decode_rgb(data: &[u8]) -> Result<Rgb8> {
    let image = decode(data)?.into_rgb8();
    let (w, h) = image.dimensions();
    Ok(Grid::from_fn(h as usize, w as usize, |y, x| {
        image.get_pixel(x as u32, y as u32).0
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: [[u8; 5]; 4] = [
        [0, 255, 30, 90, 200],
        [10, 20, 250, 40, 60],
        [255, 0, 0, 255, 128],
        [7, 99, 180, 33, 5],
    ];

    fn rows<T: Copy, const W: usize>(rows: &[[T; W]]) -> Grid<T> {
        Grid::from_fn(rows.len(), W, |y, x| rows[y][x])
    }

    #[test]
    fn resize_matches_each_filter() {
        let image = rows(&SAMPLE);
        for (filter, wanted) in [
            (Filter::Box, [128, 30, 145, 15, 250, 50]),
            (Filter::Bilinear, [109, 93, 153, 14, 152, 51]),
            (Filter::Bicubic, [111, 95, 149, 14, 158, 52]),
            (Filter::Lanczos, [116, 99, 141, 13, 158, 53]),
        ] {
            assert_eq!(resize(&image, (4, 3), filter).data()[..6], wanted);
        }
        let image = rows(&[[1.0f32, 2.0, 4.0, 8.0]]);
        assert_eq!(resize(&image, (1, 3), Filter::Box).data(), [1.0, 3.0, 8.0]);
    }

    #[test]
    fn resize_picks_the_pass_order() {
        let image = rows(&SAMPLE);
        assert_eq!(
            resize(&image, (2, 7), Filter::Lanczos).data(),
            [
                33, 83, 134, 118, 93, 112, 142, 133, 65, 38, 117, 147, 97, 49
            ]
        );
        assert_eq!(
            resize(&image, (6, 3), Filter::Lanczos).data()[..6],
            [129, 90, 153, 56, 139, 83]
        );
    }

    #[test]
    fn rgba_is_filtered_premultiplied() {
        let image = rows(&[[[255, 0, 0, 255], [0, 255, 0, 10], [9, 8, 7, 0]]]);
        assert_eq!(
            resize(&image, (1, 2), Filter::Lanczos).data(),
            [[249, 5, 0, 171], [0, 4, 0, 0]]
        );
        assert_eq!(
            affine(&image, [0.8, 0.0, 0.0, 0.0, 1.0, 0.0], (1, 4)).data(),
            [[255, 0, 0, 255], [233, 21, 0, 83], [0, 255, 0, 5], [0; 4]]
        );
    }

    #[test]
    fn transforms_leave_the_outside_blank() {
        assert_eq!(
            affine(&rows(&SAMPLE), [1.3, 0.1, -0.4, 0.0, 1.1, 0.3], (3, 4)).data(),
            [3, 166, 93, 127, 120, 36, 137, 99, 118, 67, 119, 67]
        );
        let image = rows(&[[1.0f32, 2.0], [4.0, 8.0]]);
        assert_eq!(
            extent(&image, [-0.5, 0.0, 2.0, 1.5], (2, 3)).data(),
            [0.0, 1.25, 2.0, 0.0, 3.59375, 5.75]
        );
    }

    #[test]
    fn thumbnails_keep_the_aspect() {
        assert_eq!(thumbnail_size((900, 1300), (1024, 1024)), (709, 1024));
        assert_eq!(thumbnail_size((3, 100), (64, 64)), (2, 64));
        assert_eq!(thumbnail_size((20, 30), (64, 64)), (20, 30));
        assert_eq!(thumbnail_size((1000, 333), (200, 100)), (200, 67));
    }

    #[test]
    fn compositing_matches_and_clips() {
        let mut page = rows(&[[[10, 20, 30, 255], [10, 20, 30, 100], [1, 2, 3, 0]]]);
        let image = rows(&[
            [[200, 100, 50, 128], [9, 9, 9, 77], [5, 5, 5, 255]],
            [[0; 4]; 3],
        ]);
        alpha_composite(&mut page, &image, (0, 1));
        assert_eq!(
            page.data(),
            [[10, 20, 30, 255], [147, 78, 44, 178], [9, 9, 9, 77]]
        );
    }

    #[test]
    fn convex_polygon_joins_a_shallow_tip() {
        let mut canvas = Grid::new(40, 60, false);
        fill_convex_polygon(&mut canvas, &[(50, 30), (15, 7), (29, 14)], true);
        let spans = [(15, 16), (17, 17), (18, 19), (20, 21), (21, 23), (23, 25)];
        for (y, (first, last)) in (7..).zip(spans) {
            let found: Vec<usize> = (0..60).filter(|&x| canvas[(y, x)]).collect();
            assert_eq!(found, (first..=last).collect::<Vec<_>>());
        }
    }

    #[test]
    fn png_round_trips_and_rgb_drops_alpha() {
        let image = rows(&[[[1, 2, 3, 4], [250, 0, 9, 0]]]);
        let png = encode_png(&image).unwrap();
        assert_eq!(decode_rgba(&png).unwrap(), image);
        assert_eq!(decode_rgb(&png).unwrap(), image.rgb8());
        assert!(decode_rgba(b"not an image").is_err());
    }

    #[test]
    fn laying_on_white_matches_compositing() {
        let image = rows(&[[
            [200, 0, 100, 255],
            [200, 0, 100, 0],
            [200, 0, 100, 128],
            [10, 250, 60, 1],
        ]]);
        let wanted = [[200, 0, 100], [255; 3], [227, 127, 177], [254, 255, 254]];
        assert_eq!(on_white(&image).data(), wanted);
    }

    #[test]
    fn rgb_png_round_trips_and_its_shape_is_read_from_the_header() {
        let image = Grid::from_fn(2, 3, |y, x| [y as u8, x as u8, 9]);
        let png = encode_rgb_png(&image).unwrap();
        assert_eq!(png[25], 2);
        assert_eq!(decode_rgb(&png).unwrap(), image);
        assert_eq!(shape(&png[..60.min(png.len())]).unwrap(), (2, 3));
        assert!(shape(b"not an image").is_err());
    }
}
