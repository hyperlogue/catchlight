use crate::grid::{Gray, Grid, Mask, Rgb8, Window};
use glam::DVec2;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
