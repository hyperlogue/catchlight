use crate::error::Result;
use crate::grid::{Grid, Rgb8, Rgba8};
use crate::ops::color::{premultiplied, straight};
use crate::ops::resample::{Texel, resize_lanczos};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageReader};
use std::io::Cursor;

/// A pixel in bytes, and what of it can be mixed with others.
pub trait Pixel: Copy {
    type Paint: Texel;

    fn paint(self) -> Self::Paint;
    fn of(paint: Self::Paint) -> Self;
}

impl Pixel for [u8; 3] {
    type Paint = [f32; 3];

    fn paint(self) -> [f32; 3] {
        self.map(f32::from)
    }

    fn of(paint: [f32; 3]) -> Self {
        paint.map(|v| (v + 0.5).clamp(0.0, 255.0) as u8)
    }
}

impl Pixel for [u8; 4] {
    type Paint = [f32; 4];

    fn paint(self) -> [f32; 4] {
        premultiplied(self)
    }

    fn of(paint: [f32; 4]) -> Self {
        straight(paint)
    }
}

#[must_use]
pub fn resize<P: Pixel>(image: &Grid<P>, shape: (usize, usize)) -> Grid<P> {
    if image.shape() == shape {
        return image.clone();
    }
    resize_lanczos(&image.map(|pixel| pixel.paint()), shape).map(|&paint| P::of(paint))
}

/// The shape of a picture that has to fit into another.
#[must_use]
pub fn thumbnail_size((h, w): (usize, usize), (most_h, most_w): (usize, usize)) -> (usize, usize) {
    let scale = (most_h as f64 / h as f64).min(most_w as f64 / w as f64);
    let fit = |side: usize| (side as f64 * scale.min(1.0)).round().max(1.0) as usize;
    (fit(h), fit(w))
}

#[must_use]
pub fn thumbnail<P: Pixel>(image: &Grid<P>, bound: (usize, usize)) -> Grid<P> {
    resize(image, thumbnail_size(image.shape(), bound))
}

const fn div_255(value: u32) -> u32 {
    (value + (value >> 8)) >> 8
}

fn over(below: [u8; 4], above: [u8; 4]) -> [u8; 4] {
    match above[3] {
        0 => return below,
        255 => return above,
        _ => {}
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
    image.par_map(|&pixel| {
        let [r, g, b, _] = over([255; 4], pixel);
        [r, g, b]
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    fn rows<T: Copy, const W: usize>(rows: &[[T; W]]) -> Grid<T> {
        Grid::from_fn(rows.len(), W, |y, x| rows[y][x])
    }

    #[test]
    fn colour_is_mixed_by_how_opaque_it_is() {
        let image = rows(&[[[255, 0, 0, 255], [0, 255, 0, 10], [9, 8, 7, 0]]]);
        let sized = resize(&image, (1, 2));
        let [left, right] = [0, 1].map(|x| sized[(0, x)]);
        assert!(left[0] > 240 && left[1] < 15 && left[2] == 0, "{left:?}");
        assert!(right[0] < right[1] && right[3] < 10, "{right:?}");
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
    fn png_round_trips() {
        let image = rows(&[[[1, 2, 3, 4], [250, 0, 9, 0]]]);
        let png = encode_png(&image).unwrap();
        assert_eq!(decode_rgba(&png).unwrap(), image);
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
        assert_eq!(decode_rgba(&png).unwrap().rgb8(), image);
        assert_eq!(shape(&png[..60.min(png.len())]).unwrap(), (2, 3));
        assert!(shape(b"not an image").is_err());
    }
}
