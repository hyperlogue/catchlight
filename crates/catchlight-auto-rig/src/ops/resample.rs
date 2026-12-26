//! Pictures on other grids whose rows and columns run along their own, and
//! smoothed ones.

use std::f64::consts::PI;
use std::ops::Range;

use super::filter::{Edge, gaussian_kernel};
use super::par;
use crate::grid::Grid;

/// What a picture has at each place.
pub trait Texel: Copy + Send + Sync {
    const ZERO: Self;
    /// How many values it has.
    const SIZE: usize;

    fn flat(texels: &[Self]) -> &[f32];
    /// The first one in `values`.
    fn read(values: &[f32]) -> Self;
    /// The sum of what each of some gives by its share.
    fn sum(parts: [(Self, f32); 4]) -> Self;
}

impl Texel for f32 {
    const ZERO: Self = 0.0;
    const SIZE: usize = 1;

    fn flat(texels: &[Self]) -> &[f32] {
        texels
    }

    fn read(values: &[f32]) -> Self {
        values[0]
    }

    fn sum(parts: [(Self, f32); 4]) -> Self {
        parts.iter().map(|(value, share)| value * share).sum()
    }
}

impl<const N: usize> Texel for [f32; N] {
    const ZERO: Self = [0.0; N];
    const SIZE: usize = N;

    fn flat(texels: &[Self]) -> &[f32] {
        texels.as_flattened()
    }

    fn read(values: &[f32]) -> Self {
        std::array::from_fn(|k| values[k])
    }

    fn sum(parts: [(Self, f32); 4]) -> Self {
        std::array::from_fn(|k| f32::sum(parts.map(|(value, share)| (value[k], share))))
    }
}

/// What each cell along one side of a picture is made of: a run of the cells of
/// another one, and the share of each.
#[derive(Debug, Clone)]
pub struct Taps {
    /// How many cells the other one has.
    cells: usize,
    /// The first cell of each run, and where its shares begin.
    runs: Vec<(usize, usize)>,
    shares: Vec<f32>,
}

impl Taps {
    const fn new(cells: usize) -> Self {
        Self {
            cells,
            runs: Vec::new(),
            shares: Vec::new(),
        }
    }

    /// One more run. `edge` tells which cells stand for those past the ends.
    fn push(&mut self, first: isize, shares: &[f32], edge: Edge) {
        let start = self.shares.len();
        let inside = usize::try_from(first).ok();
        if let Some(first) = inside.filter(|first| first + shares.len() <= self.cells) {
            self.runs.push((first, start));
            self.shares.extend_from_slice(shares);
            return;
        }
        let cells = (first..).map_while(|i| edge.index(i, self.cells));
        let cells: Vec<_> = cells.zip(shares).collect();
        let low = cells.iter().map(|(cell, _)| *cell).min().unwrap_or(0);
        self.runs.push((low, start));
        for (cell, share) in cells {
            let at = start + cell - low;
            self.shares.resize(self.shares.len().max(at + 1), 0.0);
            self.shares[at] += share;
        }
    }

    /// What lies at `places` between the middles of `cells` once `kernel`, of
    /// odd length, has smoothed them. `edge` tells what is past the ends.
    pub fn at(
        cells: usize,
        edge: Edge,
        kernel: &[f32],
        places: impl IntoIterator<Item = f64>,
    ) -> Self {
        let mut taps = Self::new(cells);
        let reach = (kernel.len() / 2) as isize;
        for place in places {
            let before = place.clamp(-2.0, cells as f64 + 1.0).floor();
            let part = (place - before).clamp(0.0, 1.0) as f32;
            let sides = [(0, 1.0 - part), (1, part)].map(|(next, share)| {
                let cell = edge.index(before as isize + next, cells);
                (cell.filter(|_| share > 0.0), share)
            });
            let near = sides.iter().filter_map(|(cell, _)| *cell);
            let Some(first) = near.min() else {
                taps.push(0, &[], edge);
                continue;
            };
            let mut shares = vec![0.0; kernel.len()];
            for (cell, share) in sides {
                let Some(off) = cell.map(|cell| cell - first) else {
                    continue;
                };
                shares.resize(shares.len().max(kernel.len() + off), 0.0);
                for (sum, k) in shares[off..].iter_mut().zip(kernel) {
                    *sum += share * k;
                }
            }
            taps.push(first as isize - reach, &shares, Edge::Reflect);
        }
        taps
    }

