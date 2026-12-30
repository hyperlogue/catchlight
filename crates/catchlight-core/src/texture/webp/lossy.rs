//! Reads the lossy kind, VP8, of which a WebP holds a single key frame.

use super::tables::{BLOCK_MODES, COEFFICIENT_UPDATES, COEFFICIENTS, STEPS};
use super::{CUT_SHORT, Pixel, Result};

/// Bits that each have a chance of their own, in 256, to be zero.
#[derive(Clone, Copy)]
struct Bools<'a> {
    rest: &'a [u8],
    /// What tells the bits, from the highest of its own on.
    window: u64,
    /// How many bits of `window` there are, less the 8 that the next bit is
    /// read from.
    held: i32,
    range: u32,
    /// Bytes taken from past the end, where there are only zeros.
    past: i32,
}

impl<'a> Bools<'a> {
    const fn new(rest: &'a [u8]) -> Self {
        Self {
            rest,
            window: 0,
            held: -8,
            range: 255,
            past: 0,
        }
    }

    #[inline(always)]
    fn fill(&mut self) {
        if let Some(eight) = self.rest.first_chunk() {
            // Bits past the 64th come again with the next eight bytes.
            self.window |= u64::from_be_bytes(*eight) >> (self.held + 8);
            let bytes = (56 - self.held) / 8;
            self.rest = &self.rest[bytes as usize..];
            self.held += bytes * 8;
        } else {
            // By value, which leaves the fields in registers.
            *self = self.filled_near_end();
        }
    }

    #[cold]
    #[inline(never)]
    fn filled_near_end(mut self) -> Self {
        while self.held < 0 {
            let byte = self.rest.split_off_first();
            self.past += i32::from(byte.is_none());
            self.window |= u64::from(byte.copied().unwrap_or(0)) << (48 - self.held);
            self.held += 8;
        }
        self
    }

    #[inline(always)]
    fn bit(&mut self, chance: u8) -> bool {
        if self.held < 0 {
            self.fill();
        }
        let split = 1 + (((self.range - 1) * u32::from(chance)) >> 8);
        let start = u64::from(split) << 56;
        let bit = self.window >= start;
        if bit {
            self.range -= split;
            self.window -= start;
        } else {
            self.range = split;
        }
        let shift = self.range.leading_zeros() - 24;
        self.range <<= shift;
        self.window <<= shift;
        self.held -= shift as i32;
        bit
    }

    /// `size` or, if the next bit says so, less than nothing by as much.
    /// Without a branch, which would be a wrong guess every other time.
    #[inline(always)]
    fn with_sign(&mut self, size: i32) -> i32 {
        if self.held < 0 {
            self.fill();
        }
        let split = self.range.div_ceil(2);
        let start = u64::from(split) << 56;
        let bit = self.window >= start;
        self.window = (self.window - if bit { start } else { 0 }) << 1;
        self.range = (if bit { self.range - split } else { split }) << 1;
        self.held -= 1;
        if bit { -size } else { size }
    }

    /// The same as `bit`, where there are few to read.
    fn rare(&mut self, chance: u8) -> bool {
        self.bit(chance)
    }

    fn flag(&mut self) -> bool {
        self.rare(128)
    }

    fn number(&mut self, bits: u32) -> i32 {
        (0..bits).fold(0, |number, _| number * 2 + i32::from(self.flag()))
    }

    fn signed(&mut self, bits: u32) -> i32 {
        let number = self.number(bits);
        if self.flag() { -number } else { number }
    }

    /// A number that is only there after a flag.
    fn optional(&mut self, bits: u32) -> Option<i32> {
        self.flag().then(|| self.signed(bits))
    }

    const fn is_over(&self) -> bool {
        self.past * 8 > self.held + 8
    }
}

/// How the pixels of a block go on from those around it, in the order of the
/// standard, which calls them DC, TM, VE, HE, LD, RD, VR, VL, HD and HU. The
/// first four are also how whole blocks of 16 by 16 pixels do.
mod mode {
    pub const MEAN: u8 = 0;
    pub const SLOPE: u8 = 1;
    pub const DOWN: u8 = 2;
    pub const RIGHT: u8 = 3;
    pub const DOWN_LEFT: u8 = 4;
    pub const DOWN_RIGHT: u8 = 5;
    pub const DOWN_AND_RIGHT: u8 = 6;
    pub const DOWN_AND_LEFT: u8 = 7;
    pub const RIGHT_AND_DOWN: u8 = 8;
    pub const RIGHT_AND_UP: u8 = 9;
}

