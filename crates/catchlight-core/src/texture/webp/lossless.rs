//! Reads the lossless kind, VP8L.

use std::ops::Range;

use super::{CUT_SHORT, Pixel, Result};

const BAD_CODE: &str = "a prefix code in it is broken";
const BAD_COPY: &str = "it copies pixels that are not there";

/// The bits of a stream, from the lowest of each byte on.
#[derive(Clone, Copy)]
struct Bits<'a> {
    rest: &'a [u8],
    window: u64,
    held: u32,
    /// Bytes taken from past the end, where there are only zeros.
    past: u32,
}

impl<'a> Bits<'a> {
    const fn new(rest: &'a [u8]) -> Self {
        Self {
            rest,
            window: 0,
            held: 0,
            past: 0,
        }
    }

    /// Gets at least 56 bits ready.
    #[inline(always)]
    fn fill(&mut self) {
        if let Some(eight) = self.rest.first_chunk() {
            // Bits past the 64th come again with the next eight bytes.
            self.window |= u64::from_le_bytes(*eight) << self.held;
            self.rest = &self.rest[(63 - self.held) as usize / 8..];
            self.held |= 56;
        } else {
            // By value, which leaves the fields in registers.
            *self = self.filled_near_end();
        }
    }

    #[cold]
    #[inline(never)]
    fn filled_near_end(mut self) -> Self {
        while self.held <= 56 {
            let byte = self.rest.split_off_first();
            self.past += u32::from(byte.is_none());
            self.window |= u64::from(byte.copied().unwrap_or(0)) << self.held;
            self.held += 8;
        }
        self
    }

    /// Takes bits that are ready, up to 31.
    #[inline(always)]
    const fn take(&mut self, count: u32) -> usize {
        let bits = self.window as u32 & ((1 << count) - 1);
        self.window >>= count;
        self.held -= count;
        bits as usize
    }

    fn read(&mut self, count: u32) -> usize {
        self.fill();
        self.take(count)
    }

    fn flag(&mut self) -> bool {
        self.read(1) != 0
    }

    fn check(&self) -> Result<()> {
        (self.past * 8 <= self.held).then_some(()).ok_or(CUT_SHORT)
    }
}

const LONGEST: usize = 15;
/// The most bits that index the first table of a code.
const ROOT: u32 = 9;

/// What the next bits say: a symbol, and how many of them stand for it.
#[derive(Clone, Copy, Default)]
struct Entry {
    value: u16,
    bits: u8,
    /// Not zero for codes that go on in a table of their own: how many bits
    /// more index it. `value` is then where it is among those tables.
    more: u8,
}

/// The first table of a code, whose length is a power of two, and those that it
/// leads to.
type Code<'a> = (&'a [Entry], &'a [Entry]);

/// Reads a symbol, up to 15 bits that are ready.
#[inline(always)]
fn symbol((first, others): Code<'_>, bits: &mut Bits<'_>) -> usize {
    let next = bits.window as usize;
    let mut entry = first[next & (first.len() - 1)];
    if entry.more != 0 {
        let index = (next >> ROOT) & ((1 << entry.more) - 1);
        entry = others[usize::from(entry.value) + index];
    }
    bits.take(entry.bits.into());
    entry.value.into()
}

/// Where the tables of a code begin, and how long the first is.
#[derive(Clone, Copy)]
struct Place {
    start: usize,
    len: usize,
}

/// The tables of a picture's codes, one after the other. None is longer than
/// its code needs, as a file can have codes by the hundred thousand.
#[derive(Default)]
struct Tables {
    entries: Vec<Entry>,
    /// How long the code of each symbol is that is being read.
    lengths: Vec<u8>,
    /// Its symbols, the ones with short codes first.
    sorted: Vec<u16>,
}

