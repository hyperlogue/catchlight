use std::f64::consts::TAU;

use crate::grid::{Gray, Grid, Mask, Real, Rgb, Window};
use crate::ops::par;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Reflect,
    Nearest,
    Constant,
    Mirror,
}

impl Edge {
    #[must_use]
    pub fn index(self, i: isize, n: usize) -> Option<usize> {
        let len = isize::try_from(n).ok().filter(|&len| len > 0)?;
        let found = match self {
            Self::Constant => (0..len).contains(&i).then_some(i)?,
            Self::Nearest => i.clamp(0, len - 1),
            Self::Reflect => {
                let i = i.rem_euclid(2 * len);
                i.min(2 * len - 1 - i)
            }
            Self::Mirror => {
                let period = (2 * len - 2).max(1);
                let i = i.rem_euclid(period);
                i.min(period - i)
            }
        };
        usize::try_from(found).ok()
    }

    fn indices(self, n: usize, before: usize, after: usize) -> Vec<Option<usize>> {
        (0..before + n + after)
            .map(|i| self.index(i as isize - before as isize, n))
            .collect()
    }
}

pub fn per_channel<T: Copy + Send + Sync, const N: usize>(
    grid: &Grid<[T; N]>,
    filter: impl Fn(&Grid<T>) -> Grid<T> + Sync,
) -> Grid<[T; N]> {
    let mut out = grid.clone();
    let channels: [usize; N] = std::array::from_fn(|c| c);
    let filtered = par::map(&channels, |&c| filter(&grid.map(|p| p[c])));
    for (c, channel) in filtered.iter().enumerate() {
        out.zip_apply(channel, |p, &v| p[c] = v);
    }
    out
}

pub(crate) fn line<T: Copy>(values: &[T]) -> Grid<T> {
    Grid::from_fn(1, values.len(), |_, x| values[x])
}

fn padded<T: Copy + Default>(
    grid: &Grid<T>,
    (top, left): (usize, usize),
    (bottom, right): (usize, usize),
    edge: Edge,
) -> Grid<T> {
    let columns = edge.indices(grid.w(), left, right);
    let (h, w) = (top + grid.h() + bottom, columns.len());
    let mut data = Vec::with_capacity(h * w);
    for y in edge.indices(grid.h(), top, bottom) {
        if let Some(y) = y {
            let row = grid.row(y);
            let value = |x: &Option<usize>| x.map_or_else(T::default, |x| row[x]);
            data.extend(columns[..left].iter().map(value));
            data.extend_from_slice(row);
            data.extend(columns[left + grid.w()..].iter().map(value));
        } else {
            data.resize(data.len() + w, T::default());
        }
    }
    Grid::from_vec(h, w, data).unwrap_or_default()
}

fn gaussian_half(sigma: f64) -> Vec<f64> {
    let radius = (4.0 * sigma + 0.5) as usize;
    let scale = -0.5 / (sigma * sigma);
    let half: Vec<f64> = (0..=radius)
        .map(|x| (scale * (x * x) as f64).exp())
        .collect();
    let total = half[0] + 2.0 * half[1..].iter().rev().sum::<f64>();
    half.iter().map(|v| v / total).collect()
}

fn correlate(source: &[f64], lag: usize, half: &[f64], out: &mut [f64]) {
    const BLOCK: usize = 512;
    let reach = (half.len() - 1) * lag;
    for (block, out) in out.chunks_mut(BLOCK).enumerate() {
        let at = reach + block * BLOCK;
        for (out, v) in out.iter_mut().zip(&source[at..]) {
            *out = v * half[0];
        }
        for j in (1..half.len()).rev() {
            let (before, after) = (&source[at - j * lag..], &source[at + j * lag..]);
            for ((out, a), b) in out.iter_mut().zip(before).zip(after) {
                *out += (a + b) * half[j];
            }
        }
    }
}