/// What the parts of a picture can have for themselves.
#[derive(Clone, Copy, Default)]
struct Segment {
    /// What the first coefficient of a block counts, and what the others do:
    /// of luma, of the means of luma, and of chroma.
    luma: [i32; 2],
    means: [i32; 2],
    chroma: [i32; 2],
    /// How much the edges of blocks are smoothed, and of those cut in 16.
    smoothing: [i32; 2],
}

/// The chances of the questions about a coefficient, by how large the one
/// before was, and by where in its block it is.
type Chances = [[[u8; 16]; 4]; 17];

struct Head {
    segments: [Segment; 4],
    /// The chances that tell a block's segment, if each block says it.
    segment: Option<[u8; 3]>,
    simple: bool,
    sharpness: i32,
    /// By the kind of block.
    chances: [Chances; 4],
    /// The chance that a block has coefficients, if each block says it.
    full: Option<u8>,
}

/// Reads what comes before the blocks, and how many parts the coefficients are
/// in.
fn read_head(bools: &mut Bools<'_>) -> (Head, usize) {
    // Two flags about colors that decoders do not look at.
    bools.number(2);
    let mut relative = false;
    let (mut quality, mut level) = ([0; 4], [0; 4]);
    let mut segment = None;
    let segmented = bools.flag();
    if segmented {
        let told_by_block = bools.flag();
        if bools.flag() {
            relative = !bools.flag();
            quality = quality.map(|_| bools.optional(7).unwrap_or(0));
            level = level.map(|_| bools.optional(6).unwrap_or(0));
        }
        if told_by_block {
            segment = Some([0; 3].map(|_| {
                if bools.flag() {
                    bools.number(8) as u8
                } else {
                    255
                }
            }));
        }
    }
    let simple = bools.flag();
    let base_level = bools.number(6);
    let sharpness = bools.number(3);
    let (mut of_frame, mut of_mode) = ([0; 4], [0; 4]);
    let adjusted = bools.flag();
    if adjusted && bools.flag() {
        of_frame = of_frame.map(|_| bools.optional(6).unwrap_or(0));
        of_mode = of_mode.map(|_| bools.optional(6).unwrap_or(0));
    }
    let parts = 1 << bools.number(2);

    let base = bools.number(7);
    let [
        luma_first,
        means_first,
        means_rest,
        chroma_first,
        chroma_rest,
    ] = [0; 5].map(|_| bools.optional(4).unwrap_or(0));
    let segments = std::array::from_fn(|k| {
        let quality = match (segmented, relative) {
            (false, _) => base,
            (true, false) => quality[k],
            (true, true) => base + quality[k],
        };
        let step = |rest: usize, more: i32| STEPS[rest][(quality + more).clamp(0, 127) as usize];
        let step = |rest, more| i32::from(step(rest, more));
        let level = match (segmented, relative) {
            (false, _) => base_level,
            (true, false) => level[k],
            (true, true) => base_level + level[k],
        };
        let level = |more: i32| {
            let more = if adjusted { of_frame[0] + more } else { 0 };
            (level + more).clamp(0, 63)
        };
        Segment {
            luma: [step(0, luma_first), step(1, 0)],
            means: [
                step(0, means_first) * 2,
                (step(1, means_rest) * 155 / 100).max(8),
            ],
            chroma: [step(0, chroma_first).min(132), step(1, chroma_rest)],
            // None in the whole picture is none in its parts too.
            smoothing: if base_level == 0 {
                [0; 2]
            } else {
                [level(0), level(of_mode[0])]
            },
        }
    });

    // Whether the next picture keeps the chances: there is none.
    bools.flag();
    let mut chances = COEFFICIENTS;
    let updates = COEFFICIENT_UPDATES.as_flattened().as_flattened();
    let all = chances.as_flattened_mut().as_flattened_mut();
    for (chance, update) in all.iter_mut().flatten().zip(updates.iter().flatten()) {
        if bools.rare(*update) {
            *chance = bools.number(8) as u8;
        }
    }
    let chances = chances.map(|kind| {
        const BANDS: [usize; 17] = [0, 1, 2, 3, 6, 4, 5, 6, 6, 6, 6, 6, 6, 6, 6, 7, 0];
        BANDS.map(|band| {
            let mut all = [[0; 16]; 4];
            for (all, some) in all.iter_mut().zip(kind[band]) {
                all[..some.len()].copy_from_slice(&some);
            }
            all
        })
    });
    let full = bools.flag().then(|| bools.number(8) as u8);
    let head = Head {
        segments,
        segment,
        simple,
        sharpness,
        chances,
        full,
    };
    (head, parts)
}

