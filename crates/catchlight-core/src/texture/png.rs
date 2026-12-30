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

/// Every pixel a pass holds: from where on, and how far apart, across and down.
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

impl Header {
    const fn passes(&self) -> &'static [Pass] {
        if self.interlaced { &INTERLACED } else { &WHOLE }
    }

    const fn channels(&self) -> usize {
        match self.color {
            Color::Gray | Color::Indexed => 1,
            Color::GrayAlpha => 2,
            Color::Rgb => 3,
            Color::Rgba => 4,
        }
    }

    /// How many pixels a pass has across and down, and the bytes in one of its
    /// rows after the one that names its filter.
    fn extent(&self, pass: &Pass) -> [usize; 3] {
        let count = |size: u32, axis: usize| {
            (size as usize)
                .saturating_sub(pass.from[axis])
                .div_ceil(pass.step[axis])
        };
        let (across, down) = (count(self.width, 0), count(self.height, 1));
        let row = (across * self.channels() * self.depth).div_ceil(8);
        // A pass with nothing across has no rows either.
        [across, if across == 0 { 0 } else { down }, row]
    }
}

pub fn decode(data: &[u8]) -> Result<Pixels, &'static str> {
    let (header, chunks) = open(data)?;
    let len = image_len(header.width, header.height)?;
    let rows = header.passes().iter().map(|pass| {
        let [_, down, row] = header.extent(pass);
        down * (row + 1)
    });
    let mut rows = vec![0; rows.sum()];
    let parts = inflate(chunks, &mut rows)?;

    let pixel_bytes = (header.channels() * header.depth).div_ceil(8);
    let mut left = &mut rows[..];
    for pass in header.passes() {
        let [_, down, row] = header.extent(pass);
        let (mine, rest) = left.split_at_mut(down * (row + 1));
        unfilter(mine, row, pixel_bytes)?;
        left = rest;
    }

    let has_alpha =
        matches!(header.color, Color::GrayAlpha | Color::Rgba) || parts.transparent.is_some();
    let rgba = if header.color == Color::Rgba && header.depth == 8 && !header.interlaced {
        rows.truncate(len);
        rows
    } else {
        let mut rgba = vec![0; len];
        let pixels = rgba.as_chunks_mut::<4>().0;
        let sampled = Sampled {
            header: &header,
            parts,
        };
        let mut left = &rows[..];
        for pass in header.passes() {
            let [across, down, row] = header.extent(pass);
            let (mine, rest) = left.split_at(down * (row + 1));
            for (y, row) in mine.chunks_exact(row.max(1)).take(down).enumerate() {
                let from = (pass.from[1] + y * pass.step[1]) * header.width as usize;
                let into = pixels[from + pass.from[0]..].iter_mut();
                for (x, pixel) in into.step_by(pass.step[0]).take(across).enumerate() {
                    *pixel = sampled.pixel(row, x);
                }
            }
            left = rest;
        }
        rgba
    };
    Ok(Pixels {
        has_alpha,
        image: DecodedTexture {
            width: header.width,
            height: header.height,
            rgba,
        },
    })
}

/// What an image has besides its rows.
struct Parts<'a> {
    palette: &'a [[u8; 3]],
    /// The alpha of the palette's first colors, or else the samples of the
    /// one color that does not show.
    transparent: Option<&'a [u8]>,
}

fn inflate<'a>(chunks: Chunks<'a>, rows: &mut [u8]) -> Result<Parts<'a>, &'static str> {
    let mut parts = Parts {
        palette: &[],
        transparent: None,
    };
    let mut filled = 0;
    let mut inflater = Decompressor::new();
    inflater.ignore_adler32();
    for (kind, mut data) in chunks {
        match kind {
            b"PLTE" => parts.palette = data.as_chunks().0,
            b"tRNS" => parts.transparent = Some(data),
            b"IDAT" => {
                while !data.is_empty() && filled < rows.len() && !inflater.is_done() {
                    let (read, written) = inflater
                        .read(data, rows, filled, false)
                        .map_err(|_| "its compressed data is damaged")?;
                    data = &data[read..];
                    filled += written;
                }
            }
            b"IEND" => break,
            [initial, ..] if initial.is_ascii_uppercase() => {
                return Err("it has a part that is unknown and needed");
            }
            _ => {}
        }
    }
    if filled < rows.len() {
        return Err("it is cut short");
    }
    Ok(parts)
}