fn gaussian_rows<T: Real>(grid: &mut Grid<T>, sigma: f64, edge: Edge) {
    let (half, w) = (gaussian_half(sigma), grid.w());
    let columns = edge.indices(w, half.len() - 1, half.len() - 1);
    let mut source = vec![0.0; columns.len()];
    let mut out = vec![0.0; w];
    for y in 0..grid.h() {
        let row = grid.row_mut(y);
        for (value, x) in source.iter_mut().zip(&columns) {
            *value = x.map_or(0.0, |x| row[x].to_f64());
        }
        correlate(&source, 1, &half, &mut out);
        for (value, &v) in row.iter_mut().zip(&out) {
            *value = T::from_f64(v);
        }
    }
}

fn gaussian_columns<T: Real>(grid: &mut Grid<T>, sigma: f64, edge: Edge) {
    const STRIP: usize = 64;
    let (half, (h, w)) = (gaussian_half(sigma), grid.shape());
    let rows = edge.indices(h, half.len() - 1, half.len() - 1);
    let (mut source, mut out) = (Vec::new(), Vec::new());
    for x0 in (0..w).step_by(STRIP) {
        let x1 = (x0 + STRIP).min(w);
        source.clear();
        for y in &rows {
            if let Some(y) = y {
                source.extend(grid.row(*y)[x0..x1].iter().map(|v| v.to_f64()));
            } else {
                source.resize(source.len() + x1 - x0, 0.0);
            }
        }
        out.resize(h * (x1 - x0), 0.0);
        correlate(&source, x1 - x0, &half, &mut out);
        for (y, values) in out.chunks(x1 - x0).enumerate() {
            for (value, &v) in grid.row_mut(y)[x0..x1].iter_mut().zip(values) {
                *value = T::from_f64(v);
            }
        }
    }
}

#[must_use]
pub fn gaussian<T: Real>(grid: &Grid<T>, sigma: f64) -> Grid<T> {
    gaussian_axes(grid, sigma, sigma)
}

#[must_use]
pub fn gaussian_axes<T: Real>(grid: &Grid<T>, sy: f64, sx: f64) -> Grid<T> {
    let mut out = grid.clone();
    if sy > 1e-15 {
        gaussian_columns(&mut out, sy, Edge::Reflect);
    }
    if sx > 1e-15 {
        gaussian_rows(&mut out, sx, Edge::Reflect);
    }
    out
}

#[must_use]
pub fn gaussian_rgb<T: Real, const N: usize>(grid: &Grid<[T; N]>, sigma: f64) -> Grid<[T; N]> {
    per_channel(grid, |plane| gaussian(plane, sigma))
}

#[must_use]
pub fn gaussian_1d(values: &[f64], sigma: f64, edge: Edge) -> Vec<f64> {
    let mut out = line(values);
    gaussian_rows(&mut out, sigma, edge);
    out.into_data()
}

/// Weights that smooth over `sigma` and take a derivative of up to the second
/// `order`.
#[must_use]
pub fn gaussian_kernel(sigma: f64, order: usize) -> Vec<f32> {
    let half = gaussian_half(sigma);
    let (reach, square) = (half.len() as isize - 1, sigma * sigma);
    (-reach..=reach)
        .map(|x| {
            let (weight, x) = (half[x.unsigned_abs()], x as f64);
            let slope = match order {
                0 => 1.0,
                1 => x / square,
                _ => (x * x / square - 1.0) / square,
            };
            (weight * slope) as f32
        })
        .collect()
}

/// Correlates the columns with `down` and the rows with `across`, both of odd
/// length, mirrored at the edges.
#[must_use]
pub fn separable(grid: &Gray, down: &[f32], across: &[f32]) -> Gray {
    let (h, w) = grid.shape();
    if grid.is_empty() {
        return grid.clone();
    }
    let rows = Edge::Reflect.indices(h, down.len() / 2, down.len() / 2);
    let reach = across.len() / 2;
    let columns = Edge::Reflect.indices(w, reach, reach);
    let mut out = Grid::new(h, w, 0.0);
    let scratch = || (vec![0.0; w], vec![0.0; columns.len()]);
    par::chunks(out.data_mut(), w, scratch, |(sum, wide), y, out| {
        sum.fill(0.0);
        for (&k, row) in down.iter().zip(rows[y..].iter().flatten()) {
            for (sum, &v) in sum.iter_mut().zip(grid.row(*row)) {
                *sum += k * v;
            }
        }
        for (wide, x) in wide.iter_mut().zip(columns.iter().flatten()) {
            *wide = sum[*x];
        }
        out.fill(0.0);
        for (i, &k) in across.iter().enumerate() {
            for (out, &v) in out.iter_mut().zip(&wide[i..]) {
                *out += k * v;
            }
        }
    });
    out
}