/// Reads how a small block goes on from those around it.
fn read_mode(bools: &mut Bools<'_>, above: u8, left: u8) -> u8 {
    /// Where each answer to a question leads: to another two, or to a mode,
    /// here as less than nothing by one more than it is.
    const NEXT: [[i8; 2]; 9] = {
        const fn is(mode: u8) -> i8 {
            -1 - mode as i8
        }
        [
            [is(mode::MEAN), 1],
            [is(mode::SLOPE), 2],
            [is(mode::DOWN), 3],
            [4, 6],
            [is(mode::RIGHT), 5],
            [is(mode::DOWN_RIGHT), is(mode::DOWN_AND_RIGHT)],
            [is(mode::DOWN_LEFT), 7],
            [is(mode::DOWN_AND_LEFT), 8],
            [is(mode::RIGHT_AND_DOWN), is(mode::RIGHT_AND_UP)],
        ]
    };
    let chances = &BLOCK_MODES[usize::from(above)][usize::from(left)];
    let mut at = 0;
    while let Ok(question) = usize::try_from(at) {
        at = NEXT[question][usize::from(bools.bit(chances[question]))];
    }
    (-1 - at) as u8
}

/// How a block of 16 by 16 pixels is written.
#[derive(Clone, Copy, Default)]
struct Block {
    segment: usize,
    empty: bool,
    /// Whether it is cut in 16, each with a mode of its own.
    cut: bool,
    luma: [[u8; 4]; 4],
    chroma: u8,
}

/// Reads how a block is written, where `above` and `left` are the modes of the
/// small blocks next to it.
fn read_block(
    bools: &mut Bools<'_>,
    head: &Head,
    above: &mut [u8; 4],
    left: &mut [u8; 4],
) -> Block {
    let segment = head.segment.map_or(0, |[pair, low, high]| {
        if bools.rare(pair) {
            2 + usize::from(bools.rare(high))
        } else {
            bools.rare(low).into()
        }
    });
    let empty = head.full.is_some_and(|chance| bools.rare(chance));
    let cut = !bools.rare(145);
    let mut luma = [[0; 4]; 4];
    if cut {
        for (row, left) in luma.iter_mut().zip(left) {
            for (mode, above) in row.iter_mut().zip(&mut *above) {
                *mode = read_mode(bools, *above, *left);
                (*above, *left) = (*mode, *mode);
            }
        }
    } else {
        let mode = match bools.rare(156) {
            false if bools.rare(163) => mode::DOWN,
            false => mode::MEAN,
            true if bools.rare(128) => mode::SLOPE,
            true => mode::RIGHT,
        };
        luma = [[mode; 4]; 4];
        (*above, *left) = ([mode; 4], [mode; 4]);
    }
    let chroma = if !bools.rare(142) {
        mode::MEAN
    } else if !bools.rare(114) {
        mode::DOWN
    } else if bools.rare(183) {
        mode::SLOPE
    } else {
        mode::RIGHT
    };
    Block {
        segment,
        empty,
        cut,
        luma,
        chroma,
    }
}

/// Reads the coefficients of a small block from the one at `first` on. Where
/// they end.
fn read_coefficients(
    from: &mut Bools<'_>,
    chances: &Chances,
    before: usize,
    first: usize,
    steps: [i32; 2],
    into: &mut [i16; 16],
) -> usize {
    const PLACES: [u8; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];
    let of = |at: usize, before: usize| &chances[at][before % 4];
    let mut bools = *from;
    let mut at = first;
    let mut chance = of(at, before);
    let end = loop {
        if at == 16 || !bools.bit(chance[0]) {
            break at;
        }
        while at < 16 && !bools.bit(chance[1]) {
            at += 1;
            chance = of(at, 0);
        }
        if at == 16 {
            break at;
        }
        let (size, class) = if bools.bit(chance[2]) {
            (read_large(&mut bools, chance), 2)
        } else {
            (1, 1)
        };
        let step = steps[usize::from(at > 0)];
        into[usize::from(PLACES[at] % 16)] = (bools.with_sign(size) * step) as i16;
        at += 1;
        chance = of(at, class);
    };
    *from = bools;
    end
}

/// Reads a coefficient that is larger than one.
#[inline(always)]
fn read_large(bools: &mut Bools<'_>, chance: &[u8; 16]) -> i32 {
    /// The chances of the bits of what a coefficient is more than the least of
    /// its class.
    const CLASSES: [&[u8]; 6] = [
        &[159],
        &[165, 145],
        &[173, 148, 140],
        &[176, 155, 140, 135],
        &[180, 157, 141, 134, 130],
        &[254, 254, 243, 230, 196, 177, 153, 140, 133, 130, 129],
    ];
    if !bools.bit(chance[3]) {
        return if bools.bit(chance[4]) {
            3 + i32::from(bools.bit(chance[5]))
        } else {
            2
        };
    }
    let class = if bools.bit(chance[6]) {
        let high = usize::from(bools.bit(chance[8]));
        2 + 2 * high + usize::from(bools.bit(chance[9 + high]))
    } else {
        usize::from(bools.bit(chance[7]))
    };
    let bits = CLASSES[class].iter();
    let more = bits.fold(0, |more, chance| more * 2 + i32::from(bools.bit(*chance)));
    3 + (2 << class) + more
}