/// Undoes the filters of rows of `row` bytes, each after the byte that names
/// its filter, and closes the gaps those bytes leave.
fn unfilter(rows: &mut [u8], row: usize, pixel_bytes: usize) -> Result<(), &'static str> {
    let first = vec![0; row];
    for y in 0..rows.len() / (row + 1) {
        let at = y * (row + 1);
        let (done, rest) = rows.split_at_mut(at);
        let above = match y {
            0 => &first[..],
            _ => &done[(y - 1) * row..][..row],
        };
        let filter = rest[0];
        let line = &mut rest[1..=row];
        match (filter, pixel_bytes) {
            (0, _) => {}
            (1, 4) => words(line, above, |x, left, _| add(x, left)),
            (2, _) => {
                let (fours, bytes) = line.as_chunks_mut();
                let (up_fours, up_bytes) = above.as_chunks();
                for (x, up) in fours.iter_mut().zip(up_fours) {
                    *x = add(u32::from_ne_bytes(*x), u32::from_ne_bytes(*up)).to_ne_bytes();
                }
                for (x, up) in bytes.iter_mut().zip(up_bytes) {
                    *x = x.wrapping_add(*up);
                }
            }
            (3, 4) => words(line, above, |x, left, up| {
                add(x, (left & up) + (((left ^ up) & 0xfefe_fefe) >> 1))
            }),
            (4, 4) => paeth::<4>(line, above),
            (4, _) => match pixel_bytes {
                1 => paeth::<1>(line, above),
                2 => paeth::<2>(line, above),
                3 => paeth::<3>(line, above),
                6 => paeth::<6>(line, above),
                _ => paeth::<8>(line, above),
            },
            (1 | 3, _) => {
                for i in 0..row {
                    let left = i.checked_sub(pixel_bytes).map_or(0, |i| line[i]);
                    let guess = match filter {
                        1 => left,
                        _ => ((u16::from(left) + u16::from(above[i])) / 2) as u8,
                    };
                    line[i] = line[i].wrapping_add(guess);
                }
            }
            _ => return Err("a row has an unknown filter"),
        }
        rows.copy_within(at + 1..=at + row, y * row);
    }
    Ok(())
}

/// Adds each of four bytes to its like.
const fn add(a: u32, b: u32) -> u32 {
    const LOW: u32 = 0x7f7f_7f7f;
    ((a & LOW) + (b & LOW)) ^ ((a ^ b) & !LOW)
}

/// Has `finish` make each pixel of four bytes from how it is stored, the one to
/// its left and the one above it.
fn words(row: &mut [u8], above: &[u8], finish: impl Fn(u32, u32, u32) -> u32) {
    let mut left = 0;
    for (pixel, up) in row.as_chunks_mut().0.iter_mut().zip(above.as_chunks().0) {
        left = finish(u32::from_ne_bytes(*pixel), left, u32::from_ne_bytes(*up));
        *pixel = left.to_ne_bytes();
    }
}

/// Adds to each byte its like to the left, above, or above that to the left:
/// whichever is nearest to what the three suggest.
fn paeth<const PIXEL: usize>(row: &mut [u8], above: &[u8]) {
    let (mut left, mut corner) = ([0; PIXEL], [0; PIXEL]);
    let above = above.as_chunks::<PIXEL>().0;
    for (pixel, up) in row.as_chunks_mut::<PIXEL>().0.iter_mut().zip(above) {
        for i in 0..PIXEL {
            let [a, b, c] = [left[i], up[i], corner[i]].map(i16::from);
            // The usual three distances come down to where this lies, and no
            // branch has to be guessed for it.
            let threshold = 3 * c - (a + b);
            let (low, high) = (a.min(b), a.max(b));
            let nearest = if high <= threshold { low } else { c };
            let nearest = if threshold <= low { high } else { nearest };
            pixel[i] = pixel[i].wrapping_add(nearest as u8);
        }
        (left, corner) = (*pixel, *up);
    }
}

/// What the samples of a row stand for.
struct Sampled<'a> {
    header: &'a Header,
    parts: Parts<'a>,
}

impl Sampled<'_> {
    fn pixel(&self, row: &[u8], x: usize) -> [u8; 4] {
        let depth = self.header.depth;
        let channels = self.header.channels();
        let stored = |channel: usize| {
            let at = x * channels + channel;
            match depth {
                16 => u16::from_be_bytes([row[2 * at], row[2 * at + 1]]),
                8 => row[at].into(),
                _ => {
                    let bit = at * depth;
                    let below = 8 - depth - bit % 8;
                    u16::from(row[bit / 8] >> below) & ((1 << depth) - 1)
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
        let key = |channel: usize| {
            let key = self.parts.transparent?.as_chunks::<2>().0.get(channel)?;
            Some(u16::from_be_bytes(*key))
        };
        let unless_key = || {
            let shows = (0..channels).any(|channel| key(channel) != Some(stored(channel)));
            if shows { 255 } else { 0 }
        };
        match self.header.color {
            Color::Gray => [byte(0), byte(0), byte(0), unless_key()],
            Color::GrayAlpha => [byte(0), byte(0), byte(0), byte(1)],
            Color::Rgb => [byte(0), byte(1), byte(2), unless_key()],
            Color::Rgba => [byte(0), byte(1), byte(2), byte(3)],
            Color::Indexed => {
                let index = usize::from(stored(0));
                let [r, g, b] = self.parts.palette.get(index).copied().unwrap_or_default();
                let alpha = self.parts.transparent.and_then(|alpha| alpha.get(index));
                [r, g, b, alpha.copied().unwrap_or(255)]
            }
        }
    }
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
                        for pass in parsed.passes() {
                            let [_, down, row] = parsed.extent(pass);
                            for _ in 0..down {
                                rows.push(bytes.next().unwrap() % 5);
                                // Some with few values, so that one is often the
                                // color that does not show.
                                let few = case < 4;
                                rows.extend(
                                    bytes.by_ref().take(row).map(|b| if few { 0 } else { b }),
                                );
                            }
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