const FFT_SIGMA: f64 = 16.0;
const LANES: usize = 8;

#[derive(Debug, Clone, Copy)]
struct Complex {
    re: [f64; LANES],
    im: [f64; LANES],
}

impl Complex {
    const fn splat(re: f64, im: f64) -> Self {
        Self {
            re: [re; LANES],
            im: [im; LANES],
        }
    }

    fn add(&self, other: &Self) -> Self {
        Self {
            re: std::array::from_fn(|l| self.re[l] + other.re[l]),
            im: std::array::from_fn(|l| self.im[l] + other.im[l]),
        }
    }

    fn sub(&self, other: &Self) -> Self {
        Self {
            re: std::array::from_fn(|l| self.re[l] - other.re[l]),
            im: std::array::from_fn(|l| self.im[l] - other.im[l]),
        }
    }

    fn mul(&self, (re, im): (f64, f64)) -> Self {
        Self {
            re: std::array::from_fn(|l| self.re[l] * re - self.im[l] * im),
            im: std::array::from_fn(|l| self.re[l] * im + self.im[l] * re),
        }
    }
}

// The forward pass leaves frequencies in bit-reversed order and the inverse pass expects them so.
struct Fft {
    twiddles: Vec<(f64, f64)>,
}

impl Fft {
    fn new(len: usize) -> Self {
        Self {
            twiddles: (0..len / 2)
                .map(|k| {
                    let (sin, cos) = (TAU * k as f64 / len as f64).sin_cos();
                    (cos, -sin)
                })
                .collect(),
        }
    }

    fn forward(&self, data: &mut [Complex]) {
        let (mut half, mut stride) = (data.len() / 2, 1);
        while half > 0 {
            for block in data.chunks_exact_mut(2 * half) {
                let (low, high) = block.split_at_mut(half);
                for (k, (a, b)) in low.iter_mut().zip(high).enumerate() {
                    (*a, *b) = (a.add(b), a.sub(b).mul(self.twiddles[k * stride]));
                }
            }
            half /= 2;
            stride *= 2;
        }
    }

    fn inverse(&self, data: &mut [Complex]) {
        let (mut half, mut stride) = (1, data.len() / 2);
        while stride > 0 {
            for block in data.chunks_exact_mut(2 * half) {
                let (low, high) = block.split_at_mut(half);
                for (k, (a, b)) in low.iter_mut().zip(high).enumerate() {
                    let (re, im) = self.twiddles[k * stride];
                    let turned = b.mul((re, -im));
                    (*a, *b) = (a.add(&turned), a.sub(&turned));
                }
            }
            half *= 2;
            stride /= 2;
        }
    }
}

struct Blur {
    n: usize,
    fft: Fft,
    direct: Vec<(f64, f64)>,
    mirrored: Vec<(f64, f64)>,
    negated: Vec<usize>,
    buffer: Vec<Complex>,
}

impl Blur {
    fn new(n: usize, sigma: f64) -> Self {
        let mut ring = vec![0.0; 2 * n];
        for (x, &weight) in gaussian_half(sigma).iter().enumerate() {
            let x = x % (2 * n);
            ring[x] += weight;
            ring[(2 * n - x) % (2 * n)] += weight;
        }
        ring[0] -= gaussian_half(sigma)[0];
        let len = (2 * n).next_power_of_two();
        let fft = Fft::new(len);
        let spectrum = |taps: &dyn Fn(usize) -> f64| -> Vec<(f64, f64)> {
            let scale = len as f64;
            let mut data: Vec<Complex> = (0..len)
                .map(|m| Complex::splat(taps(m) / scale, 0.0))
                .collect();
            fft.forward(&mut data);
            data.iter().map(|v| (v.re[0], v.im[0])).collect()
        };
        let direct = spectrum(&|m| {
            let lag = m.min(len - m);
            if lag < n { ring[lag] } else { 0.0 }
        });
        let mirrored = spectrum(&|m| if m < 2 * n - 1 { ring[m + 1] } else { 0.0 });
        let shift = usize::BITS - len.trailing_zeros();
        let reversed = |i: usize| i.reverse_bits() >> shift;
        Self {
            n,
            direct,
            mirrored,
            negated: (0..len)
                .map(|at| reversed((len - reversed(at)) % len))
                .collect(),
            buffer: vec![Complex::splat(0.0, 0.0); len],
            fft,
        }
    }