/// Turns the means of 16 blocks back from coefficients.
fn untransform_means(from: &[i16; 16]) -> [i16; 16] {
    let four = |[a, b, c, d]: [i32; 4]| {
        let (ad, bc, cb, da) = (a + d, b + c, b - c, a - d);
        [ad + bc, da + cb, ad - bc, da - cb]
    };
    let mut rows = [[0; 4]; 4];
    for k in 0..4 {
        let column = four([0, 4, 8, 12].map(|row| i32::from(from[row + k])));
        for (row, value) in rows.iter_mut().zip(column) {
            row[k] = value;
        }
    }
    let mut out = [0; 16];
    for (out, row) in out.as_chunks_mut::<4>().0.iter_mut().zip(rows) {
        *out = four(row).map(|value| ((value + 3) >> 3) as i16);
    }
    out
}

/// A block being drawn: 16 by 16 of luma, below that 8 by 8 of each chroma,
/// and to the left and above of all three the pixels next to them.
struct Canvas([[u8; 32]; 26]);

/// Where a plane begins in the canvas: its row, and its column.
const LUMA: (usize, usize) = (1, 8);
const CHROMA: [(usize, usize); 2] = [(18, 8), (18, 24)];

impl Canvas {
    /// Makes a square of `N` pixels go on from those next to it, as far as
    /// there are any to the left and above.
    fn go_on<const N: usize>(&mut self, (top, start): (usize, usize), mode: u8, near: [bool; 2]) {
        let mut above = [0; N];
        above.copy_from_slice(&self.0[top - 1][start..start + N]);
        let corner = i32::from(self.0[top - 1][start - 1]);
        let rows = &mut self.0[top..top + N];
        let left: u32 = rows.iter().map(|row| u32::from(row[start - 1])).sum();
        let up: u32 = above.iter().map(|pixel| u32::from(*pixel)).sum();
        let size = N as u32;
        let mean = match near {
            [true, true] => (left + up + size) / (2 * size),
            [true, false] => (left + size / 2) / size,
            [false, true] => (up + size / 2) / size,
            [false, false] => 128,
        } as u8;
        for row in rows {
            let left = row[start - 1];
            let mut pixels = above;
            match mode {
                mode::MEAN => pixels = [mean; N],
                mode::DOWN => {}
                mode::RIGHT => pixels = [left; N],
                _ => {
                    let more = i32::from(left) - corner;
                    for pixel in &mut pixels {
                        *pixel = (i32::from(*pixel) + more).clamp(0, 255) as u8;
                    }
                }
            }
            row[start..start + N].copy_from_slice(&pixels);
        }
    }

    /// Makes one of the small blocks of luma go on from the pixels next to it.
    fn go_on_small(&mut self, (top, start): (usize, usize), mode: u8) {
        // Up on the left, then along above, with both ends twice.
        let mut edge = [0; 15];
        for (k, pixel) in edge[1..5].iter_mut().enumerate() {
            *pixel = self.0[top + 3 - k][start - 1];
        }
        edge[5..14].copy_from_slice(&self.0[top - 1][start - 1..start + 8]);
        (edge[0], edge[14]) = (edge[1], edge[13]);
        let at = |k: usize| u32::from(edge[k]);
        // Between two of them, and around one.
        let two: [u8; 13] = std::array::from_fn(|k| (at(k + 1) + at(k + 2)).div_ceil(2) as u8);
        let three: [u8; 13] =
            std::array::from_fn(|k| ((at(k) + 2 * at(k + 1) + at(k + 2) + 2) / 4) as u8);
        let rows: [[u8; 4]; 4] = match mode {
            mode::MEAN => {
                let sum: u32 = (1..5).chain(6..10).map(at).sum();
                [[((sum + 4) / 8) as u8; 4]; 4]
            }
            mode::SLOPE => std::array::from_fn(|row| {
                let more = at(4 - row) as i32 - at(5) as i32;
                std::array::from_fn(|k| (at(6 + k) as i32 + more).clamp(0, 255) as u8)
            }),
            mode::DOWN => [std::array::from_fn(|k| three[5 + k]); 4],
            mode::RIGHT => std::array::from_fn(|row| [three[3 - row]; 4]),
            mode::DOWN_LEFT => {
                std::array::from_fn(|row| std::array::from_fn(|k| three[6 + row + k]))
            }
            mode::DOWN_RIGHT => {
                std::array::from_fn(|row| std::array::from_fn(|k| three[4 + k - row]))
            }
            mode::DOWN_AND_RIGHT => [
                [two[4], two[5], two[6], two[7]],
                [three[4], three[5], three[6], three[7]],
                [three[3], two[4], two[5], two[6]],
                [three[2], three[4], three[5], three[6]],
            ],
            mode::DOWN_AND_LEFT => [
                [two[5], two[6], two[7], two[8]],
                [three[6], three[7], three[8], three[9]],
                [two[6], two[7], two[8], three[10]],
                [three[7], three[8], three[9], three[11]],
            ],
            mode::RIGHT_AND_DOWN => {
                let along = [
                    two[0], three[1], two[1], three[2], two[2], three[3], two[3], three[4],
                    three[5], three[6],
                ];
                std::array::from_fn(|row| std::array::from_fn(|k| along[6 - 2 * row + k]))
            }
            _ => {
                let end = edge[1];
                let along = [
                    two[2], three[2], two[1], three[1], two[0], three[0], end, end, end, end,
                ];
                std::array::from_fn(|row| std::array::from_fn(|k| along[2 * row + k]))
            }
        };
        for (row, pixels) in self.0[top..].iter_mut().zip(rows) {
            row[start..start + 4].copy_from_slice(&pixels);
        }
    }

