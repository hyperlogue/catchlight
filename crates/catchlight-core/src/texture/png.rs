//! Reads PNG images.
//!
//! The `png` crate also reads what goes with an image, and checks it against
//! tables that no compression makes smaller: a tenth of the browser player,
//! where the inflater is there already.

use fdeflate::Decompressor;

use super::{DecodedTexture, Pixels, image_len};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Color {
    Gray,
    Rgb,
    Indexed,
    GrayAlpha,
    Rgba,
}

struct Header {
    width: u32,
    height: u32,
    /// Bits of a sample.
    depth: usize,
    color: Color,
    interlaced: bool,
}

/// What follows the signature: chunks of a type and its data, each with a
/// checksum after it that nothing here looks at.
struct Chunks<'a>(&'a [u8]);

impl<'a> Iterator for Chunks<'a> {
    type Item = (&'a [u8; 4], &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let (len, rest) = self.0.split_first_chunk()?;
        let (kind, rest) = rest.split_first_chunk()?;
        let (data, rest) = rest.split_at_checked(u32::from_be_bytes(*len) as usize)?;
        self.0 = rest.get(4..)?;
        Some((kind, data))
    }
}

fn open(data: &[u8]) -> Result<(Header, Chunks<'_>), &'static str> {
    let rest = data
        .strip_prefix(b"\x89PNG\r\n\x1a\n")
        .ok_or("it does not begin as a PNG does")?;
    let mut chunks = Chunks(rest);
    let Some((
        b"IHDR",
        &[
            w0,
            w1,
            w2,
            w3,
            h0,
            h1,
            h2,
            h3,
            depth,
            color,
            0,
            0,
            interlaced,
        ],
    )) = chunks.next()
    else {
        return Err("it has no header");
    };
    let color = match (color, depth) {
        (0, 1 | 2 | 4 | 8 | 16) => Color::Gray,
        (2, 8 | 16) => Color::Rgb,
        (3, 1 | 2 | 4 | 8) => Color::Indexed,
        (4, 8 | 16) => Color::GrayAlpha,
        (6, 8 | 16) => Color::Rgba,
        _ => return Err("its header names no kind of color there is"),
    };
    let header = Header {
        width: u32::from_be_bytes([w0, w1, w2, w3]),
        height: u32::from_be_bytes([h0, h1, h2, h3]),
        depth: depth.into(),
        color,
        interlaced: interlaced != 0,
    };
    if header.width == 0 || header.height == 0 || interlaced > 1 {
        return Err("its header is invalid");
    }
    Ok((header, chunks))
}

pub fn dimensions(data: &[u8]) -> Result<(u32, u32), &'static str> {
    let (header, _) = open(data)?;
    Ok((header.width, header.height))
}

/// The pixels of a pass: from where on, and how far apart, across and down.
struct Pass {
    from: [usize; 2],
    step: [usize; 2],
}

const WHOLE: [Pass; 1] = [Pass {
    from: [0, 0],
    step: [1, 1],
}];

const INTERLACED: [Pass; 7] = {
    const fn pass(x: usize, y: usize, across: usize, down: usize) -> Pass {
        Pass {
            from: [x, y],
            step: [across, down],
        }
    }
    [
        pass(0, 0, 8, 8),
        pass(4, 0, 8, 8),
        pass(0, 4, 4, 8),
        pass(2, 0, 4, 4),
        pass(0, 2, 2, 4),
        pass(1, 0, 2, 2),
        pass(0, 1, 1, 2),
    ]
};

/// A row of a pass.
struct Row {
    /// Its first pixel, and how many apart they are.
    from: usize,
    step: usize,
    pixels: usize,
    /// Without the one that names its filter.
    bytes: usize,
    first_of_pass: bool,
}

impl Header {
    const fn channels(&self) -> usize {
        match self.color {
            Color::Gray | Color::Indexed => 1,
            Color::GrayAlpha => 2,
            Color::Rgb => 3,
            Color::Rgba => 4,
        }
    }

    /// Whether a row is stored as the picture has it.
    fn is_as_shown(&self) -> bool {
        self.color == Color::Rgba && self.depth == 8 && !self.interlaced
    }

    const fn row_bytes(&self, pixels: usize) -> usize {
        let bits = self.channels() * self.depth;
        // By eight, as the bits of all are more than 32 can count.
        pixels / 8 * bits + (pixels % 8 * bits).div_ceil(8)
    }

