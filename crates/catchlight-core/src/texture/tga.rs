//! Reads TGA images, which only imported models carry.

use super::{DecodedTexture, Pixels, image_len};

const CUT_SHORT: &str = "it is cut short";

/// How a pixel is stored.
#[derive(Clone, Copy)]
enum Stored {
    Gray,
    /// Or a value alone, that says how opaque a pixel is.
    GrayAlpha,
    /// Five bits a channel, and one that no two programs agree on.
    Bgr15,
    Bgr,
    Bgra,
}

struct Header<'a> {
    width: u32,
    height: u32,
    /// The colors that pixels are numbers of, and the number of the first.
    map: Option<(&'a [u8], usize)>,
    /// Bytes of a pixel, and of what it stands for.
    pixel: usize,
    color: usize,
    stored: Stored,
    /// Runs of equal pixels are stored once.
    packed: bool,
    from_right: bool,
    from_bottom: bool,
    pixels: &'a [u8],
}

fn open(data: &[u8]) -> Result<Header<'_>, &'static str> {
    let (header, rest) = data.split_first_chunk::<18>().ok_or(CUT_SHORT)?;
    let &[
        id_len,
        has_map,
        kind,
        first0,
        first1,
        len0,
        len1,
        map_bits,
        _,
        _,
        _,
        _,
        w0,
        w1,
        h0,
        h1,
        bits,
        about,
    ] = header;
    let mapped = matches!(kind, 1 | 9);
    let gray = matches!(kind, 3 | 11);
    if !matches!(kind, 1..=3 | 9..=11) {
        return Err("it is of an unknown kind");
    }
    let color_bits = if mapped { map_bits } else { bits };
    let stored = match (about & 0xf, color_bits, gray) {
        (0 | 8, 8, true) => Stored::Gray,
        (8, 16, true) => Stored::GrayAlpha,
        (0 | 1, 16, false) | (0, 15, false) => Stored::Bgr15,
        (0, 24, false) => Stored::Bgr,
        (0 | 8, 32, false) => Stored::Bgra,
        _ => return Err("it is of an unknown kind of color"),
    };
    let rest = rest.get(id_len.into()..).ok_or(CUT_SHORT)?;
    let map_len = if has_map == 1 {
        usize::from(u16::from_le_bytes([len0, len1])) * usize::from(map_bits.div_ceil(8))
    } else {
        0
    };
    let (map, pixels) = rest.split_at_checked(map_len).ok_or(CUT_SHORT)?;
    if mapped && !(has_map == 1 && matches!(bits, 8 | 16)) {
        return Err("it has no colors for its pixels");
    }
    let [width, height] = [[w0, w1], [h0, h1]].map(|size| u32::from(u16::from_le_bytes(size)));
    if width == 0 || height == 0 {
        return Err("it is empty");
    }
    Ok(Header {
        width,
        height,
        map: mapped.then(|| (map, u16::from_le_bytes([first0, first1]).into())),
        pixel: bits.div_ceil(8).into(),
        color: color_bits.div_ceil(8).into(),
        stored,
        packed: kind > 8,
        from_right: about & 0x10 != 0,
        from_bottom: about & 0x20 == 0,
        pixels,
    })
}

pub fn dimensions(data: &[u8]) -> Result<(u32, u32), &'static str> {
    let header = open(data)?;
    Ok((header.width, header.height))
}

pub fn decode(data: &[u8]) -> Result<Pixels, &'static str> {
    let header = open(data)?;
    let mut rgba = vec![0; image_len(header.width, header.height)?];
    let pixels = rgba.as_chunks_mut::<4>().0;
    let mut stored = header.pixels;
    let mut take = |len: usize| {
        let (taken, rest) = stored.split_at_checked(len).ok_or(CUT_SHORT)?;
        stored = rest;
        Ok::<_, &str>(taken)
    };

    let mut left = &mut pixels[..];
    while !left.is_empty() {
        let (count, repeats) = if header.packed {
            let head = take(1)?[0];
            (usize::from(head & 0x7f) + 1, head & 0x80 != 0)
        } else {
            (left.len(), false)
        };
        let (run, rest) = left.split_at_mut(count.min(left.len()));
        left = rest;
        if repeats {
            run.fill(header.color(take(header.pixel)?)?);
        } else {
            let colors = take(run.len() * header.pixel)?.chunks_exact(header.pixel);
            for (pixel, color) in run.iter_mut().zip(colors) {
                *pixel = header.color(color)?;
            }
        }
    }

    let width = header.width as usize;
    if header.from_right {
        pixels.chunks_exact_mut(width).for_each(<[_]>::reverse);
    }
    if header.from_bottom {
        let (top, bottom) = pixels.split_at_mut(header.height as usize / 2 * width);
        for (a, b) in top
            .chunks_exact_mut(width)
            .zip(bottom.chunks_exact_mut(width).rev())
        {
            a.swap_with_slice(b);
        }
    }
    Ok(Pixels {
        has_alpha: matches!(header.stored, Stored::GrayAlpha | Stored::Bgra),
        image: DecodedTexture {
            width: header.width,
            height: header.height,
            rgba,
        },
    })
}