    /// Adds what the coefficients up to `end` stand for to a small block.
    fn add(&mut self, (top, start): (usize, usize), from: &[i16; 16], end: usize) {
        let rows = &mut self.0[top..top + 4];
        let four = |a: i32, b: i32, c: i32, d: i32| {
            // They only wrap around in a broken file.
            let more = |x: i32| x + (x.wrapping_mul(20091) >> 16);
            let less = |x: i32| x.wrapping_mul(35468) >> 16;
            let (even, odd) = ((a + c, a - c), (more(b) + less(d), less(b) - more(d)));
            [
                even.0 + odd.0,
                even.1 + odd.1,
                even.1 - odd.1,
                even.0 - odd.0,
            ]
        };
        let add = |row: &mut [u8; 32], more: [i32; 4]| {
            for (pixel, more) in row[start..start + 4].iter_mut().zip(more) {
                *pixel = (i32::from(*pixel) + (more >> 3)).clamp(0, 255) as u8;
            }
        };
        if end <= 1 {
            let more = [i32::from(from[0]) + 4; 4];
            rows.iter_mut().for_each(|row| add(row, more));
            return;
        }
        let mut turned = [[0; 4]; 4];
        for (k, out) in turned.iter_mut().enumerate() {
            let at = |row: usize| i32::from(from[4 * row + k]);
            *out = four(at(0), at(1), at(2), at(3));
        }
        for (k, row) in rows.iter_mut().enumerate() {
            let [a, b, c, d] = turned.map(|column| column[k]);
            add(row, four(a + 4, b, c, d));
        }
    }
}

struct Plane {
    pixels: Vec<u8>,
    across: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Only the pixels next to an edge change, of any kind.
    Simple,
    /// Between blocks.
    Outer,
    /// Within a block.
    Inner,
}

/// What still counts as one surface that an edge runs through.
#[derive(Clone, Copy)]
struct Limits {
    /// Of the step at the edge.
    edge: i32,
    /// Of those next to it.
    near: i32,
    /// Of those that leave the edge as sharp as it is further out.
    sharp: i32,
}

/// Smooths what an edge runs through between the middle two of eight pixels,
/// if it is one surface.
#[inline(always)]
fn smooth(pixels: [u8; 8], kind: Kind, limits: Limits) -> Option<[u8; 8]> {
    let clip = |value: i32| value.clamp(-128, 127);
    let apart = |a: i32, b: i32| (a - b).abs();
    let [p3, p2, p1, p0, q0, q1, q2, q3] = pixels.map(i32::from);
    if apart(p0, q0) * 2 + apart(p1, q1) / 2 > limits.edge {
        return None;
    }
    let far = apart(p3, p2)
        .max(apart(p2, p1))
        .max(apart(q3, q2))
        .max(apart(q2, q1));
    let near = apart(p1, p0).max(apart(q1, q0));
    if kind != Kind::Simple && far.max(near) > limits.near {
        return None;
    }
    let step = 3 * (q0 - p0);
    let outer = clip(p1 - q1);
    let sharp = near > limits.sharp;
    let [mut p2, mut p1, mut q1, mut q2] = [p2, p1, q1, q2];
    let (p, q);
    if kind == Kind::Outer && !sharp {
        let step = clip(outer + step);
        let [near, next, far] = [27, 18, 9].map(|share| clip((share * step + 63) >> 7));
        (p, q) = (near, near);
        (p1, q1) = (p1 + next, q1 - next);
        (p2, q2) = (p2 + far, q2 - far);
    } else {
        let is_soft = kind == Kind::Inner && !sharp;
        let step = clip(step + if is_soft { 0 } else { outer });
        (p, q) = (clip(step + 3) >> 3, clip(step + 4) >> 3);
        if is_soft {
            let next = (q + 1) >> 1;
            (p1, q1) = (p1 + next, q1 - next);
        }
    }
    Some([p3, p2, p1, p0 + p, q0 - q, q1, q2, q3].map(|value| value.clamp(0, 255) as u8))
}