    /// In the order they are stored.
    fn rows(&self) -> impl Iterator<Item = Row> {
        let passes = if self.interlaced {
            &INTERLACED[..]
        } else {
            &WHOLE
        };
        let (width, height) = (self.width as usize, self.height as usize);
        passes.iter().flat_map(move |pass| {
            let ([x, first], [step, down]) = (pass.from, pass.step);
            let pixels = width.saturating_sub(x).div_ceil(step);
            // A pass with nothing across has no rows either.
            let end = if pixels == 0 { 0 } else { height };
            (first..end).step_by(down).map(move |y| Row {
                from: y * width + x,
                step,
                pixels,
                bytes: self.row_bytes(pixels),
                first_of_pass: y == first,
            })
        })
    }
}

pub fn decode(data: &[u8]) -> Result<Pixels, &'static str> {
    /// How far back a repetition in the compressed data reaches.
    const WINDOW: usize = 1 << 15;
    /// The most bytes in a row, which a few bytes can claim to be any number.
    const MOST: usize = 64 << 20;

    let (header, chunks) = open(data)?;
    let longest = 1 + header.row_bytes(header.width as usize);
    if longest > MOST {
        return Err("it is too large");
    }
    let mut rows = header.rows();
    let mut next = rows.next();
    let mut picture = Picture {
        rgba: vec![0; image_len(header.width, header.height)?],
        palette: &[],
        transparent: None,
        row: Vec::new(),
        above: Vec::new(),
        header: &header,
    };

    let mut inflater = Decompressor::new();
    inflater.ignore_adler32();
    // A little is inflated at a time, so that a row is still in the processor's
    // cache when it is read.
    let mut inflated = vec![0; WINDOW + longest.max(WINDOW)];
    let (mut read, mut filled) = (0, 0);
    let end: (&[u8; 4], &[u8]) = (b"IEND", &[]);
    for (kind, mut data) in chunks.chain([end]) {
        match kind {
            b"PLTE" => picture.palette = data.as_chunks().0,
            // A second one is ignored, and one for more colors than there are.
            b"tRNS"
                if picture.transparent.is_none()
                    && (header.color != Color::Indexed || data.len() <= picture.palette.len()) =>
            {
                picture.transparent = Some(data);
            }
            b"IDAT" | b"IEND" => {
                let at_end = kind == b"IEND";
                while next.is_some() && !inflater.is_done() {
                    if filled == inflated.len() {
                        let from = read.min(filled - WINDOW);
                        inflated.copy_within(from.., 0);
                        (read, filled) = (read - from, filled - from);
                    }
                    let (taken, written) = inflater
                        .read(data, &mut inflated, filled, at_end)
                        .map_err(|_| "its compressed data is damaged")?;
                    // It takes a few bytes ahead, which can stand for more than
                    // there was room to write.
                    if (taken, written) == (0, 0) {
                        break;
                    }
                    data = &data[taken..];
                    filled += written;
                    while let Some(row) = next.take_if(|row| read + row.bytes < filled) {
                        let end = read + 1 + row.bytes;
                        picture.put(&row, inflated[read], &inflated[read + 1..end])?;
                        read = end;
                        next = rows.next();
                    }
                }
                if at_end {
                    break;
                }
            }
            [initial, ..] if initial.is_ascii_uppercase() => {
                return Err("it has a part that is unknown and needed");
            }
            _ => {}
        }
    }
    if next.is_some() {
        return Err("it is cut short");
    }
    Ok(Pixels {
        has_alpha: matches!(header.color, Color::GrayAlpha | Color::Rgba)
            || picture.transparent.is_some(),
        image: DecodedTexture {
            width: header.width,
            height: header.height,
            rgba: picture.rgba,
        },
    })
}

struct Picture<'a> {
    header: &'a Header,
    palette: &'a [[u8; 3]],
    /// The alpha of the palette's first colors, or else the samples of the
    /// one color that does not show.
    transparent: Option<&'a [u8]>,
    /// The last two rows, where they are not stored as the picture is.
    row: Vec<u8>,
    above: Vec<u8>,
    rgba: Vec<u8>,
}