    fn linear(from: usize, to: usize) -> Self {
        Self::at(from, Edge::Nearest, &[1.0], centres(from, to))
    }

    /// The four cells around each place, by how far off one is that is nearer
    /// than one cell and one that is farther.
    fn fours(
        (from, edge): (usize, Edge),
        to: usize,
        near: fn(f64) -> f64,
        far: fn(f64) -> f64,
    ) -> Self {
        let mut taps = Self::new(from);
        for place in centres(from, to) {
            let t = place - place.floor();
            let shares = [far(1.0 + t), near(t), near(1.0 - t), far(2.0 - t)];
            let first = place.floor() as isize - 1;
            taps.push(first, &shares.map(|share| share as f32), edge);
        }
        taps
    }

    fn cubic(from: usize, to: usize) -> Self {
        let near = |d: f64| (1.25 * d - 2.25) * d * d + 1.0;
        let from = (from, Edge::Nearest);
        Self::fours(from, to, near, |d| ((-0.75 * d + 3.75) * d - 6.0) * d + 3.0)
    }

    /// Smooths by a third of a cell squared, wherever the places lie.
    fn spline(from: usize, to: usize) -> Self {
        let near = |d: f64| (0.5 * d - 1.0) * d * d + 2.0 / 3.0;
        let from = (from, Edge::Reflect);
        Self::fours(from, to, near, |d| (2.0 - d).powi(3) / 6.0)
    }

    /// Each cell as `kernel` weighs those up to `reach` steps around it. A step
    /// is no shorter than a cell.
    fn windowed(from: usize, to: usize, reach: f64, kernel: impl Fn(f64) -> f64) -> Self {
        let mut taps = Self::new(from);
        let step = (from as f64 / to as f64).max(1.0);
        for middle in centres(from, to) {
            let first = (middle - reach * step).ceil();
            let cells = (0..=(2.0 * reach * step) as usize).map(|i| first + i as f64);
            let steps = cells.map(|cell| (cell - middle).abs() / step);
            let shares = steps.map(|off| if off < reach { kernel(off) } else { 0.0 });
            let shares: Vec<f64> = shares.collect();
            let all: f64 = shares.iter().sum();
            let shares: Vec<f32> = shares.iter().map(|share| (share / all) as f32).collect();
            taps.push(first as isize, &shares, Edge::Reflect);
        }
        taps
    }

    /// Coarse cells that each take in what lies up to a step from their middle,
    /// less the farther off.
    fn tents(from: usize, to: usize) -> Self {
        Self::windowed(from, to, 1.0, |off| 1.0 - off)
    }

    fn lanczos(from: usize, to: usize) -> Self {
        let sinc = |x: f64| if x == 0.0 { 1.0 } else { x.sin() / x };
        Self::windowed(from, to, 3.0, |off| sinc(PI * off) * sinc(PI * off / 3.0))
    }

    /// The mean of all that each of `to` even steps covers.
    fn means(from: usize, to: usize) -> Self {
        let mut taps = Self::new(from);
        let step = from as f64 / to as f64;
        for i in 0..to {
            let (a, b) = (i as f64 * step, ((i + 1) as f64 * step).min(from as f64));
            let cells = a as usize..(b.ceil() as usize).min(from);
            let share = |k: usize| (b.min((k + 1) as f64) - a.max(k as f64)) / (b - a);
            let shares: Vec<f32> = cells.map(|k| share(k) as f32).collect();
            taps.push(a as isize, &shares, Edge::Nearest);
        }
        taps
    }

    /// By how much they smooth, as the square of a sigma.
    fn spread(&self) -> f64 {
        let (_, shares) = self.run(self.len() / 2);
        let mean = |of: fn(f64) -> f64| -> f64 {
            let each = shares.iter().zip(0..);
            each.map(|(&share, at)| f64::from(share) * of(f64::from(at)))
                .sum()
        };
        mean(|at| at * at) - mean(|at| at).powi(2)
    }