impl Tables {
    fn code(&self, place: Place) -> Code<'_> {
        self.entries[place.start..].split_at(place.len)
    }

    /// Adds the code of a single symbol, for which nothing has to be written.
    fn add_only(&mut self, value: u16) -> Place {
        let start = self.entries.len();
        self.entries.push(Entry {
            value,
            ..Entry::default()
        });
        Place { start, len: 1 }
    }

    /// Adds the code that `lengths` tell of, zero for a symbol without one.
    fn add(&mut self) -> Result<Place> {
        let mut left = [0u16; LONGEST + 1];
        for length in &self.lengths {
            left[usize::from(*length)] += 1;
        }
        left[0] = 0;
        let mut places = left;
        for length in 1..=LONGEST {
            places[length] += places[length - 1];
        }
        self.sorted.clear();
        self.sorted.resize(places[LONGEST].into(), 0);
        for (symbol, length) in self.lengths.iter().enumerate().rev() {
            if *length != 0 {
                let place = &mut places[usize::from(*length)];
                *place -= 1;
                self.sorted[usize::from(*place)] = symbol as u16;
            }
        }

        match *self.sorted {
            [] => return Err(BAD_CODE),
            [only] => return Ok(self.add_only(only)),
            _ => {}
        }
        let longest = left.iter().rposition(|count| *count > 0).unwrap_or(0) as u32;
        let root = longest.min(ROOT);
        let start = self.entries.len();
        let others = start + (1 << root);
        self.entries.resize(others, Entry::default());

        let (mut code, mut free) = (0u32, 1);
        let mut symbols = self.sorted.iter();
        // The table for the long codes that begin alike.
        let (mut alike, mut table, mut more) = (u32::MAX, 0, 0);
        for length in 1..=LONGEST as u32 {
            code <<= 1;
            free = free * 2 - i32::from(left[length as usize]);
            if free < 0 {
                return Err(BAD_CODE);
            }
            if length <= root {
                // What the bits so far say, they say whatever the next one is.
                let half = 1 << (length - 1);
                self.entries.copy_within(start..start + half, start + half);
            }
            for value in symbols.by_ref().take(left[length as usize].into()) {
                // The highest bit of a code comes first.
                let index = code.reverse_bits() >> (32 - length);
                code += 1;
                let entry = Entry {
                    value: *value,
                    bits: length as u8,
                    more: 0,
                };
                if length <= ROOT {
                    self.entries[start + index as usize] = entry;
                    continue;
                }
                let first = index % (1 << ROOT);
                if first != alike {
                    // As large as those codes need it.
                    more = length - ROOT;
                    let mut open = 1 << more;
                    while ROOT + more < LONGEST as u32 {
                        open -= i32::from(left[(ROOT + more) as usize]);
                        if open <= 0 {
                            break;
                        }
                        (more, open) = (more + 1, open * 2);
                    }
                    (alike, table) = (first, self.entries.len());
                    self.entries.resize(table + (1 << more), Entry::default());
                    self.entries[start + first as usize] = Entry {
                        value: (table - others) as u16,
                        bits: 0,
                        more: more as u8,
                    };
                }
                let same = (index >> ROOT..1 << more).step_by(1 << (length - ROOT));
                for index in same {
                    self.entries[table + index as usize] = entry;
                }
                left[length as usize] -= 1;
            }
        }
        if free != 0 {
            return Err(BAD_CODE);
        }
        Ok(Place {
            start,
            len: 1 << root,
        })
    }

    /// Reads a code for so many symbols.
    fn read(&mut self, bits: &mut Bits<'_>, symbols: usize) -> Result<Place> {
        self.lengths.clear();
        self.lengths.resize(symbols, 0);
        if bits.flag() {
            let two = bits.flag();
            let wide = bits.flag();
            let first = bits.read(if wide { 8 } else { 1 });
            if !two && first < symbols {
                return Ok(self.add_only(first as u16));
            }
            *self.lengths.get_mut(first).ok_or(BAD_CODE)? = 1;
            *self.lengths.get_mut(bits.read(8)).ok_or(BAD_CODE)? = 1;
            return self.add();
        }

        // How long the codes are is written in a code too.
        const ORDER: [u8; 19] = [
            17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
        ];
        self.lengths.truncate(ORDER.len());
        let count = 4 + bits.read(4);
        for place in &ORDER[..count] {
            self.lengths[usize::from(*place)] = bits.read(3) as u8;
        }
        let of_lengths = self.add()?;
        let mut written = symbols;
        if bits.flag() {
            let count = 2 + 2 * bits.read(3) as u32;
            written = 2 + bits.read(count);
        }
        if written > symbols {
            return Err(BAD_CODE);
        }
        self.lengths.clear();
        let mut last = 8;
        while self.lengths.len() < symbols && written > 0 {
            written -= 1;
            bits.fill();
            let symbol = symbol(self.code(of_lengths), bits);
            let (length, times) = match symbol {
                0..16 => (symbol as u8, 1),
                16 => (last, 3 + bits.take(2)),
                17 => (0, 3 + bits.take(3)),
                _ => (0, 11 + bits.take(7)),
            };
            if length != 0 {
                last = length;
            }
            self.lengths.resize(self.lengths.len() + times, length);
        }
        if self.lengths.len() > symbols {
            return Err(BAD_CODE);
        }
        bits.check()?;
        self.entries.truncate(of_lengths.start);
        self.add()
    }
}