    fn apply(&mut self) {
        self.buffer[self.n..].fill(Complex::splat(0.0, 0.0));
        self.fft.forward(&mut self.buffer);
        for (p, &q) in self.negated.iter().enumerate() {
            if p <= q {
                let (a, b) = (self.buffer[p], self.buffer[q]);
                self.buffer[p] = a.mul(self.direct[p]).add(&b.mul(self.mirrored[p]));
                self.buffer[q] = b.mul(self.direct[q]).add(&a.mul(self.mirrored[q]));
            }
        }
        self.fft.inverse(&mut self.buffer);
    }

    fn rows(&mut self, grid: &mut Grid<f64>) {
        let w = grid.w();
        for rows in grid.data_mut().chunks_mut(2 * LANES * w) {
            for (lane, row) in rows.chunks(w).enumerate() {
                for (slot, &v) in self.buffer.iter_mut().zip(row) {
                    if lane < LANES {
                        slot.re[lane] = v;
                    } else {
                        slot.im[lane - LANES] = v;
                    }
                }
            }
            self.apply();
            for (lane, row) in rows.chunks_mut(w).enumerate() {
                for (slot, v) in self.buffer.iter().zip(row) {
                    *v = if lane < LANES {
                        slot.re[lane]
                    } else {
                        slot.im[lane - LANES]
                    };
                }
            }
        }
    }
}

#[must_use]
pub fn blur(grid: &Gray, sigma: f64) -> Gray {
    if sigma < FFT_SIGMA || grid.is_empty() {
        return gaussian(grid, sigma);
    }
    let mut turned = grid.map(|&v| f64::from(v)).transpose();
    Blur::new(grid.h(), sigma).rows(&mut turned);
    let mut out = turned.transpose();
    Blur::new(grid.w(), sigma).rows(&mut out);
    out.map(|&v| v as f32)
}

#[must_use]
pub fn blur_rgb(grid: &Rgb, sigma: f64) -> Rgb {
    per_channel(grid, |plane| blur(plane, sigma))
}

struct Ranks {
    words: Vec<u64>,
    word: usize,
    below: usize,
}

impl Ranks {
    fn insert(&mut self, rank: u32) {
        let word = (rank >> 6) as usize;
        self.words[word] |= 1 << (rank & 63);
        self.below += usize::from(word < self.word);
    }

    fn remove(&mut self, rank: u32) {
        let word = (rank >> 6) as usize;
        self.words[word] &= !(1 << (rank & 63));
        self.below -= usize::from(word < self.word);
    }

    fn select(&mut self, nth: usize) -> usize {
        while self.below > nth {
            self.word -= 1;
            self.below -= self.words[self.word].count_ones() as usize;
        }
        loop {
            let held = self.words[self.word].count_ones() as usize;
            if self.below + held > nth {
                break;
            }
            self.below += held;
            self.word += 1;
        }
        let mut bits = self.words[self.word];
        for _ in self.below..nth {
            bits &= bits - 1;
        }
        self.word * 64 + bits.trailing_zeros() as usize
    }
}