/// Smooths an edge of so many places that begins at a pixel and runs down or
/// across a plane.
fn smooth_edge(
    plane: &mut Plane,
    (x, y): (usize, usize),
    places: usize,
    down: bool,
    kind: Kind,
    limits: Limits,
) {
    let across = plane.across;
    if down {
        for row in plane.pixels[y * across..].chunks_mut(across).take(places) {
            if let Some(pixels) = row[x - 4..].first_chunk_mut::<8>()
                && let Some(new) = smooth(*pixels, kind, limits)
            {
                *pixels = new;
            }
        }
        return;
    }
    let area = &mut plane.pixels[(y - 4) * across + x..][..7 * across + places];
    for k in 0..places {
        let column = std::array::from_fn(|row| area[row * across + k]);
        if let Some(new) = smooth(column, kind, limits) {
            for (row, pixel) in new.into_iter().enumerate() {
                area[row * across + k] = pixel;
            }
        }
    }
}

/// Smooths the edges of a row of blocks, each with how much and whether within
/// it too.
fn smooth_row(
    luma: &mut Plane,
    chroma: &mut [Plane; 2],
    y: usize,
    blocks: &[(i32, bool)],
    head: &Head,
) {
    for (x, (level, within)) in blocks.iter().enumerate() {
        if *level == 0 {
            continue;
        }
        let mut near = level
            >> match head.sharpness {
                0 => 0,
                1..=4 => 1,
                _ => 2,
            };
        if head.sharpness > 0 {
            near = near.min(9 - head.sharpness);
        }
        let near = near.max(1);
        let limits = |edge: i32| Limits {
            edge,
            near,
            sharp: match level {
                40.. => 2,
                15.. => 1,
                _ => 0,
            },
        };
        let (outer, inner) = (limits((level + 2) * 2 + near), limits(level * 2 + near));
        for down in [true, false] {
            let is_first = if down { x == 0 } else { y == 0 };
            for step in [0, 4, 8, 12] {
                let (kind, limits) = match step {
                    0 if is_first => continue,
                    0 => (Kind::Outer, outer),
                    _ if !within => continue,
                    _ => (Kind::Inner, inner),
                };
                let kind = if head.simple { Kind::Simple } else { kind };
                let at = |side: usize| {
                    let (x, y) = (x * side, y * side);
                    if down { (x + step, y) } else { (x, y + step) }
                };
                smooth_edge(luma, at(16), 16, down, kind, limits);
                if step < 8 && !head.simple {
                    for plane in &mut *chroma {
                        smooth_edge(plane, at(8), 8, down, kind, limits);
                    }
                }
            }
        }
    }
}

/// Makes a row of chroma twice as wide, going over from pixel to pixel, and to
/// those of the row on the other side.
fn widen(near: &[u8], far: &[u8], out: &mut [u8]) {
    let end = |k: usize| ((3 * u32::from(near[k]) + u32::from(far[k]) + 2) / 4) as u8;
    out[0] = end(0);
    if near.len() * 2 == out.len() {
        out[near.len() * 2 - 1] = end(near.len() - 1);
    }
    let twos = out[1..].as_chunks_mut::<2>().0.iter_mut();
    for ((two, near), far) in twos.zip(near.array_windows()).zip(far.array_windows()) {
        let ([a, b], [c, d]) = (near.map(u16::from), far.map(u16::from));
        let all = a + b + c + d + 8;
        two[0] = (((all + 2 * (b + c)) / 8 + a) / 2) as u8;
        two[1] = (((all + 2 * (a + d)) / 8 + b) / 2) as u8;
    }
}