const LENGTHS: usize = 24;
const DISTANCES: usize = 40;

/// Whether four pixels are all like one.
#[inline(always)]
fn are(four: &[Pixel; 4], one: Pixel) -> bool {
    let [a, b]: [u64; 2] = bytemuck::cast(*four);
    let two: u64 = bytemuck::cast([one; 2]);
    (a ^ two) | (b ^ two) == 0
}

/// Colors lately seen, by a hash of theirs.
struct Cache {
    pixels: Vec<Pixel>,
    shift: u32,
}

impl Cache {
    fn read(bits: &mut Bits<'_>) -> Result<Self> {
        let count = if bits.flag() { bits.read(4) } else { 0 };
        if count > 11 {
            return Err("its cache of colors is too large");
        }
        Ok(Self {
            pixels: vec![[0; 4]; if count == 0 { 0 } else { 1 << count }],
            shift: 32 - count as u32,
        })
    }

    #[inline(always)]
    fn add(&mut self, pixel: Pixel) {
        let [r, g, b, a] = pixel;
        let hash = u32::from_be_bytes([a, r, g, b]).wrapping_mul(0x1e35_a7bd);
        self.pixels[(hash >> self.shift) as usize] = pixel;
    }

    /// Adds pixels that come after `last`, which was added too.
    fn add_all(&mut self, pixels: &[Pixel], mut last: Pixel) {
        let (fours, rest) = pixels.as_chunks::<4>();
        for four in fours {
            // Most of what is copied is of one color.
            if !are(four, last) {
                four.iter().for_each(|pixel| self.add(*pixel));
                last = four[3];
            }
        }
        rest.iter().for_each(|pixel| self.add(*pixel));
    }
}

/// Makes the pixels from `at` on like those from `distance` before it on.
fn copy(pixels: &mut [Pixel], at: usize, distance: usize) {
    let length = pixels.len() - at;
    if distance == 1 {
        let last = pixels[at - 1];
        pixels[at..].fill(last);
    } else if distance >= length {
        pixels.copy_within(at - distance..at - distance + length, at);
    } else {
        for at in at..pixels.len() {
            pixels[at] = pixels[at - distance];
        }
    }
}

/// The number that a prefix and the bits after it stand for.
#[inline(always)]
const fn number(prefix: usize, bits: &mut Bits<'_>) -> usize {
    if prefix < 4 {
        return prefix + 1;
    }
    let extra = (prefix as u32 - 2) / 2;
    ((2 + (prefix & 1)) << extra) + bits.take(extra) + 1
}