    const fn len(&self) -> usize {
        self.runs.len()
    }

    fn run(&self, i: usize) -> (usize, &[f32]) {
        let (first, start) = self.runs[i];
        let end = self.runs.get(i + 1).map_or(self.shares.len(), |run| run.1);
        (first, &self.shares[start..end])
    }

    /// The cells that any of them has a share of.
    fn used(&self) -> Range<usize> {
        let runs = (0..self.len()).map(|i| self.run(i));
        let runs = runs.filter(|(_, shares)| !shares.is_empty());
        let ends = runs.map(|(first, shares)| (first, first + shares.len()));
        let (low, high) = ends.fold((usize::MAX, 0), |(low, high), (first, end)| {
            (low.min(first), high.max(end))
        });
        low.min(high)..high
    }
}

/// The middles of `to` even steps, by the middles of `from` cells.
fn centres(from: usize, to: usize) -> impl Iterator<Item = f64> {
    let step = from as f64 / to as f64;
    (0..to).map(move |i| (i as f64 + 0.5) * step - 0.5)
}

/// How many values are added up side by side.
const LANES: usize = 32;
/// Cells that are turned at once.
const BLOCK: usize = 16;

/// The sum of the rows of `image` in a run, by their shares.
fn add_rows<T: Texel>(
    image: &Grid<T>,
    (first, shares): (usize, &[f32]),
    columns: &Range<usize>,
    out: &mut [f32],
) {
    let row = |y: usize| T::flat(&image.row(first + y)[columns.clone()]);
    out.fill(0.0);
    let (fours, rest) = shares.as_chunks::<4>();
    for (i, [a, b, c, d]) in fours.iter().enumerate() {
        let [p, q, r, s] = [0, 1, 2, 3].map(|k| row(4 * i + k));
        let rows = p.iter().zip(q).zip(r).zip(s);
        for (out, (((p, q), r), s)) in out.iter_mut().zip(rows) {
            *out += p * a + q * b + r * c + s * d;
        }
    }
    for (i, share) in rest.iter().enumerate() {
        for (out, v) in out.iter_mut().zip(row(4 * fours.len() + i)) {
            *out += v * share;
        }
    }
}

fn add_cells(cells: &[[f32; LANES]], shares: &[f32]) -> [f32; LANES] {
    let mut sum = [0.0; LANES];
    for (cell, &share) in cells.iter().zip(shares) {
        for k in 0..LANES {
            sum[k] += cell[k] * share;
        }
    }
    sum
}

#[must_use]
pub fn resample<T: Texel>(image: &Grid<T>, rows: &Taps, columns: &Taps) -> Grid<T> {
    let (w, used) = (columns.len(), columns.used());
    let mut out = Grid::new(rows.len(), w, T::ZERO);
    if out.is_empty() {
        return out;
    }
    let width = used.len() * T::SIZE;
    let band = LANES / T::SIZE;
    let scratch = || (vec![0.0; band * width], vec![[0.0; LANES]; used.len()]);
    par::chunks(
        out.data_mut(),
        band * w,
        scratch,
        |(sums, cells), i, out| {
            let count = out.len() / w;
            for (y, sum) in (i * band..)
                .zip(sums.chunks_exact_mut(width.max(1)))
                .take(count)
            {
                add_rows(image, rows.run(y), &used, sum);
            }
            // Each cell of a row gets to lie next to those below it.
            for (at, cells) in cells.chunks_mut(BLOCK).enumerate() {
                for (j, sum) in sums.chunks_exact(width.max(1)).take(count).enumerate() {
                    let sum = &sum[at * BLOCK * T::SIZE..];
                    for (cell, values) in cells.iter_mut().zip(sum.chunks_exact(T::SIZE)) {
                        for k in 0..T::SIZE {
                            cell[j * T::SIZE + k] = values[k];
                        }
                    }
                }
            }
            let mut done = [[0.0; LANES]; BLOCK];
            for x in (0..w).step_by(BLOCK) {
                let block = BLOCK.min(w - x);
                for (x, done) in (x..x + block).zip(&mut done) {
                    let (first, shares) = columns.run(x);
                    *done = add_cells(&cells[first.saturating_sub(used.start)..], shares);
                }
                for (j, out) in out.chunks_exact_mut(w).enumerate() {
                    for (out, done) in out[x..x + block].iter_mut().zip(&done) {
                        *out = T::read(&done[j * T::SIZE..]);
                    }
                }
            }
        },
    );
    out
}