impl Header<'_> {
    fn color(&self, pixel: &[u8]) -> Result<[u8; 4], &'static str> {
        let color = match self.map {
            None => pixel,
            Some((map, first)) => {
                let index = pixel
                    .iter()
                    .rfold(0, |index, &byte| index << 8 | usize::from(byte));
                index
                    .checked_sub(first)
                    .and_then(|index| map.chunks_exact(self.color).nth(index))
                    .ok_or("a pixel has a color that it does not list")?
            }
        };
        Ok(match (self.stored, color) {
            (Stored::Gray, &[v, ..]) => [v, v, v, 255],
            (Stored::GrayAlpha, &[v, a, ..]) => [v, v, v, a],
            (Stored::Bgr15, &[low, high, ..]) => {
                let bits = u16::from_le_bytes([low, high]);
                let [r, g, b] = [10, 5, 0].map(|at| {
                    let value = bits >> at & 0x1f;
                    ((value * 255 + 15) / 31) as u8
                });
                [r, g, b, 255]
            }
            (Stored::Bgr, &[b, g, r, ..]) => [r, g, b, 255],
            (Stored::Bgra, &[b, g, r, a, ..]) => [r, g, b, a],
            _ => return Err(CUT_SHORT),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::Bytes;
    use super::*;

    #[test]
    fn every_kind_of_image_reads_as_the_image_crate_reads_it() {
        let mut bytes = Bytes(4);
        let mut read = 0;
        for kind in [1, 2, 3, 9, 10, 11] {
            for bits in [8, 15, 16, 24, 32] {
                for map_bits in [0, 15, 16, 24, 32] {
                    for about in [0u8, 1, 8, 0x10, 0x20, 0x28, 0x38, 0x18] {
                        for (width, height) in [(1u16, 1u16), (5, 4), (4, 7)] {
                            let [w0, w1] = width.to_le_bytes();
                            let [h0, h1] = height.to_le_bytes();
                            let has_map = u8::from(map_bits > 0);
                            // Half of them have fewer colors than they use.
                            let colors: u8 = if width == 5 { 200 } else { 255 };
                            let header = [
                                2, has_map, kind, 1, 0, colors, has_map, map_bits, 0, 0, 0, 0, w0,
                                w1, h0, h1, bits, about,
                            ];
                            let mut data = header.to_vec();
                            data.extend(bytes.by_ref().take(4096).map(|b| b.max(1)));
                            if bits == 16 && map_bits > 0 {
                                // Indices within the map.
                                data.iter_mut().skip(18).step_by(2).for_each(|b| *b &= 1);
                            }
                            let format = image::ImageFormat::Tga;
                            let what = format!("{header:?}");
                            match image::load_from_memory_with_format(&data, format) {
                                Ok(theirs) => {
                                    let ours = decode(&data).expect(&what);
                                    assert_eq!(
                                        ours.has_alpha,
                                        theirs.color().has_alpha(),
                                        "{what}"
                                    );
                                    assert_eq!(
                                        dimensions(&data),
                                        Ok((width.into(), height.into()))
                                    );
                                    assert!(ours.image.rgba == *theirs.into_rgba8(), "{what}");
                                    read += 1;
                                }
                                // They have no use for some that can be read.
                                Err(_) => {
                                    assert!(decode(&data).is_err() || bits > map_bits, "{what}");
                                }
                            }
                            for len in 0..18 + usize::from(width * height) {
                                let cut = decode(&data[..len]);
                                // A few bytes may stand for many pixels.
                                assert!(cut.is_err() || kind > 8, "{what} cut to {len}");
                            }
                        }
                    }
                }
            }
        }
        assert!(read > 500, "{read}");
    }
}