/// How many pixels back a distance leads in rows of `width`.
fn reach(distance: usize, width: usize) -> usize {
    /// Pixels nearby: how many rows up, and how far left of the eighth to the
    /// right.
    const NEAR: [u8; 120] = [
        0x18, 0x07, 0x17, 0x19, 0x28, 0x06, 0x27, 0x29, 0x16, 0x1a, 0x26, 0x2a, 0x38, 0x05, 0x37,
        0x39, 0x15, 0x1b, 0x36, 0x3a, 0x25, 0x2b, 0x48, 0x04, 0x47, 0x49, 0x14, 0x1c, 0x35, 0x3b,
        0x46, 0x4a, 0x24, 0x2c, 0x58, 0x45, 0x4b, 0x34, 0x3c, 0x03, 0x57, 0x59, 0x13, 0x1d, 0x56,
        0x5a, 0x23, 0x2d, 0x44, 0x4c, 0x55, 0x5b, 0x33, 0x3d, 0x68, 0x02, 0x67, 0x69, 0x12, 0x1e,
        0x66, 0x6a, 0x22, 0x2e, 0x54, 0x5c, 0x43, 0x4d, 0x65, 0x6b, 0x32, 0x3e, 0x78, 0x01, 0x77,
        0x79, 0x53, 0x5d, 0x11, 0x1f, 0x64, 0x6c, 0x42, 0x4e, 0x76, 0x7a, 0x21, 0x2f, 0x75, 0x7b,
        0x31, 0x3f, 0x63, 0x6d, 0x52, 0x5e, 0x00, 0x74, 0x7c, 0x41, 0x4f, 0x10, 0x20, 0x62, 0x6e,
        0x30, 0x73, 0x7d, 0x51, 0x5f, 0x40, 0x72, 0x7e, 0x61, 0x6f, 0x50, 0x71, 0x7f, 0x60, 0x70,
    ];
    let Some(near) = NEAR.get(distance - 1) else {
        return distance - NEAR.len();
    };
    let (up, left) = (usize::from(near >> 4), usize::from(near & 15));
    (up * width + 8).saturating_sub(left).max(1)
}

/// A picture in blocks that a pixel each of a smaller one tells about.
struct Blocks {
    /// The side of a block is two to the power of this.
    side: u32,
    across: usize,
    pixels: Vec<Pixel>,
}

impl Blocks {
    fn read(bits: &mut Bits<'_>, width: usize, height: usize) -> Result<Self> {
        let side = 2 + bits.read(3) as u32;
        let across = width.div_ceil(1 << side);
        let pixels = read_pixels(bits, across, height.div_ceil(1 << side), false)?;
        Ok(Self {
            side,
            across,
            pixels,
        })
    }

    /// Those that row `y` runs through.
    fn row(&self, y: usize) -> &[Pixel] {
        &self.pixels[(y >> self.side) * self.across..][..self.across]
    }
}

/// Reads a picture. Only one that is not about another can have other codes in
/// each block.
fn read_pixels(
    bits: &mut Bits<'_>,
    width: usize,
    height: usize,
    is_main: bool,
) -> Result<Vec<Pixel>> {
    let mut cache = Cache::read(bits)?;
    let blocks = if is_main && bits.flag() {
        Some(Blocks::read(bits, width, height)?)
    } else {
        None
    };
    let blocks_in = blocks.iter().flat_map(|blocks| &blocks.pixels);
    let last = blocks_in.map(group_of).max().unwrap_or(0);
    // The codes a pixel is written in: one for a green, how many pixels to copy
    // or a place in the cache, then those for red, blue, alpha and a distance.
    let symbols = [256 + LENGTHS + cache.pixels.len(), 256, 256, 256, DISTANCES];
    let mut tables = Tables::default();
    let mut places = Vec::new();
    for symbols in std::iter::repeat_n(symbols, last + 1).flatten() {
        places.push(tables.read(bits, symbols)?);
    }
    let codes: Vec<_> = places.iter().map(|place| tables.code(*place)).collect();
    let groups = codes.as_chunks::<5>().0;

    let count = width * height;
    let mut pixels = vec![[0; 4]; count];
    let mut at = 0;
    while at < count {
        let to = (at + AT_ONCE).min(count);
        let blocks = blocks.as_ref();
        at = read_part(bits, &mut cache, blocks, groups, &mut pixels, width, at..to)?;
    }
    Ok(pixels)
}

/// How many pixels are read by one call. A browser runs code of its slow kind
/// at first, and changes to the fast kind only where a function is called anew.
const AT_ONCE: usize = 1 << 14;