/// What a picture that is blank past its edges has at a place between the
/// middles of its cells.
#[must_use]
pub fn bilinear<T: Texel>(image: &Grid<T>, x: f64, y: f64) -> T {
    let (h, w) = image.shape();
    let (left, top) = (x.floor(), y.floor());
    if !(left >= -1.0 && top >= -1.0 && left < w as f64 && top < h as f64) {
        return T::ZERO;
    }
    let (fx, fy) = ((x - left) as f32, (y - top) as f32);
    let cell = |y: isize, x: isize| {
        let at = Edge::Constant.index(y, h).zip(Edge::Constant.index(x, w));
        at.map_or(T::ZERO, |at| image[at])
    };
    let (x, y) = (left as isize, top as isize);
    T::sum([
        (cell(y, x), (1.0 - fy) * (1.0 - fx)),
        (cell(y, x + 1), (1.0 - fy) * fx),
        (cell(y + 1, x), fy * (1.0 - fx)),
        (cell(y + 1, x + 1), fy * fx),
    ])
}

/// Correlates the columns with `down` and the rows with `across`, both of odd
/// length, mirrored at the edges.
#[must_use]
pub fn separable<T: Texel>(image: &Grid<T>, down: &[f32], across: &[f32]) -> Grid<T> {
    let taps = |cells: usize, kernel: &[f32]| {
        let places = (0..cells).map(|i| i as f64);
        Taps::at(cells, Edge::Reflect, kernel, places)
    };
    resample(image, &taps(image.h(), down), &taps(image.w(), across))
}

/// The least that a picture is smoothed by, in cells of its grid. One that is
/// smoothed more is worked out on a coarser grid.
const FINE: f64 = 2.5;

/// A picture smoothed as far each way, mirrored at the edges.
#[must_use]
pub fn gaussian<T: Texel>(image: &Grid<T>, sigma: f64) -> Grid<T> {
    gaussian_axes(image, sigma, sigma)
}

#[must_use]
pub fn gaussian_axes<T: Texel>(image: &Grid<T>, down: f64, across: f64) -> Grid<T> {
    if image.is_empty() {
        return image.clone();
    }
    let axis = |fine: usize, sigma: f64| {
        let coarse = fine.div_ceil(((sigma / FINE) as usize).max(1));
        if coarse == fine {
            return (coarse, gaussian_kernel(sigma, 0));
        }
        let step = fine as f64 / coarse as f64;
        // The two changes of the grid smooth it as well.
        let own = Taps::tents(fine, coarse).spread() + step * step / 3.0;
        (
            coarse,
            gaussian_kernel((sigma * sigma - own).sqrt() / step, 0),
        )
    };
    let ((h, down), (w, across)) = (axis(image.h(), down), axis(image.w(), across));
    let coarse = resized(image, (h, w), Taps::tents);
    let coarse = separable(&coarse, &down, &across);
    resized(&coarse, image.shape(), Taps::spline)
}

fn resized<T: Texel>(
    image: &Grid<T>,
    (h, w): (usize, usize),
    taps: impl Fn(usize, usize) -> Taps,
) -> Grid<T> {
    if image.is_empty() || image.shape() == (h, w) {
        return image.clone();
    }
    let taps = |from: usize, to: usize| {
        if from == to {
            Taps::at(from, Edge::Nearest, &[1.0], (0..to).map(|i| i as f64))
        } else {
            taps(from, to)
        }
    };
    resample(image, &taps(image.h(), h), &taps(image.w(), w))
}

/// Each pixel of a smaller image as the mean of what it covers.
#[must_use]
pub fn shrink<T: Texel>(image: &Grid<T>, shape: (usize, usize)) -> Grid<T> {
    resized(image, shape, Taps::means)
}

#[must_use]
pub fn resize_linear<T: Texel>(image: &Grid<T>, shape: (usize, usize)) -> Grid<T> {
    resized(image, shape, Taps::linear)
}

