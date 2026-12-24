use std::ops::{Index, IndexMut, Range};

use crate::ops::par;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Grid<T> {
    h: usize,
    w: usize,
    data: Vec<T>,
}

pub type Mask = Grid<bool>;
pub type Gray = Grid<f32>;
pub type Rgb = Grid<[f32; 3]>;
pub type Rgb8 = Grid<[u8; 3]>;
pub type Rgba8 = Grid<[u8; 4]>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub y0: usize,
    pub y1: usize,
    pub x0: usize,
    pub x1: usize,
}

impl Window {
    #[must_use]
    pub const fn h(&self) -> usize {
        self.y1 - self.y0
    }

    #[must_use]
    pub const fn w(&self) -> usize {
        self.x1 - self.x0
    }

    /// Where a cell of it lies in the grid it is a window of.
    #[must_use]
    pub const fn at(&self, (y, x): (usize, usize)) -> (usize, usize) {
        (self.y0 + y, self.x0 + x)
    }

    /// What `f` gives for each of its cells, by their place in that grid.
    pub fn each<T>(&self, mut f: impl FnMut((usize, usize)) -> T) -> Grid<T> {
        Grid::from_fn(self.h(), self.w(), |y, x| f(self.at((y, x))))
    }

    #[must_use]
    pub fn grown(&self, by: usize, (h, w): (usize, usize)) -> Self {
        Self {
            y0: self.y0.saturating_sub(by),
            y1: (self.y1 + by).min(h),
            x0: self.x0.saturating_sub(by),
            x1: (self.x1 + by).min(w),
        }
    }
}

pub trait Real: Copy + PartialOrd + Default + Send + Sync {
    fn to_f64(self) -> f64;
    fn from_f64(value: f64) -> Self;
}

impl Real for f32 {
    fn to_f64(self) -> f64 {
        f64::from(self)
    }

    fn from_f64(value: f64) -> Self {
        value as Self
    }
}

impl Real for f64 {
    fn to_f64(self) -> f64 {
        self
    }

    fn from_f64(value: f64) -> Self {
        value
    }
}

impl Real for u8 {
    fn to_f64(self) -> f64 {
        f64::from(self)
    }

    fn from_f64(value: f64) -> Self {
        value as Self
    }
}

impl<T> Index<(usize, usize)> for Grid<T> {
    type Output = T;

    fn index(&self, (y, x): (usize, usize)) -> &T {
        debug_assert!(x < self.w);
        &self.data[y * self.w + x]
    }
}

impl<T> IndexMut<(usize, usize)> for Grid<T> {
    fn index_mut(&mut self, (y, x): (usize, usize)) -> &mut T {
        debug_assert!(x < self.w);
        &mut self.data[y * self.w + x]
    }
}

impl<T> Grid<T> {
    #[must_use]
    pub const fn h(&self) -> usize {
        self.h
    }

    #[must_use]
    pub const fn w(&self) -> usize {
        self.w
    }