/// Puts the planes together, of a picture that they can be larger than.
fn paint(luma: &Plane, chroma: &[Plane; 2], width: usize, height: usize) -> Vec<Pixel> {
    let mut pixels = vec![[0; 4]; width * height];
    let half = width.div_ceil(2);
    let mut wide = [vec![0; width], vec![0; width]];
    for (y, row) in pixels.chunks_exact_mut(width).enumerate() {
        let near = y / 2;
        let far = if y % 2 == 0 {
            near.saturating_sub(1)
        } else {
            (near + 1).min((height - 1) / 2)
        };
        for (wide, plane) in wide.iter_mut().zip(chroma) {
            let row = |y: usize| &plane.pixels[y * plane.across..][..half];
            widen(row(near), row(far), wide);
        }
        let luma = &luma.pixels[y * luma.across..][..width];
        let part = |value: u8, share: u32| ((u32::from(value) * share) >> 8) as u16;
        let clip = |value: u16| (value >> 6).min(255) as u8;
        for (((pixel, y), u), v) in row.iter_mut().zip(luma).zip(&wide[0]).zip(&wide[1]) {
            let y = part(*y, 19077);
            let green = (y + 8708).saturating_sub(part(*u, 6419));
            *pixel = [
                clip((y + part(*v, 26149)).saturating_sub(14234)),
                clip(green.saturating_sub(part(*v, 13320))),
                clip((y + part(*u, 33050)).saturating_sub(17685)),
                255,
            ];
        }
    }
    pixels
}

/// What a picture says of itself: its width and height, and where the head and
/// what follows it are.
fn open(data: &[u8]) -> Result<(usize, usize, &[u8], &[u8])> {
    let [a, b, c, 0x9d, 0x01, 0x2a, w0, w1, h0, h1, rest @ ..] = data else {
        return Err("it does not begin as a VP8 does");
    };
    if a & 1 != 0 {
        return Err("it is only what changes in another one");
    }
    let head = u32::from_le_bytes([*a, *b, *c, 0]) >> 5;
    let (head, rest) = rest.split_at_checked(head as usize).ok_or(CUT_SHORT)?;
    let side = |low: &u8, high: &u8| usize::from(u16::from_le_bytes([*low, *high]) & 0x3fff);
    let (width, height) = (side(w0, w1), side(h0, h1));
    if width == 0 || height == 0 {
        return Err("it has no pixels");
    }
    Ok((width, height, head, rest))
}

/// The width and height of a picture.
pub fn size(data: &[u8]) -> Result<(u32, u32)> {
    let (width, height, ..) = open(data)?;
    Ok((width as u32, height as u32))
}

pub fn read(data: &[u8]) -> Result<Vec<Pixel>> {
    let (width, height, head, rest) = open(data)?;
    let modes = &mut Bools::new(head);
    let (head, parts) = read_head(modes);
    let (sizes, mut rest) = rest.split_at_checked(3 * (parts - 1)).ok_or(CUT_SHORT)?;
    let mut all = Vec::new();
    for [a, b, c] in sizes.as_chunks().0 {
        let size = u32::from_le_bytes([*a, *b, *c, 0]) as usize;
        let (part, others) = rest.split_at_checked(size).ok_or(CUT_SHORT)?;
        all.push(Bools::new(part));
        rest = others;
    }
    all.push(Bools::new(rest));

    let (across, down) = (width.div_ceil(16), height.div_ceil(16));
    let plane = |side: usize| Plane {
        pixels: vec![0; across * side * down * side],
        across: across * side,
    };
    let (mut luma, mut chroma) = (plane(16), [plane(8), plane(8)]);
    // Of the blocks above: their lowest pixels, before anything was smoothed,
    // the modes of their lowest small blocks, and which of those had
    // coefficients.
    let mut above = vec![[127; 32]; across];
    let mut modes_above = vec![[mode::MEAN; 4]; across];
    let mut full_above = vec![[0; 9]; across];
    for y in 0..down {
        let coefficients = &mut all[y % parts];
        let mut canvas = Canvas([[129; 32]; 26]);
        if y == 0 {
            for (row, columns) in [(0, 7..8), (17, 7..8), (17, 23..24)] {
                canvas.0[row][columns].fill(127);
            }
        }
        let (mut modes_left, mut full_left) = ([mode::MEAN; 4], [0; 9]);
        let mut smoothing = Vec::with_capacity(across);
        for x in 0..across {
            let block = read_block(modes, &head, &mut modes_above[x], &mut modes_left);
            let segment = &head.segments[block.segment];
            canvas.0[0][8..24].copy_from_slice(&above[x][..16]);
            canvas.0[17][8..16].copy_from_slice(&above[x][16..24]);
            canvas.0[17][24..32].copy_from_slice(&above[x][24..]);
            let right = match above.get(x + 1) {
                Some(right) if y > 0 => [right[0], right[1], right[2], right[3]],
                _ => [above[x][15]; 4],
            };
            for row in [0, 4, 8, 12] {
                canvas.0[row][24..28].copy_from_slice(&right);
            }

            let full = (&mut full_above[x], &mut full_left);
            let filled = draw(
                &mut canvas,
                coefficients,
                &head.chances,
                segment,
                &block,
                full,
                [x > 0, y > 0],
            );
            smoothing.push((
                segment.smoothing[usize::from(block.cut)],
                filled || block.cut,
            ));

            for (k, row) in canvas.0[1..17].iter().enumerate() {
                luma.pixels[((16 * y + k) * across + x) * 16..][..16].copy_from_slice(&row[8..24]);
            }
            for (plane, (top, start)) in chroma.iter_mut().zip(CHROMA) {
                for (k, row) in canvas.0[top..top + 8].iter().enumerate() {
                    let row = &row[start..start + 8];
                    plane.pixels[((8 * y + k) * across + x) * 8..][..8].copy_from_slice(row);
                }
            }
            above[x][..16].copy_from_slice(&canvas.0[16][8..24]);
            above[x][16..24].copy_from_slice(&canvas.0[25][8..16]);
            above[x][24..].copy_from_slice(&canvas.0[25][24..32]);
            for row in &mut canvas.0[..17] {
                row[7] = row[23];
            }
            for row in &mut canvas.0[17..] {
                (row[7], row[23]) = (row[15], row[31]);
            }
        }
        if modes.is_over() || coefficients.is_over() {
            return Err(CUT_SHORT);
        }
        smooth_row(&mut luma, &mut chroma, y, &smoothing, &head);
    }
    Ok(paint(&luma, &chroma, width, height))
}