#[must_use]
pub fn median<T: Real>(grid: &Grid<T>, (size_y, size_x): (usize, usize), edge: Edge) -> Grid<T> {
    if size_y > size_x {
        return median(&grid.transpose(), (size_x, size_y), edge).transpose();
    }
    if size_x <= 1 || grid.is_empty() {
        return grid.clone();
    }
    let before = (size_y / 2, size_x / 2);
    let after = (size_y - 1 - before.0, size_x - 1 - before.1);
    let source = padded(grid, before, after, edge);
    let tile_h = if size_y == 1 { 1 } else { 3 * size_y };
    let tile_w = 3 * size_x.max(8);
    let mut out = grid.clone();
    for y0 in (0..grid.h()).step_by(tile_h) {
        for x0 in (0..grid.w()).step_by(tile_w) {
            let patch = source.crop(Window {
                y0,
                y1: (y0 + tile_h).min(grid.h()) + size_y - 1,
                x0,
                x1: (x0 + tile_w).min(grid.w()) + size_x - 1,
            });
            median_tile(&patch, (size_y, size_x), &mut out, (y0, x0));
        }
    }
    out
}

fn median_tile<T: Real>(
    patch: &Grid<T>,
    (size_y, size_x): (usize, usize),
    out: &mut Grid<T>,
    (y0, x0): (usize, usize),
) {
    let mut order: Vec<(u32, f64)> = (0..)
        .zip(patch.data())
        .map(|(i, v)| (i, v.to_f64()))
        .collect();
    order.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
    let mut rank = Grid::new(patch.h(), patch.w(), 0_u32);
    for (&(i, _), r) in order.iter().zip(0..) {
        rank.data_mut()[i as usize] = r;
    }
    let mut held = Ranks {
        words: vec![0; order.len().div_ceil(64)],
        word: 0,
        below: 0,
    };
    for y in 0..size_y {
        for &r in &rank.row(y)[..size_x] {
            held.insert(r);
        }
    }
    let (h, w) = (patch.h() - size_y + 1, patch.w() - size_x + 1);
    let nth = size_y * size_x / 2;
    let mut x = 0;
    for y in 0..h {
        if y > 0 {
            for i in x..x + size_x {
                held.remove(rank[(y - 1, i)]);
                held.insert(rank[(y + size_y - 1, i)]);
            }
        }
        for step in 0..w {
            if step > 0 {
                let (gone, come) = if y % 2 == 0 {
                    x += 1;
                    (x - 1, x + size_x - 1)
                } else {
                    x -= 1;
                    (x + size_x, x)
                };
                for i in y..y + size_y {
                    held.remove(rank[(i, gone)]);
                    held.insert(rank[(i, come)]);
                }
            }
            let (i, _) = order[held.select(nth)];
            out[(y0 + y, x0 + x)] = patch.data()[i as usize];
        }
    }
}

#[must_use]
pub fn median_1d(values: &[f64], size: usize, edge: Edge) -> Vec<f64> {
    median(&line(values), (1, size), edge).into_data()
}

fn merge<T: Copy>(a: &[T], b: &[T], pick: impl Fn(T, T) -> T) -> Vec<T> {
    a.iter().zip(b).map(|(&a, &b)| pick(a, b)).collect()
}

fn slide<T: Copy>(
    mut data: Vec<T>,
    lag: usize,
    size: usize,
    pick: impl Fn(T, T) -> T + Copy,
) -> Vec<T> {
    let mut span = 1;
    while span < size {
        let step = span.min(size - span);
        data = merge(&data, &data[step * lag..], pick);
        span += step;
    }
    data
}

fn window<T: Copy + Default>(
    grid: &Grid<T>,
    (size_y, size_x): (usize, usize),
    before: (usize, usize),
    edge: Edge,
    pick: impl Fn(T, T) -> T + Copy,
) -> Grid<T> {
    if grid.is_empty() || size_y * size_x <= 1 {
        return grid.clone();
    }
    let after = (size_y - 1 - before.0, size_x - 1 - before.1);
    let source = padded(grid, before, after, edge);
    let width = source.w();
    let data = slide(source.into_data(), 1, size_x, pick);
    let data = slide(data, width, size_y, pick);
    let mut out = grid.clone();
    for y in 0..grid.h() {
        out.row_mut(y)
            .copy_from_slice(&data[y * width..][..grid.w()]);
    }
    out
}