impl Picture<'_> {
    fn put(&mut self, row: &Row, filter: u8, stored: &[u8]) -> Result<(), &'static str> {
        let pixel_bytes = self.header.row_bytes(1);
        if row.first_of_pass {
            self.above.clear();
            self.above.resize(row.bytes, 0);
        }
        if self.header.is_as_shown() {
            let (before, rest) = self.rgba.split_at_mut(4 * row.from);
            let above = if row.first_of_pass {
                &self.above
            } else {
                &before[before.len() - row.bytes..]
            };
            return unfilter(filter, pixel_bytes, stored, above, &mut rest[..row.bytes]);
        }
        self.row.resize(row.bytes, 0);
        unfilter(filter, pixel_bytes, stored, &self.above, &mut self.row)?;
        for x in 0..row.pixels {
            let at = 4 * (row.from + x * row.step);
            let pixel = self.pixel(x);
            self.rgba[at..at + 4].copy_from_slice(&pixel);
        }
        std::mem::swap(&mut self.row, &mut self.above);
        Ok(())
    }

    /// What the samples of a pixel of the last row stand for.
    fn pixel(&self, x: usize) -> [u8; 4] {
        let depth = self.header.depth;
        let channels = self.header.channels();
        let stored = |channel: usize| {
            let at = x * channels + channel;
            match depth {
                16 => u16::from_be_bytes([self.row[2 * at], self.row[2 * at + 1]]),
                8 => self.row[at].into(),
                _ => {
                    let bit = at * depth;
                    let below = 8 - depth - bit % 8;
                    u16::from(self.row[bit / 8] >> below) & ((1 << depth) - 1)
                }
            }
        };
        let byte = |channel: usize| {
            let value = u32::from(stored(channel));
            match depth {
                16 => ((value + 128) / 257) as u8,
                _ => (value * 255 / ((1 << depth) - 1)) as u8,
            }
        };
        let hidden = |channel: usize| {
            let hidden = self.transparent?.as_chunks().0.get(channel)?;
            Some(u16::from_be_bytes(*hidden) & (u16::MAX >> (16 - depth)))
        };
        let unless_hidden = || {
            let shows = (0..channels).any(|channel| hidden(channel) != Some(stored(channel)));
            if shows { 255 } else { 0 }
        };
        match self.header.color {
            Color::Gray => [byte(0), byte(0), byte(0), unless_hidden()],
            Color::GrayAlpha => [byte(0), byte(0), byte(0), byte(1)],
            Color::Rgb => [byte(0), byte(1), byte(2), unless_hidden()],
            Color::Rgba => [byte(0), byte(1), byte(2), byte(3)],
            Color::Indexed => {
                let index = usize::from(stored(0));
                let [r, g, b] = self.palette.get(index).copied().unwrap_or_default();
                let alpha = self.transparent.and_then(|alpha| alpha.get(index));
                [r, g, b, alpha.copied().unwrap_or(255)]
            }
        }
    }
}

/// Undoes the filter of a row.
fn unfilter(
    filter: u8,
    pixel_bytes: usize,
    stored: &[u8],
    above: &[u8],
    row: &mut [u8],
) -> Result<(), &'static str> {
    match (filter, pixel_bytes) {
        (0, _) => row.copy_from_slice(stored),
        (1, 4) => pixels(stored, above, row, |x, left, _, _| add(x, left)),
        (2, _) => {
            let bytes = stored.iter().zip(above);
            for (byte, (x, up)) in row.iter_mut().zip(bytes) {
                *byte = x.wrapping_add(*up);
            }
        }
        (3, 4) => pixels(stored, above, row, |x, left, up, _| {
            add(x, (left & up) + (((left ^ up) & 0xfefe_fefe) >> 1))
        }),
        (4, 4) => pixels(stored, above, row, |x, left, up, corner| {
            // Most of a drawing is flat or empty.
            if left == corner {
                return add(x, up);
            }
            if up == corner {
                return add(x, left);
            }
            let [left, up, corner] = [left, up, corner].map(u32::to_le_bytes);
            let nearest = std::array::from_fn(|i| nearest(left[i], up[i], corner[i]));
            add(x, u32::from_le_bytes(nearest))
        }),
        (1 | 3 | 4, _) => {
            for i in 0..row.len() {
                let up = above[i];
                let (left, corner) = match i.checked_sub(pixel_bytes) {
                    Some(i) => (row[i], above[i]),
                    None => (0, 0),
                };
                let guess = match filter {
                    1 => left,
                    3 => left.midpoint(up),
                    _ => nearest(left, up, corner),
                };
                row[i] = stored[i].wrapping_add(guess);
            }
        }
        _ => return Err("a row has an unknown filter"),
    }
    Ok(())
}

/// Has `finish` make each pixel of four bytes from what is stored for it, and
/// the pixels to its left, above it, and above that to the left.
fn pixels(stored: &[u8], above: &[u8], row: &mut [u8], finish: impl Fn(u32, u32, u32, u32) -> u32) {
    let (mut left, mut corner) = (0, 0);
    let stored = stored.as_chunks().0.iter().zip(above.as_chunks().0);
    for (pixel, (x, up)) in row.as_chunks_mut().0.iter_mut().zip(stored) {
        let up = u32::from_le_bytes(*up);
        left = finish(u32::from_le_bytes(*x), left, up, corner);
        corner = up;
        *pixel = left.to_le_bytes();
    }
}

