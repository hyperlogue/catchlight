use crate::grid::{Grid, Mask, Rgb8};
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(art: &[&str]) -> Mask {
        Grid::from_fn(art.len(), art[0].len(), |y, x| art[y].as_bytes()[x] == b'#')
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
}
