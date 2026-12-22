use crate::grid::{Gray, Grid, Mask, Rgb8, Window};
use crate::ops::par;
use glam::DVec2;

pub type Affine = [[f64; 3]; 2];

pub trait Texel: Copy + Send + Sync {
    const ZERO: Self;

    #[must_use]
    fn add(self, other: Self) -> Self;

    #[must_use]
    fn scale(self, by: f64) -> Self;
}

impl Texel for f32 {
    const ZERO: Self = 0.0;

    fn add(self, other: Self) -> Self {
        self + other
    }

    fn scale(self, by: f64) -> Self {
        self * by as Self
    }
}

impl Texel for f64 {
    const ZERO: Self = 0.0;

    fn add(self, other: Self) -> Self {
        self + other
    }

    fn scale(self, by: f64) -> Self {
        self * by
    }
}

impl<T: Texel, const N: usize> Texel for [T; N] {
    const ZERO: Self = [T::ZERO; N];

    fn add(mut self, other: Self) -> Self {
        for (a, b) in self.iter_mut().zip(other) {
            *a = a.add(b);
        }
        self
    }

    fn scale(self, by: f64) -> Self {
        self.map(|v| v.scale(by))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Border {
    Reflect101,
    Zero,
}

impl Border {
    fn index(self, at: isize, len: usize) -> Option<usize> {
        let n = len as isize;
        if (0..n).contains(&at) {
            return Some(at as usize);
        }
        match self {
            Self::Zero => None,
            Self::Reflect101 if n == 1 => Some(0),
            Self::Reflect101 => {
                let period = 2 * (n - 1);
                let folded = at.rem_euclid(period);
                Some(folded.min(period - folded) as usize)
            }
        }
    }
}

fn gaussian_kernel(sigma: f64, reach: f64) -> Vec<f64> {
    let size = (sigma * reach * 2.0 + 1.0).round_ties_even() as usize | 1;
    let middle = (size / 2) as f64;
    let weights: Vec<f64> = (0..size)
        .map(|i| (-0.5 * ((i as f64 - middle) / sigma).powi(2)).exp())
        .collect();
    let total: f64 = weights.iter().sum();
    weights.into_iter().map(|w| w / total).collect()
}

fn gaussian_kernel_u8(sigma: f64) -> Vec<u32> {
    let weights = gaussian_kernel(sigma, 3.0);
    let middle = weights.len() / 2;
    let mut fixed = vec![0; weights.len()];
    let (mut carry, mut used) = (0.0, 0);
    for i in 0..middle {
        let want = weights[i] * 256.0 + carry;
        let got = want.round_ties_even();
        carry = want - got;
        fixed[i] = got as u32;
        fixed[weights.len() - 1 - i] = got as u32;
        used += 2 * got as u32;
    }
    fixed[middle] = 256 - used;
    fixed
}

#[must_use]
pub fn gaussian_blur<T: Texel>(image: &Grid<T>, sigma: f64, border: Border) -> Grid<T> {
    if image.is_empty() {
        return image.clone();
    }
    let kernel = gaussian_kernel(sigma, 4.0);
    let (h, w) = image.shape();
    let reach = kernel.len() / 2;
    let centre = kernel[reach];
    let columns: Vec<Option<usize>> = (0..w + 2 * reach)
        .map(|i| border.index(i as isize - reach as isize, w))
        .collect();
    let mut across = Grid::new(h, w, T::ZERO);
    let padded = || vec![T::ZERO; columns.len()];
    par::chunks(across.data_mut(), w, padded, |padded, y, out| {
        let row = image.row(y);
        for (value, x) in padded.iter_mut().zip(&columns) {
            *value = x.map_or(T::ZERO, |x| row[x]);
        }
        for (value, &v) in out.iter_mut().zip(&padded[reach..]) {
            *value = v.scale(centre);
        }
        for k in 1..=reach {
            let pairs = padded[reach - k..].iter().zip(&padded[reach + k..]);
            for (value, (&a, &b)) in out.iter_mut().zip(pairs) {
                *value = value.add(a.add(b).scale(kernel[reach + k]));
            }
        }
    });
    let blank = vec![T::ZERO; w];
    let source = |y: isize| border.index(y, h).map_or(&blank[..], |y| across.row(y));
    let mut down = Grid::new(h, w, T::ZERO);
    par::chunks(
        down.data_mut(),
        w,
        || (),
        |(), y, out| {
            for (value, &v) in out.iter_mut().zip(across.row(y)) {
                *value = v.scale(centre);
            }
            for k in 1..=reach {
                let above = source(y as isize - k as isize);
                let below = source((y + k) as isize);
                for (value, (&a, &b)) in out.iter_mut().zip(above.iter().zip(below)) {
                    *value = value.add(a.add(b).scale(kernel[reach + k]));
                }
            }
        },
    );
    down
}

#[must_use]
pub fn gaussian_blur_u8(image: &Grid<u8>, sigma: f64) -> Grid<u8> {
    if image.is_empty() {
        return image.clone();
    }
    let kernel = gaussian_kernel_u8(sigma);
    let (h, w) = image.shape();
    let reach = (kernel.len() / 2) as isize;
    let fold = |i: isize, n: usize| Border::Reflect101.index(i, n).unwrap_or(0);
    let columns: Vec<usize> = (-reach..w as isize + reach).map(|x| fold(x, w)).collect();
    let mut across = Grid::new(h, w, 0u32);
    let mut padded = vec![0u32; columns.len()];
    for y in 0..h {
        for (value, &x) in padded.iter_mut().zip(&columns) {
            *value = u32::from(image[(y, x)]);
        }
        for (k, &weight) in kernel.iter().enumerate() {
            for (out, &v) in across.row_mut(y).iter_mut().zip(&padded[k..]) {
                *out += v * weight;
            }
        }
    }
    let mut sums = vec![0u32; w];
    let mut down = Grid::new(h, w, 0);
    for y in 0..h {
        sums.fill(1 << 15);
        for (k, &weight) in (-reach..).zip(&kernel) {
            for (sum, &v) in sums.iter_mut().zip(across.row(fold(y as isize + k, h))) {
                *sum += v * weight;
            }
        }
        for (out, &sum) in down.row_mut(y).iter_mut().zip(&sums) {
            *out = (sum >> 16).min(255) as u8;
        }
    }
    down
}

#[must_use]
pub fn canny(image: &Grid<u8>, low: i32, high: i32) -> Mask {
    let (h, w) = image.shape();
    let mut edges = Mask::new(h, w, false);
    let mut gradient = Grid::new(h, w, (0i32, 0i32));
    for y in 0..h {
        let rows = [y.saturating_sub(1), y, (y + 1).min(h - 1)].map(|y| image.row(y));
        for x in 0..w {
            let (l, r) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let [above, here, below] = rows.map(|row| [l, x, r].map(|x| i32::from(row[x])));
            gradient[(y, x)] = (
                above[2] - above[0] + 2 * (here[2] - here[0]) + below[2] - below[0],
                below[0] - above[0] + 2 * (below[1] - above[1]) + below[2] - above[2],
            );
        }
    }
    let strength = gradient
        .map(|(gx, gy)| gx.abs() + gy.abs())
        .pad(1, 1, 1, 1, 0);
    let tangent = ((2f64.sqrt() - 1.0) * 32768.0).round() as i64;
    let mut weak = Mask::new(h, w, false);
    let mut open = Vec::new();
    for y in 0..h {
        let (above, here, below) = (strength.row(y), strength.row(y + 1), strength.row(y + 2));
        for x in 0..w {
            let m = here[x + 1];
            if m <= low {
                continue;
            }
            let (gx, gy) = gradient[(y, x)];
            let (ax, ay) = (i64::from(gx.abs()), i64::from(gy.abs()) << 15);
            let peak = if ay < ax * tangent {
                m > here[x] && m >= here[x + 2]
            } else if ay > ax * (tangent + (1 << 16)) {
                m > above[x + 1] && m >= below[x + 1]
            } else if (gx ^ gy) < 0 {
                m > above[x + 2] && m > below[x]
            } else {
                m > above[x] && m > below[x + 2]
            };
            weak[(y, x)] = peak;
            if peak && m > high {
                edges[(y, x)] = true;
                open.push((y, x));
            }
        }
    }
    while let Some((y, x)) = open.pop() {
        for v in y.saturating_sub(1)..(y + 2).min(h) {
            for u in x.saturating_sub(1)..(x + 2).min(w) {
                if weak[(v, u)] && !edges[(v, u)] {
                    edges[(v, u)] = true;
                    open.push((v, u));
                }
            }
        }
    }
    edges
}

const COUNTERCLOCKWISE: [(isize, isize); 8] = [
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
];
const EAST: usize = 0;
const WEST: usize = 4;

const EMPTY: i8 = 0;
const UNSEEN: i8 = 1;
const ENTERED: i8 = 2;
const LEFT: i8 = -2;

const fn neighbour((y, x): (usize, usize), direction: usize) -> (usize, usize) {
    let (dy, dx) = COUNTERCLOCKWISE[direction % 8];
    (y.wrapping_add_signed(dy), x.wrapping_add_signed(dx))
}

fn follow_border(labels: &mut Grid<i8>, start: (usize, usize), gap: usize) -> Vec<(i32, i32)> {
    let mut border = Vec::new();
    let Some(first) = (1..8)
        .map(|k| (gap + 8 - k) % 8)
        .find(|&d| labels[neighbour(start, d)] != EMPTY)
    else {
        labels[start] = LEFT;
        return vec![(start.1 as i32 - 1, start.0 as i32 - 1)];
    };
    let last = neighbour(start, first);
    let (mut at, mut came) = (start, first);
    loop {
        let mut turn = came + 1;
        let mut leaves = false;
        while labels[neighbour(at, turn)] == EMPTY {
            leaves |= turn % 8 == EAST;
            turn += 1;
        }
        if leaves {
            labels[at] = LEFT;
        } else if labels[at] == UNSEEN {
            labels[at] = ENTERED;
        }
        border.push((at.1 as i32 - 1, at.0 as i32 - 1));
        let next = neighbour(at, turn);
        if next == start && at == last {
            return border;
        }
        at = next;
        came = (turn + 4) % 8;
    }
}

fn find_contours(mask: &Mask, all: bool) -> Vec<Vec<(i32, i32)>> {
    let mut labels = mask.map(|&set| i8::from(set)).pad(1, 1, 1, 1, EMPTY);
    let mut found = Vec::new();
    for y in 1..=mask.h() {
        let mut inside = false;
        for x in 1..=mask.w() {
            let value = labels[(y, x)];
            if value == UNSEEN && labels[(y, x - 1)] == EMPTY {
                if all || !inside {
                    found.push(follow_border(&mut labels, (y, x), WEST));
                }
            } else if all && value > 0 && labels[(y, x + 1)] == EMPTY {
                found.push(follow_border(&mut labels, (y, x), EAST));
            }
            match labels[(y, x)] {
                ENTERED => inside = true,
                LEFT => inside = false,
                _ => {}
            }
        }
    }
    found.reverse();
    found
}

#[must_use]
pub fn find_contours_external(mask: &Mask) -> Vec<Vec<(i32, i32)>> {
    find_contours(mask, false)
}

#[must_use]
pub fn find_contours_all(mask: &Mask) -> Vec<Vec<(i32, i32)>> {
    find_contours(mask, true)
}

fn offset(from: (i32, i32), to: (i32, i32)) -> DVec2 {
    DVec2::new(f64::from(to.0 - from.0), f64::from(to.1 - from.1))
}

fn split_chain(points: &[(i32, i32)], ends: (usize, usize), limit: f64, out: &mut Vec<(i32, i32)>) {
    let at = |i: usize| points[i % points.len()];
    let mut open = vec![ends];
    while let Some((first, last)) = open.pop() {
        let chord = offset(at(first), at(last));
        let length = chord.length_squared();
        let (mut worst, mut cut) = (0.0, first);
        for i in first + 1..last {
            let reach = offset(at(first), at(i));
            let along = reach.dot(chord);
            let off = if along <= 0.0 {
                reach.length_squared()
            } else if along >= length {
                (reach - chord).length_squared()
            } else {
                chord.perp_dot(reach).powi(2) / length
            };
            if off > worst {
                (worst, cut) = (off, i);
            }
        }
        if worst <= limit {
            out.push(at(first));
        } else {
            open.push((cut, last));
            open.push((first, cut));
        }
    }
}

fn drop_straight(points: &mut Vec<(i32, i32)>, limit: f64, closed: bool) {
    let n = points.len();
    let skip = usize::from(!closed);
    let mut before = points[(n - 1 + skip) % n];
    let (mut read, mut write, mut left) = (skip, skip, n);
    while read + skip < n && left > 2 {
        let (at, after) = (points[read], points[(read + 1) % n]);
        let chord = offset(before, after);
        let off = chord.perp_dot(offset(before, at));
        let straight = off * off <= 0.5 * limit * chord.length_squared()
            && chord.x != 0.0
            && chord.y != 0.0
            && offset(before, at).dot(offset(at, after)) >= 0.0;
        before = if straight { after } else { at };
        points[write] = before;
        write += 1;
        read += 1 + usize::from(straight);
        left -= usize::from(straight);
    }
    if !closed {
        points[write] = points[read % n];
    }
    points.truncate(left);
}

#[must_use]
pub fn approx_poly(points: &[(i32, i32)], eps: f64, closed: bool) -> Vec<(i32, i32)> {
    let n = points.len();
    if n == 0 {
        return Vec::new();
    }
    let limit = eps * eps;
    let closes = closed || points[0] == points[n - 1];
    let mut out = Vec::new();
    if closes {
        let (mut start, mut far, mut gap) = (0, 0, 0.0);
        for _ in 0..if closed { 3 } else { 1 } {
            start = (start + far) % n;
            (far, gap) = (0, 0.0);
            for k in 1..n {
                let reach = offset(points[start], points[(start + k) % n]).length_squared();
                if reach > gap {
                    (far, gap) = (k, reach);
                }
            }
        }
        if gap <= limit {
            out.push(points[start]);
        } else {
            split_chain(points, (start, start + far), limit, &mut out);
            split_chain(points, (start + far, start + n), limit, &mut out);
        }
    } else {
        split_chain(points, (0, n - 1), limit, &mut out);
        out.push(points[n - 1]);
    }
    if out.len() > 2 {
        drop_straight(&mut out, limit, closes);
    }
    out
}

#[must_use]
pub fn arc_length(points: &[(i32, i32)], closed: bool) -> f64 {
    let wrap = points.len() * usize::from(closed);
    points
        .iter()
        .zip(points.iter().skip(1).chain(&points[..wrap.min(1)]))
        .map(|(&a, &b)| f64::from(offset(a, b).length() as f32))
        .sum()
}

#[must_use]
pub fn contour_area(points: &[(i32, i32)]) -> f64 {
    let cross = |a: (i32, i32), b: (i32, i32)| {
        i64::from(a.0) * i64::from(b.1) - i64::from(a.1) * i64::from(b.0)
    };
    let doubled: i64 = (0..points.len())
        .map(|i| cross(points[i], points[(i + 1) % points.len()]))
        .sum();
    doubled.abs() as f64 / 2.0
}

#[must_use]
pub fn bounding_rect(points: &[DVec2]) -> (i32, i32, i32, i32) {
    let Some(&first) = points.first() else {
        return (0, 0, 0, 0);
    };
    let (lo, hi) = points
        .iter()
        .fold((first, first), |(lo, hi), &p| (lo.min(p), hi.max(p)));
    let (lo, hi) = (lo.floor(), hi.floor());
    let size = hi - lo + 1.0;
    (lo.x as i32, lo.y as i32, size.x as i32, size.y as i32)
}

const FIX_BITS: u32 = 16;
const FIX_ONE: i64 = 1 << FIX_BITS;
const FIX_HALF: i64 = FIX_ONE / 2;

type Fixed = [i64; 2];

fn clip_segment(mut ends: [Fixed; 2], limit: Fixed) -> Option<[Fixed; 2]> {
    for axis in [1, 0] {
        for side in 0..2 {
            let outside = |p: Fixed| (p[0] < 0, p[0] > limit[0], p[1] < 0, p[1] > limit[1]);
            let (a, b) = (outside(ends[0]), outside(ends[1]));
            if (a.0 && b.0) || (a.1 && b.1) || (a.2 && b.2) || (a.3 && b.3) {
                return None;
            }
            let (p, q) = (ends[side], ends[1 - side]);
            let edge = p[axis].clamp(0, limit[axis]);
            if edge != p[axis] {
                let run = (q[1 - axis] - p[1 - axis]) as f64;
                let along = (edge - p[axis]) as f64 * run / (q[axis] - p[axis]) as f64;
                ends[side][axis] = edge;
                ends[side][1 - axis] += along as i64;
            }
        }
    }
    Some(ends)
}

fn plot<T: Copy>(canvas: &mut Grid<T>, [x, y]: Fixed, value: T) {
    let (h, w) = canvas.shape();
    if (0..w as i64).contains(&x) && (0..h as i64).contains(&y) {
        canvas[(y as usize, x as usize)] = value;
    }
}

fn draw_line<T: Copy>(canvas: &mut Grid<T>, ends: [Fixed; 2], value: T) {
    let limit = [canvas.w() as i64 - 1, canvas.h() as i64 - 1];
    let Some([mut a, mut b]) = clip_segment(ends, limit) else {
        return;
    };
    if b[0] < a[0] {
        (a, b) = (b, a);
    }
    let reach = [b[0] - a[0], b[1] - a[1]];
    let major = usize::from(reach[1].abs() > reach[0].abs());
    let (long, short) = (reach[major].abs(), reach[1 - major].abs());
    for i in 0..=long {
        let mut at = a;
        at[major] += i * reach[major].signum();
        let drift = if long == 0 {
            0
        } else {
            (2 * short * i + long - 1) / (2 * long)
        };
        at[1 - major] += drift * reach[1 - major].signum();
        plot(canvas, at, value);
    }
}

fn draw_fixed_line<T: Copy>(canvas: &mut Grid<T>, ends: [Fixed; 2], value: T) {
    let limit = [
        ((canvas.w() as i64) << FIX_BITS) - 1,
        ((canvas.h() as i64) << FIX_BITS) - 1,
    ];
    let Some([mut a, mut b]) = clip_segment(ends, limit) else {
        return;
    };
    let reach = [b[0] - a[0], b[1] - a[1]];
    let major = usize::from(reach[0].abs() <= reach[1].abs());
    if reach[major] < 0 {
        (a, b) = (b, a);
    }
    let long = b[major] - a[major];
    let slope = ((b[1 - major] - a[1 - major]) << FIX_BITS) / (long | 1);
    plot(canvas, b.map(|v| (v + FIX_HALF) >> FIX_BITS), value);
    for i in 0..=long >> FIX_BITS {
        let mut at = [0; 2];
        at[major] = ((a[major] + FIX_HALF) >> FIX_BITS) + i;
        at[1 - major] = (a[1 - major] + FIX_HALF + i * slope) >> FIX_BITS;
        plot(canvas, at, value);
    }
}

fn fill_span<T: Copy>(canvas: &mut Grid<T>, y: i64, x0: i64, x1: i64, value: T) {
    let (h, w) = canvas.shape();
    let (x0, x1) = (x0.max(0), x1.min(w as i64 - 1));
    if (0..h as i64).contains(&y) && x0 <= x1 {
        canvas.row_mut(y as usize)[x0 as usize..=x1 as usize].fill(value);
    }
}

pub fn fill_convex_poly<T: Copy>(
    canvas: &mut Grid<T>,
    points: &[(i32, i32)],
    value: T,
    shift: u32,
) {
    let n = points.len();
    if canvas.is_empty() || n == 0 {
        return;
    }
    let scale = FIX_BITS - shift;
    let corners: Vec<Fixed> = points
        .iter()
        .map(|&(x, y)| [i64::from(x) << scale, i64::from(y) << scale])
        .collect();
    let mut spans = Vec::new();
    for i in 0..n {
        let (a, b) = (corners[(i + n - 1) % n], corners[i]);
        if shift == 0 {
            draw_line(canvas, [a, b].map(|p| p.map(|v| v >> FIX_BITS)), value);
        } else {
            draw_fixed_line(canvas, [a, b], value);
        }
        let (a, b) = if b[1] < a[1] { (b, a) } else { (a, b) };
        let [top, bottom] = [a, b].map(|p| (p[1] + FIX_HALF) >> FIX_BITS);
        if top < bottom {
            let rows = bottom - top;
            let slope = (2 * (b[0] - a[0]) + rows) / (2 * rows);
            spans.push((top, bottom, a[0], slope));
        }
    }
    let (Some(top), Some(bottom)) = (
        spans.iter().map(|s| s.0).min(),
        spans.iter().map(|s| s.1).max(),
    ) else {
        return;
    };
    for y in top.max(0)..bottom.min(canvas.h() as i64) {
        let crossings = spans
            .iter()
            .filter(|s| (s.0..s.1).contains(&y))
            .map(|s| (s.2 + s.3 * (y - s.0) + FIX_HALF) >> FIX_BITS);
        let (x0, x1) = crossings.fold((i64::MAX, i64::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)));
        fill_span(canvas, y, x0, x1, value);
    }
}

pub fn fill_poly<T: Copy>(canvas: &mut Grid<T>, points: &[(i32, i32)], value: T) {
    let n = points.len();
    if canvas.is_empty() || n == 0 {
        return;
    }
    let limit = [canvas.w() as i64 - 1, canvas.h() as i64 - 1];
    let mut edges = Vec::new();
    for i in 0..n {
        let [a, b] =
            [points[(i + n - 1) % n], points[i]].map(|(x, y)| [i64::from(x), i64::from(y)]);
        draw_line(canvas, [a, b], value);
        let (top, bottom) = (a[1].min(b[1]), a[1].max(b[1]));
        if top < bottom {
            let [a, b] = clip_segment([a, b], limit)
                .filter(|[a, b]| a[1] != b[1])
                .unwrap_or([a, b]);
            let slope = ((b[0] - a[0]) << FIX_BITS) / (b[1] - a[1]);
            edges.push((
                top,
                bottom,
                (a[0] << FIX_BITS) + (top - a[1]) * slope,
                slope,
            ));
        }
    }
    let (Some(top), Some(bottom)) = (
        edges.iter().map(|e| e.0).min(),
        edges.iter().map(|e| e.1).max(),
    ) else {
        return;
    };
    let mut crossings = Vec::new();
    for y in top.max(0)..bottom.min(canvas.h() as i64) {
        crossings.clear();
        crossings.extend(
            edges
                .iter()
                .filter(|e| (e.0..e.1).contains(&y))
                .map(|e| e.2 + e.3 * (y - e.0)),
        );
        crossings.sort_unstable();
        for &[left, right] in crossings.as_chunks().0 {
            let start = (left + FIX_ONE - 1) >> FIX_BITS;
            fill_span(canvas, y, start, right >> FIX_BITS, value);
        }
    }
}

#[must_use]
pub fn affine_from_triangles(src: &[DVec2; 3], dst: &[DVec2; 3]) -> Affine {
    let [s0, s1, s2] = src.map(|p| p.as_vec2().as_dvec2());
    let [d0, d1, d2] = dst.map(|p| p.as_vec2().as_dvec2());
    let (u, v) = (s1 - s0, s2 - s0);
    let det = u.perp_dot(v);
    if det == 0.0 {
        return [[0.0; 3]; 2];
    }
    let across = ((d1 - d0) * v.y - (d2 - d0) * u.y) / det;
    let down = ((d2 - d0) * u.x - (d1 - d0) * v.x) / det;
    let shift = d0 - across * s0.x - down * s0.y;
    [[across.x, down.x, shift.x], [across.y, down.y, shift.y]]
}

#[must_use]
pub fn invert_affine(m: &Affine) -> Affine {
    let det = m[0][0] * m[1][1] - m[0][1] * m[1][0];
    let by = if det == 0.0 { 0.0 } else { 1.0 / det };
    let (a, b) = (m[1][1] * by, -m[0][1] * by);
    let (c, d) = (-m[1][0] * by, m[0][0] * by);
    [
        [a, b, -a * m[0][2] - b * m[1][2]],
        [c, d, -c * m[0][2] - d * m[1][2]],
    ]
}

#[must_use]
pub fn bilinear<T: Texel>(image: &Grid<T>, x: f64, y: f64) -> T {
    let (h, w) = image.shape();
    let (left, top) = (x.floor(), y.floor());
    if !(left >= -1.0 && top >= -1.0 && left < w as f64 && top < h as f64) {
        return T::ZERO;
    }
    let (fx, fy) = (x - left, y - top);
    let (x0, y0) = (left as isize, top as isize);
    let at = |y: isize, x: isize| {
        if (0..h as isize).contains(&y) && (0..w as isize).contains(&x) {
            image[(y as usize, x as usize)]
        } else {
            T::ZERO
        }
    };
    let blend = |a: T, b: T, t: f64| a.scale(1.0 - t).add(b.scale(t));
    blend(
        blend(at(y0, x0), at(y0, x0 + 1), fx),
        blend(at(y0 + 1, x0), at(y0 + 1, x0 + 1), fx),
        fy,
    )
}

#[must_use]
pub fn remap<T: Texel>(image: &Grid<T>, x: &Gray, y: &Gray) -> Grid<T> {
    assert_eq!(x.shape(), y.shape());
    Grid::par_from_fn(x.h(), x.w(), |row, column| {
        let at = (row, column);
        bilinear(image, f64::from(x[at]), f64::from(y[at]))
    })
}

fn apply(matrix: &Affine, y: usize, x: usize) -> [f64; 2] {
    matrix.map(|[a, b, c]| a * x as f64 + b * y as f64 + c)
}

#[must_use]
pub fn warp_affine_inverse<T: Texel>(
    image: &Grid<T>,
    matrix: &Affine,
    (h, w): (usize, usize),
) -> Grid<T> {
    Grid::from_fn(h, w, |y, x| {
        let [u, v] = apply(matrix, y, x);
        bilinear(image, u, v)
    })
}

#[must_use]
pub fn warp_affine<T: Texel>(image: &Grid<T>, matrix: &Affine, size: (usize, usize)) -> Grid<T> {
    warp_affine_inverse(image, &invert_affine(matrix), size)
}

#[must_use]
pub fn warp_affine_u8(image: &Grid<u8>, matrix: &Affine, (h, w): (usize, usize)) -> Grid<u8> {
    let source = image.map(|&v| f32::from(v));
    let inverse = invert_affine(matrix);
    Grid::from_fn(h, w, |y, x| {
        let [u, v] = apply(&inverse, y, x).map(|v| f64::from(v as f32));
        bilinear(&source, u, v).round_ties_even() as u8
    })
}

struct Taps<const N: usize>(Vec<([usize; N], [f64; N])>);

impl<const N: usize> Taps<N> {
    fn new(from: usize, to: usize, weights: impl Fn(f64) -> [f64; N]) -> Self {
        let scale = from as f64 / to as f64;
        let before = N as isize / 2 - 1;
        Self(
            (0..to)
                .map(|i| {
                    let at = ((i as f64 + 0.5) * scale - 0.5) as f32;
                    let base = at.floor();
                    let index = std::array::from_fn(|k| {
                        (base as isize + k as isize - before).clamp(0, from as isize - 1) as usize
                    });
                    (index, weights(f64::from(at - base)))
                })
                .collect(),
        )
    }
}

fn resample<T: Texel, const N: usize>(image: &Grid<T>, x: &Taps<N>, y: &Taps<N>) -> Grid<T> {
    let mut across = Grid::new(image.h(), x.0.len(), T::ZERO);
    for row in 0..image.h() {
        let source = image.row(row);
        for (out, (index, weight)) in across.row_mut(row).iter_mut().zip(&x.0) {
            *out = index
                .iter()
                .zip(weight)
                .fold(T::ZERO, |sum, (&i, &w)| sum.add(source[i].scale(w)));
        }
    }
    let mut down = Grid::new(y.0.len(), x.0.len(), T::ZERO);
    for (row, (index, weight)) in y.0.iter().enumerate() {
        for (&i, &w) in index.iter().zip(weight) {
            for (out, &v) in down.row_mut(row).iter_mut().zip(across.row(i)) {
                *out = out.add(v.scale(w));
            }
        }
    }
    down
}

#[must_use]
pub fn resize_linear<T: Texel>(image: &Grid<T>, (h, w): (usize, usize)) -> Grid<T> {
    if image.is_empty() || image.shape() == (h, w) {
        return image.clone();
    }
    if image.shape() == (2 * h, 2 * w) {
        return Grid::from_fn(h, w, |y, x| {
            let (y, x) = (2 * y, 2 * x);
            image[(y, x)]
                .add(image[(y, x + 1)])
                .add(image[(y + 1, x)])
                .add(image[(y + 1, x + 1)])
                .scale(0.25)
        });
    }
    let weights = |t: f64| [1.0 - t, t];
    let x = Taps::new(image.w(), w, weights);
    resample(image, &x, &Taps::new(image.h(), h, weights))
}

#[must_use]
pub fn resize_cubic<T: Texel>(image: &Grid<T>, (h, w): (usize, usize)) -> Grid<T> {
    if image.is_empty() || image.shape() == (h, w) {
        return image.clone();
    }
    let weights = |t: f64| {
        let near = |d: f64| (1.25 * d - 2.25) * d * d + 1.0;
        let far = |d: f64| ((-0.75 * d + 3.75) * d - 6.0) * d + 3.0;
        let [a, b, c] = [far(t + 1.0), near(t), near(1.0 - t)];
        [a, b, c, 1.0 - a - b - c]
    };
    let x = Taps::new(image.w(), w, weights);
    resample(image, &x, &Taps::new(image.h(), h, weights))
}

struct Histogram {
    coarse: [u16; 16],
    fine: [u16; 256],
}

impl Histogram {
    const EMPTY: Self = Self {
        coarse: [0; 16],
        fine: [0; 256],
    };