/// Adds each of four bytes to its like.
const fn add(a: u32, b: u32) -> u32 {
    const LOW: u32 = 0x7f7f_7f7f;
    ((a & LOW) + (b & LOW)) ^ ((a ^ b) & !LOW)
}

/// The one of the three that is nearest to `left + up - corner`.
fn nearest(left: u8, up: u8, corner: u8) -> u8 {
    let [a, b, c] = [left, up, corner].map(i16::from);
    // The three distances come down to where this lies, and no branch has to
    // be guessed for it.
    let threshold = 3 * c - (a + b);
    let (low, high) = (a.min(b), a.max(b));
    let nearest = if high <= threshold { low } else { c };
    (if threshold <= low { high } else { nearest }) as u8
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::Bytes;
    use super::*;

    /// A chunk for each part, with a checksum, which `image` looks at.
    pub fn file(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        for (kind, data) in chunks {
            out.extend((data.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend(*kind);
            out.extend(*data);
            let mut crc = u32::MAX;
            for &byte in &out[start..] {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
                }
            }
            out.extend((!crc).to_be_bytes());
        }
        out
    }

    fn header(width: u32, height: u32, depth: u8, color: u8, interlaced: bool) -> Vec<u8> {
        let mut header = [width.to_be_bytes(), height.to_be_bytes()].concat();
        header.extend([depth, color, 0, 0, interlaced.into()]);
        header
    }

    #[track_caller]
    fn check(data: &[u8], what: &str) {
        let theirs = image::load_from_memory_with_format(data, image::ImageFormat::Png);
        let (ours, theirs) = match (decode(data), theirs) {
            (Ok(ours), Ok(theirs)) => (ours, theirs),
            (Err(_), Err(_)) => return,
            (ours, theirs) => panic!("{what}: {:?} for {:?}", ours.err(), theirs.err()),
        };
        assert_eq!(ours.has_alpha, theirs.color().has_alpha(), "{what}");
        assert_eq!(dimensions(data), Ok((theirs.width(), theirs.height())));
        assert!(ours.image.rgba == *theirs.into_rgba8(), "{what}");
    }

    #[test]
    fn every_kind_of_image_reads_as_the_image_crate_reads_it() {
        let mut bytes = Bytes(1);
        let kinds = [
            (0, &[1, 2, 4, 8, 16][..]),
            (2, &[8, 16]),
            (3, &[1, 2, 4, 8]),
            (4, &[8, 16]),
            (6, &[8, 16]),
        ];
        for (color, depths) in kinds {
            for &depth in depths {
                for (width, height) in [(1, 1), (5, 1), (3, 2), (9, 7), (16, 16), (33, 5)] {
                    for case in 0..12 {
                        let interlaced = case % 2 == 1;
                        let header = header(width, height, depth, color, interlaced);
                        let data = file(&[(b"IHDR", &header)]);
                        let (parsed, _) = open(&data).unwrap();
                        let mut rows = Vec::new();
                        for row in parsed.rows() {
                            rows.push(bytes.next().unwrap() % 5);
                            // Some with one value, which may be the color that
                            // does not show.
                            let one = case < 4;
                            let stored = bytes.by_ref().take(row.bytes);
                            rows.extend(stored.map(|b| if one { 0 } else { b }));
                        }
                        let packed = miniz_oxide::deflate::compress_to_vec_zlib(&rows, 1);
                        let (start, end) = packed.split_at(packed.len() / 3);
                        let colors = [256, 1, 7][case % 3];
                        let palette: Vec<u8> = bytes.by_ref().take(3 * colors).collect();
                        let mut chunks = vec![(b"IHDR", &header[..])];
                        if color == 3 {
                            chunks.push((b"PLTE", &palette));
                        }
                        let transparent: Vec<u8> = match color {
                            0 | 2 if case < 4 => vec![0; if color == 0 { 2 } else { 6 }],
                            3 => bytes.by_ref().take(colors.min(5)).collect(),
                            _ => Vec::new(),
                        };
                        if !transparent.is_empty() && case % 4 < 3 {
                            chunks.push((b"tRNS", &transparent));
                        }
                        chunks.extend([(b"IDAT", start), (b"IDAT", end), (b"IEND", &[])]);
                        let what = format!("{color} at {depth}, {width} by {height}, {case}");
                        check(&file(&chunks), &what);
                    }
                }
            }
        }
    }

    #[test]
    fn odd_transparency_reads_as_the_image_crate_reads_it() {
        let cases: [(u8, &[u8], &[u8]); 4] = [
            // Only the low byte of a sample counts.
            (2, &[255; 6], &[0, 255, 255, 255, 255, 0, 0]),
            (0, &[1, 0], &[0, 0, 1]),
            // As many as there are colors, and one more.
            (3, &[0, 128], &[0, 0, 1]),
            (3, &[0, 128, 9], &[0, 0, 1]),
        ];
        for (color, transparent, row) in cases {
            let header = header(2, 1, 8, color, false);
            let row = miniz_oxide::deflate::compress_to_vec_zlib(row, 6);
            let mut chunks: Vec<(&[u8; 4], &[u8])> = vec![(b"IHDR", &header)];
            if color == 3 {
                chunks.push((b"PLTE", &[255, 0, 0, 0, 255, 0]));
            }
            chunks.extend([(b"tRNS", transparent), (b"IDAT", &row), (b"IEND", &[])]);
            let data = file(&chunks);
            let ours = decode(&data).unwrap().image.rgba;
            let theirs = image::load_from_memory_with_format(&data, image::ImageFormat::Png);
            assert_eq!(
                ours,
                theirs.unwrap().into_rgba8().into_raw(),
                "{transparent:?}"
            );
        }
    }

    #[test]
    fn a_row_too_long_to_hold_is_refused() {
        // Its bits are more than 32 can count.
        let header = header(1 << 27, 1, 16, 6, false);
        let data = file(&[(b"IHDR", &header), (b"IEND", &[])]);
        assert_eq!(decode(&data).err(), Some("it is too large"));
    }

    #[test]
    fn one_larger_than_what_is_inflated_at_a_time_reads_whole() {
        let mut bytes = Bytes(5);
        let noise: Vec<u8> = bytes.by_ref().take(30_000).collect();
        for (width, height) in [(301, 270), (16_384, 9), (3, 40_000)] {
            let header = header(width, height, 8, 6, false);
            let mut rows = Vec::new();
            for y in 0..height as usize {
                rows.push(bytes.next().unwrap() % 5);
                // Repeats from nearly as far back as anything can.
                let from = (y * 4 * width as usize) % noise.len();
                let stored = noise.iter().cycle().skip(from);
                rows.extend(stored.take(4 * width as usize));
            }
            let packed = miniz_oxide::deflate::compress_to_vec_zlib(&rows, 9);
            let mut chunks = vec![(b"IHDR", &header[..])];
            chunks.extend(packed.chunks(7919).map(|part| (b"IDAT", part)));
            chunks.push((b"IEND", &[]));
            check(&file(&chunks), &format!("{width} by {height}"));
        }
    }

    #[test]
    fn one_whose_last_bytes_stand_for_much_of_it_reads_whole() {
        for (width, height) in [(1, 1), (16, 16), (300, 200), (512, 512), (2000, 70)] {
            for color in [[0; 4], [255, 80, 3, 255]] {
                let header = header(width, height, 8, 6, false);
                let row = [&[0], &*color.repeat(width as usize)].concat();
                let rows = row.repeat(height as usize);
                for level in [1, 6, 9] {
                    let packed = miniz_oxide::deflate::compress_to_vec_zlib(&rows, level);
                    let chunks = [(b"IHDR", &header[..]), (b"IDAT", &packed), (b"IEND", &[])];
                    let data = file(&chunks);
                    assert!(decode(&data).is_ok());
                    check(&data, &format!("{width} by {height} at {level}"));
                }
            }
        }
    }

    #[test]
    fn a_damaged_file_is_refused_and_never_panics() {
        let rows: Vec<u8> = Bytes(2).take(9 * (1 + 7 * 4)).map(|b| b % 5).collect();
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(&rows, 6);
        let header = header(7, 9, 8, 6, false);
        let whole = file(&[(b"IHDR", &header), (b"IDAT", &packed), (b"IEND", &[])]);
        assert!(decode(&whole).is_ok());
        let last = whole.len() - 12;
        for len in 0..last {
            assert!(decode(&whole[..len]).is_err(), "cut to {len}");
        }
        let mut bytes = Bytes(3);
        for at in 0..last {
            let mut damaged = whole.clone();
            damaged[at] ^= bytes.next().unwrap() | 1;
            let _ = decode(&damaged);
        }
        let needed = [(b"IHDR", &header[..]), (b"ABCD", &[]), (b"IDAT", &packed)];
        assert!(decode(&file(&needed)).is_err());
    }
}