/// Draws a block. Whether it has any coefficients.
fn draw(
    canvas: &mut Canvas,
    bools: &mut Bools<'_>,
    chances: &[Chances; 4],
    segment: &Segment,
    block: &Block,
    (above, left): (&mut [u8; 9], &mut [u8; 9]),
    near: [bool; 2],
) -> bool {
    // 16 blocks of luma, 4 of each chroma.
    let mut coefficients = [[0; 16]; 24];
    let mut ends = [0; 24];
    if block.empty {
        let means = (above[8], left[8]);
        (*above, *left) = ([0; 9], [0; 9]);
        if block.cut {
            (above[8], left[8]) = means;
        }
    } else {
        let mut read = |kind: usize, place: (usize, usize), first, steps, into: &mut [i16; 16]| {
            let before = above[place.0] + left[place.1];
            let end = read_coefficients(bools, &chances[kind], before.into(), first, steps, into);
            (above[place.0], left[place.1]) = ((end > first).into(), (end > first).into());
            end
        };
        let (mut kind, mut first) = (3, 0);
        if !block.cut {
            let mut means = [0; 16];
            read(1, (8, 8), 0, segment.means, &mut means);
            for (into, mean) in coefficients.iter_mut().zip(untransform_means(&means)) {
                into[0] = mean;
            }
            (kind, first) = (0, 1);
        }
        for (k, (end, into)) in ends.iter_mut().zip(&mut coefficients).enumerate() {
            *end = match k {
                0..16 => read(kind, (k % 4, k / 4), first, segment.luma, into),
                _ => {
                    let place = (4 + (k - 16) / 4 * 2 + k % 2, 4 + (k - 16) / 2);
                    read(2, place, 0, segment.chroma, into)
                }
            };
        }
    }
    let is_filled = |k: usize| ends[k] > 1 || coefficients[k][0] != 0;

    if !block.cut {
        canvas.go_on::<16>(LUMA, block.luma[0][0], near);
    }
    for k in 0..16 {
        let place = (LUMA.0 + k / 4 * 4, LUMA.1 + k % 4 * 4);
        if block.cut {
            canvas.go_on_small(place, block.luma[k / 4][k % 4]);
        }
        if is_filled(k) {
            canvas.add(place, &coefficients[k], ends[k]);
        }
    }
    for (place, first) in CHROMA.into_iter().zip([16, 20]) {
        canvas.go_on::<8>(place, block.chroma, near);
        for k in (0..4).filter(|k| is_filled(first + k)) {
            let place = (place.0 + k / 2 * 4, place.1 + k % 2 * 4);
            canvas.add(place, &coefficients[first + k], ends[first + k]);
        }
    }
    (0..24).any(is_filled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_coefficients_of_a_broken_file_wrap_around() {
        for value in [i16::MIN, i16::MAX] {
            Canvas([[0; 32]; 26]).add((1, 1), &[value; 16], 16);
        }
    }
}
