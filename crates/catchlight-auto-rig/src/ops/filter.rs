use std::f64::consts::TAU;

use crate::grid::{Grid, Mask, Real, Window};
use crate::ops::par;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Reflect,
    Nearest,
    Constant,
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

pub fn line<T: Copy>(values: &[T]) -> Grid<T> {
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

#[must_use]
pub fn gaussian_1d(values: &[f64], sigma: f64, edge: Edge) -> Vec<f64> {
    let half = gaussian_half(sigma);
    let near = |i: isize| edge.index(i, values.len()).map_or(0.0, |i| values[i]);
    let smooth = |i: isize| {
        let sides = half.iter().zip(0..).skip(1);
        let sides = sides.map(|(weight, off)| weight * (near(i - off) + near(i + off)));
        near(i) * half[0] + sides.sum::<f64>()
    };
    (0..values.len() as isize).map(smooth).collect()
}

/// `values` without what comes and goes faster than every `wave` of them. Each
/// counts by its weight, and where that is 0 they run on evenly from the others.
#[must_use]
pub fn smooth<const N: usize>(values: &[[f64; N]], weights: &[f64], wave: f64) -> Vec<[f64; N]> {
    let count = values.len();
    if count < 4 {
        return values.to_vec();
    }
    let stiff = (wave / TAU).powi(4);
    // How much three values in a row bend, squared and summed up, is a matrix
    // with these diagonals.
    let own = |i: usize| [1.0, 5.0, 6.0][i.min(count - 1 - i).min(2)];
    let next = |i: usize| if i == 0 || i == count - 2 { -2.0 } else { -4.0 };
    let mut out = values.to_vec();
    let mut pivots: Vec<[f64; 3]> = Vec::with_capacity(count);
    for i in 0..count {
        let weight = weights[i].max(1e-6);
        let mut pivot = weight + stiff * own(i);
        let mut first = if i + 1 < count { stiff * next(i) } else { 0.0 };
        let second = if i + 2 < count { stiff } else { 0.0 };
        let mut sum = values[i].map(|value| value * weight);
        if let Some(&[before, near, far]) = i.checked_sub(1).and_then(|i| pivots.get(i)) {
            pivot -= before * near * near;
            first -= before * near * far;
            for (sum, before) in sum.iter_mut().zip(out[i - 1]) {
                *sum -= near * before;
            }
        }
        if let Some(&[before, _, far]) = i.checked_sub(2).and_then(|i| pivots.get(i)) {
            pivot -= before * far * far;
            for (sum, before) in sum.iter_mut().zip(out[i - 2]) {
                *sum -= far * before;
            }
        }
        out[i] = sum;
        pivots.push([pivot, first / pivot, second / pivot]);
    }
    for i in (0..count).rev() {
        let [pivot, near, far] = pivots[i];
        for c in 0..N {
            let mut value = out[i][c] / pivot;
            if i + 1 < count {
                value -= near * out[i + 1][c];
            }
            if i + 2 < count {
                value -= far * out[i + 2][c];
            }
            out[i][c] = value;
        }
    }
    out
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

/// What the window filters compare.
pub trait Level: Copy + Default + Send + Sync {}
impl<T: Copy + Default + Send + Sync> Level for T {}

fn merge<T: Level>(a: &[T], b: &[T], pick: impl Fn(T, T) -> T + Sync + Send) -> Vec<T> {
    const RUN: usize = 4096;
    let mut out = vec![T::default(); a.len().min(b.len())];
    par::runs(&mut out, RUN, |i, out| {
        let pairs = a[i * RUN..].iter().zip(&b[i * RUN..]);
        for (out, (&a, &b)) in out.iter_mut().zip(pairs) {
            *out = pick(a, b);
        }
    });
    out
}

fn slide<T: Level>(
    mut data: Vec<T>,
    lag: usize,
    size: usize,
    pick: impl Fn(T, T) -> T + Copy + Sync + Send,
) -> Vec<T> {
    let mut span = 1;
    while span < size {
        let step = span.min(size - span);
        data = merge(&data, &data[step * lag..], pick);
        span += step;
    }
    data
}

fn window<T: Level>(
    grid: &Grid<T>,
    (size_y, size_x): (usize, usize),
    before: (usize, usize),
    edge: Edge,
    pick: impl Fn(T, T) -> T + Copy + Sync + Send,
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

pub fn footprint<T: Level>(
    grid: &Grid<T>,
    shape: &Mask,
    before: (usize, usize),
    edge: Edge,
    pick: impl Fn(T, T) -> T + Copy + Sync + Send,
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
    par::runs(out.data_mut(), grid.w(), |y, row| {
        for (nth, (dy, run)) in runs.iter().enumerate() {
            let level = run.len().ilog2();
            let from = &levels[level as usize][(y + dy) * width..];
            let (a, b) = (&from[run.start..], &from[run.end - (1 << level)..]);
            for ((out, &a), &b) in row.iter_mut().zip(a).zip(b) {
                let found = pick(a, b);
                *out = if nth == 0 { found } else { pick(*out, found) };
            }
        }
    });
    out
}

pub fn flipped(shape: &Mask) -> Mask {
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
pub fn maximum<T: Level + PartialOrd>(grid: &Grid<T>, size: (usize, usize)) -> Grid<T> {
    window(grid, size, (size.0 / 2, size.1 / 2), Edge::Reflect, larger)
}

#[must_use]
pub fn minimum<T: Level + PartialOrd>(grid: &Grid<T>, size: (usize, usize)) -> Grid<T> {
    window(grid, size, (size.0 / 2, size.1 / 2), Edge::Reflect, smaller)
}

#[must_use]
pub fn grey_closing<T: Level + PartialOrd>(grid: &Grid<T>, shape: &Mask) -> Grid<T> {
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
        ] {
            let got = gaussian_1d(&line, 1.0, edge);
            close(&[got[0], got[4]], &[first, last]);
        }
    }

    #[test]
    fn smoothing_keeps_slow_changes_and_runs_on_where_nothing_counts() {
        let wave = |i: usize, every: f64| (TAU * i as f64 / every).sin();
        let rippled: Vec<_> = (0..200).map(|i| [wave(i, 100.0) + wave(i, 4.0)]).collect();
        for (i, [value]) in smooth(&rippled, &[1.0; 200], 20.0).into_iter().enumerate() {
            assert!((value - wave(i, 100.0)).abs() < 0.25, "{i} {value}");
        }

        let line = |i: usize| [3.0 + 0.5 * i as f64, 8.0];
        let broken = |i: usize| (80..95).contains(&i);
        let values: Vec<_> = (0..200)
            .map(|i| if broken(i) { [500.0, 0.0] } else { line(i) })
            .collect();
        let weights: Vec<_> = (0..200).map(|i| f64::from(!broken(i))).collect();
        for (i, got) in smooth(&values, &weights, 20.0).into_iter().enumerate() {
            let off = [0, 1].map(|c| (got[c] - line(i)[c]).abs());
            assert!(off.iter().all(|&off| off < 0.01), "{i} {got:?}");
        }
        assert_eq!(smooth(&[[1.0], [5.0]], &[1.0; 2], 20.0), [[1.0], [5.0]]);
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
    }
}