pub(crate) fn footprint<T: Copy + Default>(
    grid: &Grid<T>,
    shape: &Mask,
    before: (usize, usize),
    edge: Edge,
    pick: impl Fn(T, T) -> T + Copy,
) -> Grid<T> {
    let (h, w) = shape.shape();
    if shape.count() == h * w {
        return window(grid, (h, w), before, edge, pick);
    }
    let runs: Vec<_> = (0..h)
        .flat_map(|y| {
            super::label::runs(shape.row(y))
                .into_iter()
                .map(move |run| (y, run))
        })
        .collect();
    let longest = runs.iter().map(|(_, run)| run.len()).max().unwrap_or(1);
    let source = padded(grid, before, (h - 1 - before.0, w - 1 - before.1), edge);
    let width = source.w();
    let mut levels = vec![source.into_data()];
    while longest >> levels.len() > 0 {
        let last = &levels[levels.len() - 1];
        let next = merge(last, &last[1 << (levels.len() - 1)..], pick);
        levels.push(next);
    }
    let mut out = grid.clone();
    for y in 0..grid.h() {
        let row = out.row_mut(y);
        for (nth, (dy, run)) in runs.iter().enumerate() {
            let level = run.len().ilog2();
            let from = &levels[level as usize][(y + dy) * width..];
            let (a, b) = (&from[run.start..], &from[run.end - (1 << level)..]);
            for ((out, &a), &b) in row.iter_mut().zip(a).zip(b) {
                let found = pick(a, b);
                *out = if nth == 0 { found } else { pick(*out, found) };
            }
        }
    }
    out
}

pub(crate) fn flipped(shape: &Mask) -> Mask {
    let (h, w) = shape.shape();
    Grid::from_fn(h, w, |y, x| shape[(h - 1 - y, w - 1 - x)])
}

fn larger<T: PartialOrd>(a: T, b: T) -> T {
    if b > a { b } else { a }
}

fn smaller<T: PartialOrd>(a: T, b: T) -> T {
    if b < a { b } else { a }
}

#[must_use]
pub fn maximum<T: Copy + Default + PartialOrd>(grid: &Grid<T>, size: (usize, usize)) -> Grid<T> {
    window(grid, size, (size.0 / 2, size.1 / 2), Edge::Reflect, larger)
}

#[must_use]
pub fn minimum<T: Copy + Default + PartialOrd>(grid: &Grid<T>, size: (usize, usize)) -> Grid<T> {
    window(grid, size, (size.0 / 2, size.1 / 2), Edge::Reflect, smaller)
}

#[must_use]
pub fn maximum_1d<T: Copy + Default + PartialOrd>(values: &[T], size: usize) -> Vec<T> {
    maximum(&line(values), (1, size)).into_data()
}

#[must_use]
pub fn grey_closing<T: Copy + Default + PartialOrd>(grid: &Grid<T>, shape: &Mask) -> Grid<T> {
    let (h, w) = shape.shape();
    let before = ((h - 1) / 2, (w - 1) / 2);
    let spread = footprint(grid, &flipped(shape), before, Edge::Reflect, larger);
    footprint(&spread, shape, (h / 2, w / 2), Edge::Reflect, smaller)
}