    fn add(&mut self, other: &Self) {
        for (a, b) in self.fine.iter_mut().zip(&other.fine) {
            *a = a.wrapping_add(*b);
        }
        for (a, b) in self.coarse.iter_mut().zip(&other.coarse) {
            *a = a.wrapping_add(*b);
        }
    }

    fn replace(&mut self, old: &Self, new: &Self) {
        for (a, (b, c)) in self.fine.iter_mut().zip(old.fine.iter().zip(&new.fine)) {
            *a = a.wrapping_sub(*b).wrapping_add(*c);
        }
        for (a, (b, c)) in self
            .coarse
            .iter_mut()
            .zip(old.coarse.iter().zip(&new.coarse))
        {
            *a = a.wrapping_sub(*b).wrapping_add(*c);
        }
    }

    fn insert(&mut self, value: u8) {
        self.fine[usize::from(value)] += 1;
        self.coarse[usize::from(value >> 4)] += 1;
    }

    fn remove(&mut self, value: u8) {
        self.fine[usize::from(value)] -= 1;
        self.coarse[usize::from(value >> 4)] -= 1;
    }

    const fn nth(&self, mut rank: u16) -> u8 {
        let mut bin = 0;
        while rank >= self.coarse[bin] {
            rank -= self.coarse[bin];
            bin += 1;
        }
        let mut value = 16 * bin;
        while rank >= self.fine[value] {
            rank -= self.fine[value];
            value += 1;
        }
        value as u8
    }
}

#[must_use]
pub fn median_blur(image: &Rgb8, size: usize) -> Rgb8 {
    assert!(size % 2 == 1 && size < 256);
    let (h, w) = image.shape();
    let reach = size / 2;
    if image.is_empty() || reach == 0 {
        return image.clone();
    }
    let mut out = image.clone();
    let rank = (size * size / 2) as u16;
    let clamp = |i: usize, n: usize| i.saturating_sub(reach).min(n - 1);
    for c in 0..3 {
        let mut columns: Vec<Histogram> = (0..w).map(|_| Histogram::EMPTY).collect();
        for (x, column) in columns.iter_mut().enumerate() {
            for i in 0..size {
                column.insert(image[(clamp(i, h), x)][c]);
            }
        }
        for y in 0..h {
            if y > 0 {
                let (old, new) = (clamp(y - 1, h), clamp(y - 1 + size, h));
                for (x, column) in columns.iter_mut().enumerate() {
                    column.remove(image[(old, x)][c]);
                    column.insert(image[(new, x)][c]);
                }
            }
            let mut window = Histogram::EMPTY;
            for i in 0..size {
                window.add(&columns[clamp(i, w)]);
            }
            out[(y, 0)][c] = window.nth(rank);
            for x in 1..w {
                window.replace(&columns[clamp(x - 1, w)], &columns[clamp(x - 1 + size, w)]);
                out[(y, x)][c] = window.nth(rank);
            }
        }
    }
    out
}

fn window_has(mask: &Mask, size: usize, wanted: bool) -> Mask {
    assert!(size % 2 == 1);
    let reach = size / 2;
    let (h, w) = mask.shape();
    let mut across = Mask::new(h, w, false);
    for y in 0..h {
        let row = mask.row(y);
        let mut count = row.iter().take(reach).filter(|&&v| v == wanted).count();
        for (x, out) in across.row_mut(y).iter_mut().enumerate() {
            count += usize::from(row.get(x + reach) == Some(&wanted));
            *out = count > 0;
            count -= usize::from(x >= reach && row[x - reach] == wanted);
        }
    }
    let mut counts = vec![0usize; w];
    for y in 0..reach.min(h) {
        for (count, &hit) in counts.iter_mut().zip(across.row(y)) {
            *count += usize::from(hit);
        }
    }
    let mut out = Mask::new(h, w, false);
    for y in 0..h {
        if y + reach < h {
            for (count, &hit) in counts.iter_mut().zip(across.row(y + reach)) {
                *count += usize::from(hit);
            }
        }
        for (value, &count) in out.row_mut(y).iter_mut().zip(&counts) {
            *value = count > 0;
        }
        if y >= reach {
            for (count, &hit) in counts.iter_mut().zip(across.row(y - reach)) {
                *count -= usize::from(hit);
            }
        }
    }
    out
}

#[must_use]
pub fn dilate(mask: &Mask, size: usize) -> Mask {
    window_has(mask, size, true)
}

#[must_use]
pub fn erode(mask: &Mask, size: usize) -> Mask {
    window_has(mask, size, false).not()
}

#[must_use]
pub fn morph_close(mask: &Mask, size: usize) -> Mask {
    erode(&dilate(mask, size), size)
}

#[must_use]
pub fn distance_l2_3(mask: &Mask) -> Gray {
    const SIDE: f32 = 0.955;
    const DIAGONAL: f32 = 1.3693;
    let (h, w) = mask.shape();
    let mut out = mask
        .map(|&set| if set { f32::MAX } else { 0.0 })
        .pad(1, 1, 1, 1, f32::MAX);
    for y in 1..=h {
        for x in 1..=w {
            out[(y, x)] = out[(y, x)]
                .min(out[(y - 1, x - 1)] + DIAGONAL)
                .min(out[(y - 1, x)] + SIDE)
                .min(out[(y - 1, x + 1)] + DIAGONAL)
                .min(out[(y, x - 1)] + SIDE);
        }
    }
    for y in (1..=h).rev() {
        for x in (1..=w).rev() {
            out[(y, x)] = out[(y, x)]
                .min(out[(y + 1, x + 1)] + DIAGONAL)
                .min(out[(y + 1, x)] + SIDE)
                .min(out[(y + 1, x - 1)] + DIAGONAL)
                .min(out[(y, x + 1)] + SIDE);
        }
    }
    out.crop(Window {
        y0: 1,
        y1: h + 1,
        x0: 1,
        x1: w + 1,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Component {
    pub area: usize,
    pub bounds: Window,
    pub centre: DVec2,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Components {
    pub labels: Grid<u32>,
    pub stats: Vec<Component>,
}

#[must_use]
pub fn components_with_stats(mask: &Mask) -> Components {
    let (h, w) = mask.shape();
    let mut labels = Grid::new(h, w, 0);
    let mut count = 0;
    let mut open = Vec::new();
    for block in 0..h.div_ceil(2) * w.div_ceil(2) {
        let (y, x) = (2 * (block / w.div_ceil(2)), 2 * (block % w.div_ceil(2)));
        let corners = [(y, x), (y, x + 1), (y + 1, x), (y + 1, x + 1)];
        for seed in corners {
            if seed.0 >= h || seed.1 >= w || !mask[seed] || labels[seed] != 0 {
                continue;
            }
            count += 1;
            labels[seed] = count;
            open.push(seed);
            while let Some((y, x)) = open.pop() {
                for v in y.saturating_sub(1)..(y + 2).min(h) {
                    for u in x.saturating_sub(1)..(x + 2).min(w) {
                        if mask[(v, u)] && labels[(v, u)] == 0 {
                            labels[(v, u)] = count;
                            open.push((v, u));
                        }
                    }
                }
            }
        }
    }
    let mut stats: Vec<Option<Component>> = vec![None; count as usize + 1];
    for (y, x, &label) in labels.cells() {
        let here = DVec2::new(x as f64, y as f64);
        let found = stats[label as usize].get_or_insert(Component {
            area: 0,
            bounds: Window {
                y0: y,
                y1: y + 1,
                x0: x,
                x1: x + 1,
            },
            centre: DVec2::ZERO,
        });
        found.area += 1;
        found.bounds.x0 = found.bounds.x0.min(x);
        found.bounds.x1 = found.bounds.x1.max(x + 1);
        found.bounds.y1 = y + 1;
        found.centre += here;
    }
    let stats = stats
        .into_iter()
        .map(|found| {
            found.map_or(
                Component {
                    area: 0,
                    bounds: Window {
                        y0: 0,
                        y1: 0,
                        x0: 0,
                        x1: 0,
                    },
                    centre: DVec2::NAN,
                },
                |found| Component {
                    centre: found.centre / found.area as f64,
                    ..found
                },
            )
        })
        .collect();
    Components { labels, stats }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows<T: Copy, const W: usize>(rows: &[[T; W]]) -> Grid<T> {
        Grid::from_fn(rows.len(), W, |y, x| rows[y][x])
    }

    fn mask(art: &[&str]) -> Mask {
        Grid::from_fn(art.len(), art[0].len(), |y, x| art[y].as_bytes()[x] == b'#')
    }

    fn drawn(h: usize, w: usize, draw: impl FnOnce(&mut Mask)) -> Mask {
        let mut canvas = Mask::new(h, w, false);
        draw(&mut canvas);
        canvas
    }

    fn assert_close(found: &[f32], wanted: &[f32]) {
        assert_eq!(found.len(), wanted.len());
        for (a, b) in found.iter().zip(wanted) {
            assert!((a - b).abs() < 1e-5, "{found:?} != {wanted:?}");
        }
    }

    #[test]
    fn gaussian_blur_u8_uses_the_fixed_point_kernel() {
        let image = rows(&[[0, 0, 0, 255, 0, 10, 200]]);
        let wide = gaussian_blur_u8(&image, 1.0);
        assert_eq!(wide.data(), [2, 14, 62, 103, 75, 67, 87]);
        let narrow = gaussian_blur_u8(&image, 0.45);
        assert_eq!(narrow.data(), [0, 0, 19, 217, 20, 23, 172]);
    }

    #[test]
    fn gaussian_blur_handles_both_borders() {
        let image = rows(&[[1.0f32, 2.0, 4.0, 8.0]]);
        assert_close(
            gaussian_blur(&image, 0.5, Border::Reflect101).data(),
            &[1.214_485, 2.108_034, 4.212_11, 7.145_227],
        );
        assert_close(
            gaussian_blur(&image, 0.5, Border::Zero).data(),
            &[0.786_986, 1.657_703, 3.312_292, 5.284_888],
        );
    }

    #[test]
    fn canny_outlines_a_disc() {
        let image = Grid::from_fn(9, 11, |y, x| {
            let (dx, dy) = (x as i32 - 5, y as i32 - 4);
            if y >= 6 && x >= 8 {
                35
            } else if dx * dx + dy * dy < 10 {
                255
            } else {
                0
            }
        });
        let wanted = mask(&[
            "...........",
            "....###....",
            "...#...#...",
            "..#.....#..",
            "..#.....#..",
            "..#.....#..",
            "...#...#...",
            "....###....",
            "...........",
        ]);
        assert_eq!(canny(&image, 80, 160), wanted);
    }

    #[test]
    fn contours_keep_start_direction_and_order() {
        let image = mask(&["#####...", "#...#.#.", "#.#.#..#", "#...#...", "#####..."]);
        let stroke = vec![(6, 1), (7, 2)];
        let outer = vec![
            (0, 0),
            (0, 1),
            (0, 2),
            (0, 3),
            (0, 4),
            (1, 4),
            (2, 4),
            (3, 4),
            (4, 4),
            (4, 3),
            (4, 2),
            (4, 1),
            (4, 0),
            (3, 0),
            (2, 0),
            (1, 0),
        ];
        let hole = vec![
            (0, 1),
            (1, 0),
            (2, 0),
            (3, 0),
            (4, 1),
            (4, 2),
            (4, 3),
            (3, 4),
            (2, 4),
            (1, 4),
            (0, 3),
            (0, 2),
        ];
        assert_eq!(
            find_contours_external(&image),
            [stroke.clone(), outer.clone()]
        );
        assert_eq!(
            find_contours_all(&image),
            [vec![(2, 2)], stroke, hole, outer]
        );
    }

    #[test]
    fn approx_poly_measures_to_the_segment() {
        let spike = [(1, 22), (0, 24), (1, 23)];
        assert_eq!(approx_poly(&spike, 1.0, false), spike);
        let ring = [
            (0, 0),
            (4, 1),
            (8, 0),
            (9, 5),
            (8, 9),
            (4, 8),
            (0, 9),
            (0, 4),
        ];
        assert_eq!(
            approx_poly(&ring, 1.0, true),
            [(0, 0), (8, 0), (8, 9), (0, 9)]
        );
        assert!((arc_length(&ring, true) - 34.714_547_157).abs() < 1e-9);
        assert!((arc_length(&ring, false) - 30.714_547_157).abs() < 1e-9);
        assert_eq!(contour_area(&ring), 68.5);
    }

    #[test]
    fn convex_fill_covers_the_boundary() {
        let whole = drawn(7, 9, |c| {
            fill_convex_poly(c, &[(1, 0), (7, 2), (3, 6)], true, 0);
        });
        assert_eq!(
            whole,
            mask(&[
                ".##......",
                ".#####...",
                "..######.",
                "..#####..",
                "..####...",
                "...##....",
                "...#.....",
            ])
        );
        let quarter = drawn(7, 9, |c| {
            fill_convex_poly(c, &[(5, 2), (30, 9), (13, 23)], true, 2);
        });
        assert_eq!(
            quarter,
            mask(&[
                ".........",
                ".####....",
                "..#######",
                "..#####..",
                "..####...",
                "...##....",
                "...#.....",
            ])
        );
        let clipped = drawn(7, 9, |c| {
            fill_convex_poly(c, &[(-3, 1), (11, 3), (4, 9)], true, 0);
        });
        assert_eq!(
            clipped,
            mask(&[
                ".........",
                "###......",
                "#######..",
                "#########",
                "#########",
                ".########",
                ".########",
            ])
        );
    }

    #[test]
    fn fill_poly_handles_notches_and_clipping() {
        let notched = drawn(7, 9, |c| {
            fill_poly(c, &[(0, 0), (8, 0), (8, 6), (4, 2), (0, 6)], true);
        });
        assert_eq!(
            notched,
            mask(&[
                "#########",
                "#########",
                "#########",
                "####.####",
                "###...###",
                "##.....##",
                "#.......#",
            ])
        );
        let clipped = drawn(10, 10, |c| {
            fill_poly(c, &[(1, 2), (15, 4), (0, 8)], true);
        });
        assert_eq!(
            clipped,
            mask(&[
                "..........",
                "..........",
                ".###......",
                ".#######..",
                ".#########",
                "##########",
                "########..",
                "#####.....",
                "##........",
                "..........",
            ])
        );
    }

    #[test]
    fn triangles_give_their_affine_and_bounds() {
        let src = [(0.0, 0.0), (4.0, 0.0), (0.0, 2.0)].map(DVec2::from);
        let dst = [(1.0, 1.0), (5.0, 3.0), (0.0, 5.0)].map(DVec2::from);
        assert_eq!(
            affine_from_triangles(&src, &dst),
            [[1.0, -0.5, 1.0], [0.5, 2.0, 1.0]]
        );
        let points = [(1.5, 2.0), (4.0, 5.2), (3.0, 3.0)].map(DVec2::from);
        assert_eq!(bounding_rect(&points), (1, 2, 4, 4));
    }

    #[test]
    fn warps_interpolate_without_quantising() {
        let image = rows(&[[1.0f32, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 10.0]]);
        let matrix = [[1.0, 0.0, 0.3], [0.0, 1.0, -0.4]];
        assert_close(
            warp_affine(&image, &matrix, (3, 3)).data(),
            &[1.54, 2.9, 3.9, 3.64, 5.9, 7.18, 2.94, 4.62, 5.64],
        );
        assert_close(
            warp_affine_inverse(&image, &matrix, (3, 3)).data(),
            &[0.78, 1.38, 1.26, 3.1, 4.1, 3.36, 6.1, 7.28, 5.88],
        );
        let (x, y) = (rows(&[[-0.51, 0.51, 2.26]]), rows(&[[0.0, 1.013, 2.4]]));
        assert_close(remap(&image, &x, &y).data(), &[0.49, 4.549, 4.44]);
        let image = rows(&[[0, 100, 200], [50, 250, 10], [90, 5, 70]]);
        assert_eq!(
            warp_affine_u8(&image, &matrix, (3, 3)).data(),
            [14, 118, 135, 46, 126, 69, 38, 18, 30]
        );
    }

    #[test]
    fn resize_matches_linear_and_cubic() {
        let image = rows(&[[1.0f32, 2.0, 4.0]]);
        assert_close(
            resize_linear(&image, (1, 5)).data(),
            &[1.0, 1.4, 2.0, 3.2, 4.0],
        );
        let image = rows(&[[1.0f32, 2.0, 4.0, 8.0], [3.0, 5.0, 7.0, 11.0]]);
        assert_close(resize_linear(&image, (1, 2)).data(), &[2.75, 7.5]);
        let half = [
            -0.109_863, -0.071_777, 0.114_746, 0.426_27, 0.749_512, 0.967_285,
        ];
        let wanted: Vec<f32> = half.into_iter().chain(half.into_iter().rev()).collect();
        let cubic = resize_cubic(&rows(&[[0.0f32, 1.0, 0.0]]), (4, 12));
        assert_close(cubic.row(0), &wanted);
        assert_close(cubic.row(3), &wanted);
    }

    #[test]
    fn median_blur_replicates_the_border() {
        let image = Grid::from_fn(3, 3, |y, x| {
            std::array::from_fn(|c| ((9 * y + 3 * x + c) * 7 % 101) as u8)
        });
        assert_eq!(
            median_blur(&image, 3).data(),
            [
                [21, 28, 35],
                [21, 28, 35],
                [42, 49, 56],
                [25, 32, 39],
                [42, 49, 56],
                [42, 49, 56],
                [46, 53, 60],
                [46, 53, 60],
                [67, 74, 81],
            ]
        );
    }

    #[test]
    fn morphology_ignores_pixels_outside_the_image() {
        let image = mask(&["#.#....", ".......", "....###", "....###", "....###"]);
        assert_eq!(
            morph_close(&image, 3),
            mask(&["###....", ".......", "....###", "....###", "....###"])
        );
        assert_eq!(
            erode(&image, 3),
            mask(&[".......", ".......", ".......", ".....##", ".....##"])
        );
    }

    #[test]
    fn distance_uses_the_3x3_chamfer_weights() {
        let image = Grid::from_fn(3, 4, |y, x| y + x > 0);
        assert_close(
            distance_l2_3(&image).data(),
            &[
                0.0, 0.955, 1.91, 2.865, 0.955, 1.3693, 2.3243, 3.2793, 1.91, 2.3243, 2.7386,
                3.6936,
            ],
        );
    }

    #[test]
    fn components_are_numbered_by_their_first_block() {
        let found = components_with_stats(&mask(&["...#", "#...", "#.#."]));
        assert_eq!(found.labels.data(), [0, 0, 0, 2, 1, 0, 0, 0, 1, 0, 3, 0]);
        let areas: Vec<usize> = found.stats.iter().map(|s| s.area).collect();
        assert_eq!(areas, [8, 2, 1, 1]);
        assert_eq!(found.stats[0].centre, DVec2::new(1.625, 0.875));
        assert_eq!(found.stats[1].centre, DVec2::new(0.0, 1.5));
        let bounds = found.stats[1].bounds;
        assert_eq!((bounds.y0, bounds.y1, bounds.x0, bounds.x1), (1, 3, 0, 1));
    }
}