#[must_use]
pub fn resize_cubic<T: Texel>(image: &Grid<T>, shape: (usize, usize)) -> Grid<T> {
    resized(image, shape, Taps::cubic)
}

#[must_use]
pub fn resize_lanczos<T: Texel>(image: &Grid<T>, shape: (usize, usize)) -> Grid<T> {
    resized(image, shape, Taps::lanczos)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows<T: Copy, const W: usize>(rows: &[[T; W]]) -> Grid<T> {
        Grid::from_fn(rows.len(), W, |y, x| rows[y][x])
    }

    fn assert_close(found: &[f32], wanted: &[f32], by: f32) {
        assert_eq!(found.len(), wanted.len());
        let off = found.iter().zip(wanted).map(|(a, b)| (a - b).abs());
        let off = off.fold(0.0, f32::max);
        assert!(off < by, "{off} {found:?} != {wanted:?}");
    }

    #[test]
    fn a_gaussian_mirrors_at_the_edges() {
        let image = rows(&[
            [0.0f32, 1.0, 4.0, 9.0],
            [16.0, 8.0, 2.0, 15.0],
            [13.0, 13.0, 15.0, 2.0],
        ]);
        let soft = gaussian_axes(&image, 1.0, 0.5);
        let wanted = [5.371_624, 4.043_613, 4.737_46, 9.668_578];
        assert_close(soft.row(0), &wanted, 1e-5);
    }

    #[test]
    fn a_wide_gaussian_on_a_coarser_grid_is_the_same() {
        // More rows than one band has, with a hard edge.
        let image = Grid::from_fn(150, 97, |y, x| {
            let inside = (x as f32 - 40.0).hypot(y as f32 - 66.0) < 30.0;
            let shade = ((y * 31 + x * 17) % 23) as f32 / 23.0;
            [f32::from(u8::from(inside)), shade, 1.0]
        });
        for sigma in [8.0, 20.0, 60.0] {
            let kernel = gaussian_kernel(sigma, 0);
            let direct = separable(&image, &kernel, &kernel);
            let fast = gaussian(&image, sigma);
            let [fast, direct] = [&fast, &direct].map(|grid| grid.data().as_flattened());
            assert_close(fast, direct, 1e-3);
        }
    }

    #[test]
    fn pictures_change_their_size() {
        let image = rows(&[[1.0f32, 2.0, 4.0]]);
        let wanted = [1.0, 1.4, 2.0, 3.2, 4.0];
        assert_close(resize_linear(&image, (1, 5)).data(), &wanted, 1e-5);
        let image = rows(&[[1.0f32, 2.0, 4.0, 8.0], [3.0, 5.0, 7.0, 11.0]]);
        assert_close(resize_linear(&image, (1, 2)).data(), &[2.75, 7.5], 1e-5);
        assert_close(shrink(&image, (1, 3)).data(), &[2.375, 4.5, 8.5], 1e-5);
        let half = [
            -0.109_863, -0.071_777, 0.114_746, 0.426_27, 0.749_512, 0.967_285,
        ];
        let wanted: Vec<f32> = half.into_iter().chain(half.into_iter().rev()).collect();
        let cubic = resize_cubic(&rows(&[[0.0f32, 1.0, 0.0]]), (4, 12));
        assert_close(cubic.row(0), &wanted, 1e-5);
        assert_close(cubic.row(3), &wanted, 1e-5);
    }

    #[test]
    fn a_picture_fades_out_past_its_edges() {
        let image = rows(&[[1.0f32, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 10.0]]);
        let (xs, ys) = ([-0.51, 0.51, 2.26, 9.0], [0.0, 1.013, 2.4, -7.0]);
        let taps = |places: [f64; 4]| Taps::at(3, Edge::Constant, &[1.0], places);
        let all = resample(&image, &taps(ys), &taps(xs));
        for (y, x, &found) in all.cells() {
            assert_close(&[found], &[bilinear(&image, xs[x], ys[y])], 1e-5);
        }
        let known = [(0, 0), (1, 1), (2, 2), (3, 3)].map(|at| all[at]);
        assert_close(&known, &[0.49, 4.549, 4.44, 0.0], 1e-5);
    }
}