fn group_of(block: &Pixel) -> usize {
    u16::from_be_bytes([block[0], block[1]]).into()
}

/// Reads the next pixels, and says how far it got: a copy may go on beyond.
#[inline(never)]
fn read_part(
    from: &mut Bits<'_>,
    cache: &mut Cache,
    blocks: Option<&Blocks>,
    groups: &[[Code<'_>; 5]],
    pixels: &mut [Pixel],
    width: usize,
    part: Range<usize>,
) -> Result<usize> {
    let bits = &mut from.clone();
    let count = pixels.len();
    let mut at = part.start;
    let (mut x, mut y) = (at % width, at / width);
    while at < part.end {
        let start = at;
        // As far as the group stays the same, unless a copy goes on beyond.
        let (group, end) = match blocks {
            Some(blocks) => {
                let block = x >> blocks.side;
                let end = ((block + 1) << blocks.side).min(width);
                (&groups[group_of(&blocks.row(y)[block])], at + end - x)
            }
            None => (&groups[0], part.end),
        };
        let [greens, reds, blues, alphas, distances] = *group;
        while at < end {
            bits.fill();
            let green = symbol(greens, bits);
            if let Some(place) = green.checked_sub(256 + LENGTHS) {
                pixels[at] = cache.pixels[place];
                at += 1;
            } else if let Some(prefix) = green.checked_sub(256) {
                let length = number(prefix, bits);
                let prefix = symbol(distances, bits);
                bits.fill();
                let distance = reach(number(prefix, bits), width);
                if distance > at || length > count - at {
                    return Err(BAD_COPY);
                }
                copy(&mut pixels[..at + length], at, distance);
                if distance != 1 && !cache.pixels.is_empty() {
                    cache.add_all(&pixels[at..at + length], pixels[at - 1]);
                }
                at += length;
            } else {
                let red = symbol(reds, bits);
                let blue = symbol(blues, bits);
                if bits.held < LONGEST as u32 {
                    bits.fill();
                }
                let alpha = symbol(alphas, bits);
                let pixel = [red as u8, green as u8, blue as u8, alpha as u8];
                pixels[at] = pixel;
                if !cache.pixels.is_empty() {
                    cache.add(pixel);
                }
                at += 1;
            }
        }
        x += at - start;
        while x >= width {
            (x, y) = (x - width, y + 1);
        }
        bits.check()?;
    }
    *from = *bits;
    Ok(at)
}

/// What was done to a picture so that it takes less, to be undone.
enum Transform {
    /// Each pixel is how far it is from what those before it suggest.
    Predict(Blocks),
    /// Red lacks a part of green, and blue parts of green and red.
    Color(Blocks),
    /// Red and blue lack all of green.
    Green,
    /// Green is which of these colors a pixel is, or two to the power of
    /// `packed` pixels in one.
    Index { colors: Vec<Pixel>, packed: u32 },
}

// The numbers below are of two pixels, or of one and nothing.
const EVEN: u64 = 0x00ff_00ff_00ff_00ff;

/// The sum of pixels, each channel by itself.
#[inline(always)]
const fn sum(a: u64, b: u64) -> u64 {
    (((a & EVEN) + (b & EVEN)) & EVEN) | ((a & !EVEN).wrapping_add(b & !EVEN) & !EVEN)
}

/// Halfway between pixels, each channel by itself.
#[inline(always)]
const fn mean(a: u64, b: u64) -> u64 {
    (a & b) + (((a ^ b) & 0xfefe_fefe_fefe_fefe) >> 1)
}

/// Adds a pixel and makes that the last one.
#[inline(always)]
fn go_on(pixel: &mut Pixel, last: &mut Pixel, guess: u64) {
    let pixel_of = |pixel: Pixel| u64::from(u32::from_le_bytes(pixel));
    *last = (sum(pixel_of(*pixel), guess) as u32).to_le_bytes();
    *pixel = *last;
}

/// Undoes the guess that each pixel of `row` is like the one left of it.
fn run_on(row: &mut [Pixel], mut left: Pixel) {
    for four in row.chunks_mut(4) {
        match four.as_mut_array() {
            Some(four) if are(four, [0; 4]) => *four = [left; 4],
            _ => {
                for pixel in four {
                    let guess = u32::from_le_bytes(left);
                    go_on(pixel, &mut left, guess.into());
                }
            }
        }
    }
}

/// Undoes a guess in the pixels of `row` from the one left of each and the
/// three above it, where `above` are those a row up from one further left on.
#[inline(always)]
fn guess(row: &mut [Pixel], above: &[Pixel], mut left: Pixel, of: impl Fn(u64, [u64; 3]) -> u64) {
    let one = |pixel: &mut Pixel, above: &[Pixel; 3], left: &mut Pixel| {
        let [l, tl, t, tr] = [*left, above[0], above[1], above[2]].map(u32::from_le_bytes);
        go_on(pixel, left, of(l.into(), [tl, t, tr].map(u64::from)));
    };
    for (k, four) in row.chunks_mut(4).enumerate() {
        let above = &above[4 * k..];
        // Most of a picture is of one color, which every guess gets right.
        if let (Some(all), Some((near, [a, b, ..]))) =
            (four.as_mut_array(), above.split_first_chunk())
            && are(all, [0; 4])
            && are(near, left)
            && [*a, *b] == [left; 2]
        {
            *all = [left; 4];
            continue;
        }
        for (pixel, above) in four.iter_mut().zip(above.array_windows()) {
            one(pixel, above, &mut left);
        }
    }
}

/// The same for a guess from the three above only.
#[inline(always)]
fn guess_from_above(row: &mut [Pixel], above: &[Pixel], of: impl Fn([u64; 3]) -> u64) {
    let from = |k: usize| above[k..][..row.len()].as_chunks::<2>();
    let ((tl, tl_last), (t, t_last), (tr, tr_last)) = (from(0), from(1), from(2));
    let sum = |two: [Pixel; 2], above: [[Pixel; 2]; 3]| -> [Pixel; 2] {
        let above = above.map(bytemuck::cast);
        bytemuck::cast(sum(bytemuck::cast(two), of(above)))
    };
    let (twos, last) = row.as_chunks_mut::<2>();
    for (((two, tl), t), tr) in twos.iter_mut().zip(tl).zip(t).zip(tr) {
        *two = sum(*two, [*tl, *t, *tr]);
    }
    if let ([last], [tl], [t], [tr]) = (last, tl_last, t_last, tr_last) {
        [*last, _] = sum([*last; 2], [[*tl; 2], [*t; 2], [*tr; 2]]);
    }
}

/// `of` for each channel of three pixels, no less than 0 and no more than 255.
#[inline(always)]
fn channels(a: u64, b: u64, c: u64, of: impl Fn(i32, i32, i32) -> i32) -> u64 {
    let [a, b, c] = [a, b, c].map(|pixel| (pixel as u32).to_le_bytes());
    let of = |k: usize| of(a[k].into(), b[k].into(), c[k].into()).clamp(0, 255) as u8;
    u32::from_le_bytes([of(0), of(1), of(2), of(3)]).into()
}

/// How far apart two pixels are.
#[inline(always)]
fn apart(a: u64, b: u64) -> u32 {
    let (a, b) = (a.to_le_bytes(), b.to_le_bytes());
    (0..4).map(|k| u32::from(a[k].abs_diff(b[k]))).sum()
}

/// Undoes the guesses in the row that begins at `start`, those before it done.
fn unguess(blocks: &Blocks, pixels: &mut [Pixel], start: usize, width: usize) {
    if start == 0 {
        return run_on(&mut pixels[..width], [0, 0, 0, 255]);
    }
    let up = pixels[start - width];
    run_on(&mut pixels[start..=start], up);
    for (block, [_, mode, ..]) in blocks.row(start / width).iter().enumerate() {
        let from = (block << blocks.side).max(1);
        let to = ((block + 1) << blocks.side).min(width);
        if from >= to {
            continue;
        }
        let (done, row) = pixels.split_at_mut(start + from);
        // The last pixel of a row has the first one of the same row at its
        // upper right.
        let (left, above) = (done[done.len() - 1], &done[done.len() - width - 1..]);
        let row = &mut row[..to - from];
        match mode {
            1 => run_on(row, left),
            2 => guess_from_above(row, above, |[_, t, _]| t),
            3 => guess_from_above(row, above, |[_, _, tr]| tr),
            4 => guess_from_above(row, above, |[tl, ..]| tl),
            5 => guess(row, above, left, |l, [_, t, tr]| mean(mean(l, tr), t)),
            6 => guess(row, above, left, |l, [tl, ..]| mean(l, tl)),
            7 => guess(row, above, left, |l, [_, t, _]| mean(l, t)),
            8 => guess_from_above(row, above, |[tl, t, _]| mean(tl, t)),
            9 => guess_from_above(row, above, |[_, t, tr]| mean(t, tr)),
            10 => guess(row, above, left, |l, [tl, t, tr]| {
                mean(mean(l, tl), mean(t, tr))
            }),
            11 => guess(row, above, left, |l, [tl, t, _]| {
                if apart(t, tl) < apart(l, tl) { l } else { t }
            }),
            12 => guess(row, above, left, |l, [tl, t, _]| {
                channels(l, t, tl, |l, t, tl| l + t - tl)
            }),
            13 => guess(row, above, left, |l, [tl, t, _]| {
                channels(mean(l, t), tl, 0, |mean, tl, _| mean + (mean - tl) / 2)
            }),
            _ => guess_from_above(row, above, |_| 0xff00_0000_ff00_0000),
        }
    }
}

fn uncolor(blocks: &Blocks, row: &mut [Pixel], y: usize) {
    const EVEN: u32 = 0x00ff_00ff;
    let part = |of: u32, share: i32| (i32::from(of as i8) * share) >> 5;
    for (pixels, block) in row.chunks_mut(1 << blocks.side).zip(blocks.row(y)) {
        let [red_to_blue, green_to_blue, green_to_red, _] =
            block.map(|share| i32::from(share as i8));
        let all = |pixels: &mut [Pixel]| {
            for pixel in pixels {
                let old = u32::from_le_bytes(*pixel);
                let green = old >> 8;
                let red = old.wrapping_add_signed(part(green, green_to_red)) & 255;
                let more = part(green, green_to_blue) + part(red, red_to_blue);
                let blue = (old >> 16).wrapping_add_signed(more) & 255;
                *pixel = ((old & !EVEN) | red | (blue << 16)).to_le_bytes();
            }
        };
        let (fours, rest) = pixels.as_chunks_mut::<4>();
        let is_still = |four: &[Pixel; 4]| are(four, [0; 4]);
        for run in fours.chunk_by_mut(|a, b| is_still(a) == is_still(b)) {
            if !is_still(&run[0]) {
                all(run.as_flattened_mut());
            }
        }
        all(rest);
    }
}

fn ungreen(row: &mut [Pixel]) {
    let two = |two: [Pixel; 2]| -> [Pixel; 2] {
        let old: u64 = bytemuck::cast(two);
        let green = (old >> 8) & 0xff_0000_00ff;
        let red_and_blue = (old & EVEN) + (green | (green << 16));
        bytemuck::cast((old & !EVEN) | (red_and_blue & EVEN))
    };
    let (twos, last) = row.as_chunks_mut::<2>();
    for each in twos {
        *each = two(*each);
    }
    if let [last] = last {
        [*last, _] = two([*last; 2]);
    }
}

/// Undoes what does not change how many pixels there are, last things first.
/// Row by row, so that each is still in the cache for the next thing.
fn undo(transforms: &[Transform], pixels: &mut [Pixel], width: usize) {
    for y in 0..pixels.len() / width {
        undo_row(transforms, pixels, width, y);
    }
}

/// Called for each row, for the reason [`AT_ONCE`] gives.
#[inline(never)]
fn undo_row(transforms: &[Transform], pixels: &mut [Pixel], width: usize, y: usize) {
    let each = |transforms: &[Transform], row: &mut [Pixel], y: usize| {
        for transform in transforms.iter().rev() {
            match transform {
                Transform::Color(blocks) => uncolor(blocks, row, y),
                Transform::Green => ungreen(row),
                _ => {}
            }
        }
    };
    let guess = transforms
        .iter()
        .position(|transform| matches!(transform, Transform::Predict(_)));
    let (after, before) = guess.map_or((&[][..], transforms), |at| {
        (&transforms[..at], &transforms[at + 1..])
    });
    let start = y * width;
    each(before, &mut pixels[start..start + width], y);
    if let Some(Transform::Predict(blocks)) = guess.map(|at| &transforms[at]) {
        unguess(blocks, pixels, start, width);
        // The next row's guesses are from this one as it is now.
        if y > 0 {
            each(after, &mut pixels[start - width..start], y - 1);
        }
        if start + width == pixels.len() {
            each(after, &mut pixels[start..], y);
        }
    }
}

/// Bytes before the picture itself.
pub const HEAD: usize = 5;

/// The width and height of a picture, and whether it has any alpha.
pub fn head(data: &[u8]) -> Result<(u32, u32, bool)> {
    let Some([0x2f, about @ ..]) = data.first_chunk::<HEAD>() else {
        return Err("it does not begin as a VP8L does");
    };
    let about = u32::from_le_bytes(*about);
    if about >> 29 != 0 {
        return Err("it is of a version there is not");
    }
    let side = |from: u32| ((about >> from) & 0x3fff) + 1;
    Ok((side(0), side(14), about >> 28 & 1 != 0))
}

/// Reads what follows the head.
pub fn read(data: &[u8], width: usize, height: usize) -> Result<Vec<Pixel>> {
    let bits = &mut Bits::new(data);
    let mut across = width;
    let mut transforms = Vec::new();
    let mut seen = [false; 4];
    while bits.flag() {
        let kind = bits.read(2);
        if std::mem::replace(&mut seen[kind], true) {
            return Err("it is transformed twice in the same way");
        }
        transforms.push(match kind {
            0 => Transform::Predict(Blocks::read(bits, across, height)?),
            1 => Transform::Color(Blocks::read(bits, across, height)?),
            2 => Transform::Green,
            _ => {
                let count = bits.read(8) + 1;
                let mut colors = read_pixels(bits, count, 1, false)?;
                run_on(&mut colors, [0; 4]);
                colors.resize(256, [0; 4]);
                let packed = match count {
                    0..=2 => 3,
                    3..=4 => 2,
                    5..=16 => 1,
                    _ => 0,
                };
                across = across.div_ceil(1 << packed);
                Transform::Index { colors, packed }
            }
        });
    }

    let mut pixels = read_pixels(bits, across, height, true)?;
    let mut rest = &transforms[..];
    while let Some(at) = rest
        .iter()
        .rposition(|t| matches!(t, Transform::Index { .. }))
    {
        undo(&rest[at + 1..], &mut pixels, across);
        if let Transform::Index { colors, packed } = &rest[at] {
            // From the end on, where no pixel is written over before its turn.
            pixels.resize(width * height, [0; 4]);
            let size = 8 >> packed;
            for y in (0..height).rev() {
                for x in (0..width).rev() {
                    let [_, green, ..] = pixels[y * across + (x >> packed)];
                    let place = (x & ((1 << packed) - 1)) as u32 * size;
                    let index = (u32::from(green) >> place) & ((1 << size) - 1);
                    pixels[y * width + x] = colors[index as usize];
                }
            }
        }
        (rest, across) = (&rest[..at], width);
    }
    undo(rest, &mut pixels, across);
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_takes_the_room_it_needs() {
        // One of the symbol 1, then one of 0 and 3.
        let bits = &mut Bits::new(&[0b0011_1001, 0b0000_0011]);
        let mut tables = Tables::default();
        for symbols in [&[1][..], &[0, 3]] {
            let place = tables.read(bits, 256).unwrap();
            assert_eq!(tables.entries.len(), place.start + symbols.len());
            let (first, _) = tables.code(place);
            assert!(first.iter().map(|entry| &entry.value).eq(symbols));
        }
    }
}