#[must_use]
pub fn grey_closing_1d(values: &[f64], size: usize) -> Vec<f64> {
    grey_closing(&line(values), &Grid::new(1, size, true)).into_data()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::morph::disk;
    const A: [[f64; 4]; 3] = [[0., 1., 4., 9.], [16., 8., 2., 15.], [13., 13., 15., 2.]];
    fn close(got: &[f64], want: &[f64]) {
        assert_eq!(got.len(), want.len());
        for (a, b) in got.iter().zip(want) {
            assert!((a - b).abs() < 1e-9, "{got:?} != {want:?}");
        }
    }

    fn grid<const W: usize>(rows: &[[f64; W]]) -> Grid<f64> {
        Grid::from_fn(rows.len(), W, |y, x| rows[y][x])
    }

    #[test]
    fn gaussian_lines_follow_each_edge() {
        let line = [0., 0., 1., 0., 3.];
        for (edge, first, last) in [
            (Edge::Reflect, 0.058824480914579896, 1.981167734078831),
            (Edge::Nearest, 0.05439261929454863, 2.152406331454851),
            (Edge::Constant, 0.05439261929454863, 1.2508215354889975),
            (Edge::Mirror, 0.10878523858909726, 1.304812662909702),
        ] {
            let got = gaussian_1d(&line, 1.0, edge);
            close(&[got[0], got[4]], &[first, last]);
        }
    }

    #[test]
    fn gaussian_keeps_the_type_between_axes() {
        close(
            &gaussian_axes(&grid(&A), 1.0, 0.5).data()[..4],
            &[
                5.3716236447090235,
                4.043613467636073,
                4.737459983673469,
                9.668577561209341,
            ],
        );
        let bytes = grid(&A).map(|&v| v as u8 * 10);
        assert_eq!(
            gaussian(&bytes, 1.0).data(),
            [49, 47, 59, 80, 92, 81, 77, 83, 121, 110, 93, 77]
        );
    }

    #[test]
    fn wide_blur_matches_the_direct_filter() {
        let small = grid(&A).map(|&v| v as f32);
        let got = blur(&small, 20.0);
        assert_eq!(got.data()[..2], [8.166652, 8.16664]);
        let noise = Grid::from_fn(37, 64, |y, x| ((y * 31 + x * 17) % 23) as f32);
        for sigma in [16.0, 90.0] {
            let (fast, slow) = (blur(&noise, sigma), gaussian(&noise, sigma));
            for (a, b) in fast.data().iter().zip(slow.data()) {
                assert!((a - b).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn median_centres_even_windows_low_and_takes_the_upper_middle() {
        let a = grid(&A);
        assert_eq!(
            median(&a, (2, 3), Edge::Reflect).data(),
            [0., 1., 4., 9., 8., 4., 8., 9., 13., 13., 13., 15.]
        );
        assert_eq!(
            median(&a, (3, 3), Edge::Nearest).data(),
            [1., 2., 4., 9., 13., 8., 8., 9., 13., 13., 13., 2.]
        );
        let line = [5., 1., 4., 2., 8., 3., 7., 6.];
        assert_eq!(
            median_1d(&line, 4, Edge::Reflect),
            [5., 5., 4., 4., 4., 7., 7., 6.]
        );
        assert_eq!(
            median_1d(&line, 3, Edge::Nearest),
            [5., 4., 2., 4., 3., 7., 6., 6.]
        );
    }

    #[test]
    fn median_tiles_agree_with_sorting() {
        let noise = Grid::from_fn(50, 71, |y, x| ((y * y * 7 + x * 13 + x * y) % 31) as f32);
        for (size_y, size_x) in [(3, 3), (6, 5), (1, 20), (9, 2)] {
            let got = median(&noise, (size_y, size_x), Edge::Reflect);
            for (y, x, &v) in got.cells() {
                let mut held = Vec::new();
                for dy in 0..size_y {
                    for dx in 0..size_x {
                        let y = (y + dy) as isize - (size_y / 2) as isize;
                        let x = (x + dx) as isize - (size_x / 2) as isize;
                        let y = Edge::Reflect.index(y, 50).unwrap();
                        held.push(noise[(y, Edge::Reflect.index(x, 71).unwrap())]);
                    }
                }
                held.sort_by(f32::total_cmp);
                assert_eq!(v, held[held.len() / 2]);
            }
        }
    }

    #[test]
    fn extremes_and_closing() {
        let a = grid(&A);
        assert_eq!(
            maximum(&a, (2, 3)).data(),
            [1., 4., 9., 9., 16., 16., 15., 15., 16., 16., 15., 15.]
        );
        assert_eq!(
            minimum(&a, (2, 3)).data(),
            [0., 0., 1., 4., 0., 0., 1., 2., 8., 2., 2., 2.]
        );
        assert_eq!(
            grey_closing(&a, &disk(1)).data(),
            [8., 8., 8., 9., 16., 8., 9., 15., 15., 15., 15., 15.]
        );
        assert_eq!(
            grey_closing_1d(&[5., 1., 4., 2., 8., 3., 7., 6.], 4),
            [5., 5., 5., 5., 8., 7., 7., 7.]
        );
        assert_eq!(maximum_1d(&[false, false, true], 3), [false, true, true]);
    }
}