    #[must_use]
    pub const fn shape(&self) -> (usize, usize) {
        (self.h, self.w)
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    #[must_use]
    pub fn data(&self) -> &[T] {
        &self.data
    }

    pub fn data_mut(&mut self) -> &mut [T] {
        &mut self.data
    }

    #[must_use]
    pub fn into_data(self) -> Vec<T> {
        self.data
    }

    #[must_use]
    pub fn row(&self, y: usize) -> &[T] {
        &self.data[y * self.w..(y + 1) * self.w]
    }

    pub fn row_mut(&mut self, y: usize) -> &mut [T] {
        &mut self.data[y * self.w..(y + 1) * self.w]
    }

    #[must_use]
    pub fn from_vec(h: usize, w: usize, data: Vec<T>) -> Option<Self> {
        (h.checked_mul(w) == Some(data.len())).then_some(Self { h, w, data })
    }

    pub fn from_fn(h: usize, w: usize, mut f: impl FnMut(usize, usize) -> T) -> Self {
        let mut data = Vec::with_capacity(h * w);
        for y in 0..h {
            for x in 0..w {
                data.push(f(y, x));
            }
        }
        Self { h, w, data }
    }

    /// [`Self::from_fn`] on every core.
    pub fn par_from_fn(h: usize, w: usize, f: impl Fn(usize, usize) -> T + Send + Sync) -> Self
    where
        T: Send,
    {
        let data = par::range(h * w, |i| f(i / w, i % w));
        Self { h, w, data }
    }

    /// [`Self::map`] on every core.
    pub fn par_map<U: Send>(&self, f: impl Fn(&T) -> U + Send + Sync) -> Grid<U>
    where
        T: Sync,
    {
        Grid {
            h: self.h,
            w: self.w,
            data: par::range(self.data.len(), |i| f(&self.data[i])),
        }
    }

    /// A grid as large as this one, of what `f` gives for the place of each
    /// cell.
    pub fn like<U>(&self, mut f: impl FnMut((usize, usize)) -> U) -> Grid<U> {
        Grid::from_fn(self.h, self.w, |y, x| f((y, x)))
    }

    /// [`Self::like`] on every core.
    pub fn par_like<U: Send>(&self, f: impl Fn((usize, usize)) -> U + Send + Sync) -> Grid<U> {
        Grid::par_from_fn(self.h, self.w, |y, x| f((y, x)))
    }

    pub fn map<U>(&self, f: impl FnMut(&T) -> U) -> Grid<U> {
        Grid {
            h: self.h,
            w: self.w,
            data: self.data.iter().map(f).collect(),
        }
    }

    pub fn zip<U, V>(&self, other: &Grid<U>, mut f: impl FnMut(&T, &U) -> V) -> Grid<V> {
        assert_eq!(self.shape(), other.shape());
        Grid {
            h: self.h,
            w: self.w,
            data: self
                .data
                .iter()
                .zip(&other.data)
                .map(|(a, b)| f(a, b))
                .collect(),
        }
    }

    pub fn zip_apply<U>(&mut self, other: &Grid<U>, mut f: impl FnMut(&mut T, &U)) {
        assert_eq!(self.shape(), other.shape());
        for (a, b) in self.data.iter_mut().zip(&other.data) {
            f(a, b);
        }
    }

    pub fn cells(&self) -> impl Iterator<Item = (usize, usize, &T)> {
        let w = self.w.max(1);
        self.data
            .iter()
            .enumerate()
            .map(move |(i, value)| (i / w, i % w, value))
    }

    pub fn cells_mut(&mut self) -> impl Iterator<Item = (usize, usize, &mut T)> {
        let w = self.w.max(1);
        let cells = self.data.iter_mut().enumerate();
        cells.map(move |(i, value)| (i / w, i % w, value))
    }

    #[must_use]
    pub fn bounds_where(&self, keep: impl Fn(&T) -> bool) -> Option<Window> {
        let mut found: Option<Window> = None;
        for y in 0..self.h {
            let row = self.row(y);
            if let Some(x0) = row.iter().position(&keep) {
                let x1 = row[x0 + 1..]
                    .iter()
                    .rposition(&keep)
                    .map_or(x0 + 1, |x| x0 + x + 2);
                let bounds = found.get_or_insert(Window {
                    y0: y,
                    y1: y + 1,
                    x0,
                    x1,
                });
                bounds.x0 = bounds.x0.min(x0);
                bounds.x1 = bounds.x1.max(x1);
                bounds.y1 = y + 1;
            }
        }
        found
    }
}

impl<T: Clone> Grid<T> {
    #[must_use]
    pub fn new(h: usize, w: usize, fill: T) -> Self {
        Self {
            h,
            w,
            data: vec![fill; h * w],
        }
    }

    #[must_use]
    pub fn crop(&self, window: Window) -> Self {
        let mut data = Vec::with_capacity(window.h() * window.w());
        for y in window.y0..window.y1 {
            data.extend_from_slice(&self.row(y)[window.x0..window.x1]);
        }
        Self {
            h: window.h(),
            w: window.w(),
            data,
        }
    }

    #[must_use]
    pub fn crop_rows(&self, rows: Range<usize>) -> Self {
        Self {
            h: rows.len(),
            w: self.w,
            data: self.data[rows.start * self.w..rows.end * self.w].to_vec(),
        }
    }

    pub fn paste(&mut self, y0: usize, x0: usize, tile: &Self) {
        for y in 0..tile.h {
            self.row_mut(y0 + y)[x0..x0 + tile.w].clone_from_slice(tile.row(y));
        }
    }

    #[must_use]
    pub fn pad(&self, top: usize, bottom: usize, left: usize, right: usize, fill: T) -> Self {
        let mut out = Self::new(self.h + top + bottom, self.w + left + right, fill);
        out.paste(top, left, self);
        out
    }

    #[must_use]
    pub fn pad_edge(&self, by: usize) -> Self {
        Self::from_fn(self.h + 2 * by, self.w + 2 * by, |y, x| {
            let y = y.saturating_sub(by).min(self.h - 1);
            let x = x.saturating_sub(by).min(self.w - 1);
            self[(y, x)].clone()
        })
    }

    #[must_use]
    pub fn transpose(&self) -> Self {
        Self::from_fn(self.w, self.h, |y, x| self[(x, y)].clone())
    }

    #[must_use]
    pub fn column(&self, x: usize) -> Vec<T> {
        (0..self.h).map(|y| self[(y, x)].clone()).collect()
    }

    #[must_use]
    pub fn select(&self, mask: &Mask) -> Vec<T> {
        assert_eq!(self.shape(), mask.shape());
        self.data
            .iter()
            .zip(&mask.data)
            .filter(|(_, keep)| **keep)
            .map(|(value, _)| value.clone())
            .collect()
    }

    pub fn fill_where(&mut self, mask: &Mask, value: T) {
        self.zip_apply(mask, |out, &keep| {
            if keep {
                *out = value.clone();
            }
        });
    }
}

impl Mask {
    #[must_use]
    pub fn any(&self) -> bool {
        self.data.contains(&true)
    }

    #[must_use]
    pub fn count(&self) -> usize {
        self.data.iter().filter(|&&set| set).count()
    }

    #[must_use]
    pub fn and(&self, other: &Self) -> Self {
        self.zip(other, |&a, &b| a && b)
    }

    #[must_use]
    pub fn or(&self, other: &Self) -> Self {
        self.zip(other, |&a, &b| a || b)
    }

    #[must_use]
    pub fn and_not(&self, other: &Self) -> Self {
        self.zip(other, |&a, &b| a && !b)
    }

    #[must_use]
    pub fn not(&self) -> Self {
        self.map(|&a| !a)
    }

    #[must_use]
    pub fn to_gray(&self) -> Gray {
        self.map(|&set| f32::from(u8::from(set)))
    }

    #[must_use]
    pub fn points(&self) -> Vec<(usize, usize)> {
        self.cells()
            .filter(|(_, _, set)| **set)
            .map(|(y, x, _)| (y, x))
            .collect()
    }

    #[must_use]
    pub fn bounds(&self) -> Option<Window> {
        self.bounds_where(|&set| set)
    }

    #[must_use]
    pub fn any_row(&self) -> Vec<bool> {
        (0..self.h).map(|y| self.row(y).contains(&true)).collect()
    }

    #[must_use]
    pub fn any_column(&self) -> Vec<bool> {
        let mut out = vec![false; self.w];
        for y in 0..self.h {
            for (seen, &set) in out.iter_mut().zip(self.row(y)) {
                *seen |= set;
            }
        }
        out
    }
}

impl Rgba8 {
    #[must_use]
    pub fn alpha(&self) -> Grid<u8> {
        self.map(|p| p[3])
    }

    #[must_use]
    pub fn alpha_unit(&self) -> Gray {
        self.map(|p| f32::from(p[3]) / 255.0)
    }

    #[must_use]
    pub fn rgb(&self) -> Rgb {
        self.map(|p| [f32::from(p[0]), f32::from(p[1]), f32::from(p[2])])
    }

    #[must_use]
    pub fn rgb8(&self) -> Rgb8 {
        self.map(|p| [p[0], p[1], p[2]])
    }

    pub fn set_rgb(&mut self, rgb: &Rgb) {
        self.zip_apply(rgb, |out, value| {
            for c in 0..3 {
                out[c] = value[c].clamp(0.0, 255.0) as u8;
            }
        });
    }

    pub fn set_alpha(&mut self, alpha: &Grid<u8>) {
        self.zip_apply(alpha, |out, &value| out[3] = value);
    }
}

impl Rgb8 {
    #[must_use]
    pub fn to_rgb(&self) -> Rgb {
        self.map(|p| p.map(f32::from))
    }
}

impl Rgb {
    #[must_use]
    pub fn channel(&self, c: usize) -> Gray {
        self.map(|p| p[c])
    }

    #[must_use]
    pub fn from_channels(channels: &[Gray; 3]) -> Self {
        Self::from_fn(channels[0].h, channels[0].w, |y, x| {
            [
                channels[0][(y, x)],
                channels[1][(y, x)],
                channels[2][(y, x)],
            ]
        })
    }
}
