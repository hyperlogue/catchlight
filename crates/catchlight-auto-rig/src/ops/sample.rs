use super::filter::Edge;
use super::{par, resample};
use crate::grid::{Gray, Grid, Mask, Real, Rgb, Window};

/// The two cells beside a place and the share of the second. None where a grid
/// is blank.
fn place(at: f64, n: usize, edge: Edge) -> Option<(usize, usize, f64)> {
    let last = n.checked_sub(1)?;
    let edge = match edge {
        Edge::Constant if !(0.0..=last as f64).contains(&at) => return None,
        Edge::Constant => Edge::Nearest,
        other => other,
    };
    // `floor` is a call where the processor may not have it.
    let cut = at as isize;
    let start = cut - isize::from(cut as f64 > at);
    let share = at - start as f64;
    if (0..last as isize).contains(&start) {
        return Some((start as usize, start as usize + 1, share));
    }
    let next = edge.index(start.saturating_add(1), n)?;
    Some((edge.index(start, n)?, next, share))
}

/// What a grid holds in the four cells around a place, and the share of each.
fn around<T: Copy>(grid: &Grid<T>, (y, x): (f64, f64), edge: Edge) -> Option<([T; 4], [f64; 4])> {
    let (up, down, y) = place(y, grid.h(), edge)?;
    let (left, right, x) = place(x, grid.w(), edge)?;
    Some((
        [(up, left), (up, right), (down, left), (down, right)].map(|at| grid[at]),
        [(1.0 - y) * (1.0 - x), (1.0 - y) * x, y * (1.0 - x), y * x],
    ))
}

#[must_use]
pub fn at<T: Real>(grid: &Grid<T>, y: f64, x: f64, edge: Edge) -> f64 {
    around(grid, (y, x), edge).map_or(0.0, |(cells, shares)| {
        (0..4).map(|i| cells[i].to_f64() * shares[i]).sum()
    })
}

#[must_use]
pub fn at_rgb<T: Real, const N: usize>(
    grid: &Grid<[T; N]>,
    y: f64,
    x: f64,
    edge: Edge,
) -> [f64; N] {
    around(grid, (y, x), edge).map_or([0.0; N], |(cells, shares)| {
        std::array::from_fn(|k| (0..4).map(|i| cells[i][k].to_f64() * shares[i]).sum())
    })
}

#[must_use]
pub fn at_u8(grid: &Grid<u8>, y: f64, x: f64, edge: Edge) -> u8 {
    (at(grid, y, x, edge) + 0.5) as u8
}

const CUBIC_PAD: usize = 12;

#[derive(Debug, Clone)]
pub struct Cubic {
    coefficients: Grid<f64>,
}

impl Cubic {
    #[must_use]
    pub fn new(grid: &Grid<f64>) -> Self {
        let mut turned = grid.pad_edge(CUBIC_PAD).transpose();
        spline_rows(&mut turned);
        let mut coefficients = turned.transpose();
        spline_rows(&mut coefficients);
        Self { coefficients }
    }

    #[must_use]
    pub fn at(&self, y: f64, x: f64) -> f64 {
        let (ys, wy) = cubic_place(y, self.coefficients.h());
        let (xs, wx) = cubic_place(x, self.coefficients.w());
        let mut total = 0.0;
        for i in 0..4 {
            for j in 0..4 {
                total += self.coefficients[(ys[i], xs[j])] * wy[i] * wx[j];
            }
        }
        total
    }
}

fn cubic_place(at: f64, n: usize) -> ([usize; 4], [f64; 4]) {
    let at = at + CUBIC_PAD as f64;
    let start = at.floor();
    let (t, u) = (at - start, 1.0 - (at - start));
    let near = (t * t * (t - 2.0) * 3.0 + 4.0) / 6.0;
    let far = (u * u * (u - 2.0) * 3.0 + 4.0) / 6.0;
    let first = u * u * u / 6.0;
    let start = start as isize;
    (
        std::array::from_fn(|i| {
            let at = start.saturating_add(i as isize - 1);
            Edge::Nearest.index(at, n).unwrap_or(0)
        }),
        [first, near, far, 1.0 - first - near - far],
    )
}

fn spline_rows(grid: &mut Grid<f64>) {
    let z = 3.0_f64.sqrt() - 2.0;
    let gain = (1.0 - z) * (1.0 - 1.0 / z);
    for y in 0..grid.h() {
        let c = grid.row_mut(y);
        let n = c.len();
        c.iter_mut().for_each(|v| *v *= gain);
        let zn = z.powi(n as i32);
        let first = c[0];
        let mut total = first + zn * c[n - 1];
        let mut power = z;
        for i in 1..n {
            total += power * (c[i] + zn * c[n - 1 - i]);
            power *= z;
        }
        c[0] = total * (z / (1.0 - zn * zn)) + first;
        for i in 1..n {
            c[i] += z * c[i - 1];
        }
        c[n - 1] *= z / (z - 1.0);
        for i in (0..n - 1).rev() {
            c[i] = z * (c[i + 1] - c[i]);
        }
    }
}

/// A cell that a mask leaves out: of its column, the nearest to a row.
#[derive(Debug, Clone, Copy)]
struct Site {
    cell: (i32, i32),
    /// Where it lies along the row, and the square of how far it is from that.
    x: f64,
    off: f64,
}

/// What `give` makes of the cell nearest to each that `mask` leaves out, and of
/// the square of how far that is. Without such a cell it is one before the
/// first row, as in scipy.
fn transform<T: Copy + Send>(
    mask: &Mask,
    (sy, sx): (f64, f64),
    blank: T,
    give: impl Fn((i32, i32), f64) -> T + Send + Sync,
) -> Grid<T> {
    /// Farther than any row.
    const FAR: i32 = 1 << 29;
    let (h, w) = mask.shape();
    let mut rows = Grid::new(h, w, 0_i32);
    let mut near = vec![-FAR; w];
    for y in 0..h {
        let cells = rows.row_mut(y).iter_mut().zip(mask.row(y));
        for ((row, &on), near) in cells.zip(&mut near) {
            *near = if on { *near } else { y as i32 };
            *row = *near;
        }
    }
    near.fill(FAR);
    for y in (0..h).rev() {
        let at = y as i32;
        for (row, near) in rows.row_mut(y).iter_mut().zip(&mut near) {
            *near = if *row == at { at } else { *near };
            *row = if *near - at < at - *row { *near } else { *row };
        }
    }
    let mut out = Grid::new(h, w, blank);
    let sites = || Vec::<Site>::with_capacity(w);
    par::chunks(out.data_mut(), w, sites, |sites, y, out| {
        let (at, row) = (y as i32, rows.row(y));
        let site = |(y, x): (i32, i32)| Site {
            cell: (y, x),
            x: f64::from(x) * sx,
            off: (f64::from(y - at) * sy).powi(2),
        };
        sites.clear();
        let own = |x: usize| row.get(x) == Some(&at);
        for (x, &near) in row.iter().enumerate() {
            // Of a run along the row only the ends are the nearest to others.
            let within = x > 0 && own(x - 1) && own(x) && own(x + 1);
            if within || !(0..h as i32).contains(&near) {
                continue;
            }
            let next = site((near, x as i32));
            while let [.., u, v] = sites[..] {
                let (a, b) = (v.x - u.x, next.x - v.x);
                let c = a + b;
                if c * v.off - b * u.off - a * next.off - a * b * c <= 0.0 {
                    break;
                }
                sites.pop();
            }
            sites.push(next);
        }
        if sites.is_empty() {
            sites.push(site((-1, 0)));
        }
        let mut from = 0;
        for (i, held) in sites.iter().enumerate() {
            let to = sites.get(i + 1).map_or(w, |next| {
                // Between two as near, the first.
                let bend = (next.off - held.off) / (next.x - held.x);
                let even = 0.5 * (held.x + next.x + bend) / sx;
                (even.floor() + 1.0).clamp(from as f64, w as f64) as usize
            });
            for (x, out) in (from as i32..).zip(&mut out[from..to]) {
                *out = give(held.cell, held.off + (f64::from(x) * sx - held.x).powi(2));
            }
            from = to;
        }
        for ((x, out), &near) in (0..).zip(out).zip(row) {
            if near == at {
                *out = give((at, x), 0.0);
            }
        }
    });
    out
}

/// How far each cell is from the nearest that `mask` leaves out.
#[must_use]
pub fn distance(mask: &Mask) -> Grid<f64> {
    distance_scaled(mask, (1.0, 1.0))
}

#[must_use]
pub fn inset(mask: &Mask) -> Grid<f64> {
    distance(&mask.pad(1, 1, 1, 1, false)).crop(Window {
        y0: 1,
        y1: mask.h() + 1,
        x0: 1,
        x1: mask.w() + 1,
    })
}

#[must_use]
pub fn distance_scaled(mask: &Mask, sampling: (f64, f64)) -> Grid<f64> {
    transform(mask, sampling, 0.0, |_, far| far.sqrt())
}

#[must_use]
pub fn distance_1d(mask: &[bool]) -> Vec<f64> {
    distance(&Grid::from_fn(mask.len(), 1, |x, _| mask[x])).into_data()
}

/// The nearest cell to each that `mask` leaves out. Without one that is the
/// first of the last row, which numpy reads for scipy's row -1.
#[must_use]
pub fn nearest_cell(mask: &Mask) -> Grid<(usize, usize)> {
    let cell = named(mask.h());
    transform(mask, (1.0, 1.0), (0, 0), |at, _| cell(at))
}

/// How far that is, and the cell.
#[must_use]
pub fn nearest(mask: &Mask) -> (Grid<f64>, Grid<(usize, usize)>) {
    nearest_scaled(mask, (1.0, 1.0))
}

#[must_use]
pub fn nearest_scaled(mask: &Mask, sampling: (f64, f64)) -> (Grid<f64>, Grid<(usize, usize)>) {
    let cell = named(mask.h());
    let both = transform(mask, sampling, (0.0, (0, 0)), |at, far| {
        (far.sqrt(), cell(at))
    });
    (both.map(|both| both.0), both.map(|both| both.1))
}

fn named(h: usize) -> impl Fn((i32, i32)) -> (usize, usize) {
    let last = h.saturating_sub(1);
    move |(y, x)| {
        (
            usize::try_from(y).unwrap_or(last),
            usize::try_from(x).unwrap_or(0),
        )
    }
}

/// Colours spread smoothly from where they have weight over all the rest.
#[must_use]
pub fn spread(rgb: &Rgb, weight: &Gray) -> Rgb {
    let mut levels = vec![rgb.zip(weight, |&[r, g, b], &w| [r * w, g * w, b * w, w])];
    while let Some(fine) = levels.last().filter(|q| q.h().min(q.w()) > 2) {
        let (h, w) = fine.shape();
        let coarse = Grid::par_from_fn(h.div_ceil(2), w.div_ceil(2), |y, x| {
            let mut sum = [0.0; 4];
            for y in 2 * y..(2 * y + 2).min(h) {
                for x in 2 * x..(2 * x + 2).min(w) {
                    for (sum, v) in sum.iter_mut().zip(fine[(y, x)]) {
                        *sum += 0.25 * v;
                    }
                }
            }
            sum
        });
        levels.push(coarse);
    }
    let last = levels.last().map_or(&[][..], Grid::data);
    let all = last
        .iter()
        .fold([0.0; 4], |sum, q| std::array::from_fn(|k| sum[k] + q[k]));
    let mean = [0, 1, 2].map(|c| all[c] / all[3].max(1e-9));
    let shape = levels.last().map_or((0, 0), Grid::shape);
    let mut out: Rgb = Grid::new(shape.0, shape.1, mean);
    for fine in levels.iter().rev().skip(1) {
        let wide = resample::resize_linear(&out, (2 * out.h(), 2 * out.w()));
        out = fine.par_like(|at| {
            let ([r, g, b, w], up) = (fine[at], wide[at]);
            let share = (4.0 * w).clamp(0.0, 1.0);
            let own = [r, g, b].map(|v| v / w.max(1e-6));
            std::array::from_fn(|c| own[c] * share + up[c] * (1.0 - share))
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    const B: [[f64; 3]; 2] = [[1., 2., 3.], [4., 6., 8.]];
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
    fn constant_is_zero_past_the_outer_cell_centres() {
        let b = grid(&B);
        for (y, x, constant, nearest) in [
            (0.5, 0.25, 2.875, 2.875),
            (-0.25, 1.0, 0.0, 2.0),
            (1.25, 2.5, 0.0, 8.0),
            (1.0, 2.0, 8.0, 8.0),
        ] {
            close(&[at(&b, y, x, Edge::Constant)], &[constant]);
            close(&[at(&b, y, x, Edge::Nearest)], &[nearest]);
        }
        let bytes = b.map(|&v| v as u8);
        assert_eq!(at_u8(&bytes, 0.5, 0.5, Edge::Constant), 3);
        assert_eq!(at_u8(&bytes, 0.5, 1.5, Edge::Constant), 5);
    }

    #[test]
    fn cubic_sampling() {
        let a = grid(&[[0., 1., 4., 9.], [16., 8., 2., 15.], [13., 13., 15., 2.]]);
        let cubic = Cubic::new(&a);
        close(
            &[
                cubic.at(1.0, 2.0),
                cubic.at(0.3, 1.7),
                cubic.at(-0.6, 3.4),
                cubic.at(-30.0, 50.0),
            ],
            &[2.0, 1.5574594256064105, 8.49260860983584, 8.999999808588182],
        );
    }

    #[test]
    fn nearest_breaks_ties_like_scipy() {
        let holes = [(0, 0), (0, 4), (2, 2)];
        let mask = Grid::from_fn(3, 5, |y, x| !holes.contains(&(y, x)));
        let (far, cells) = nearest(&mask);
        let squares: Vec<f64> = far.data().iter().map(|d| d * d).collect();
        close(
            &squares,
            &[0., 1., 4., 1., 0., 1., 2., 1., 2., 1., 4., 1., 0., 1., 4.],
        );
        let (a, b, c) = (holes[0], holes[1], holes[2]);
        assert_eq!(cells.data(), [a, a, a, b, b, a, a, c, c, b, a, c, c, c, c]);
        let (_, cells) = nearest_scaled(&mask, (1e3, 1.0));
        assert_eq!(cells.data(), [a, a, a, b, b, a, a, c, c, b, c, c, c, c, c]);
    }

    #[test]
    fn distances_without_a_background() {
        let (far, cells) = nearest(&Grid::new(2, 3, true));
        close(&[far[(0, 0)], far[(1, 2)]], &[1.0, 8.0_f64.sqrt()]);
        assert_eq!(cells[(0, 2)], (1, 0));
        assert_eq!(
            inset(&Grid::new(3, 3, true)).data(),
            [1., 1., 1., 1., 2., 1., 1., 1., 1.]
        );
        assert_eq!(
            distance_1d(&[true, true, false, true, true, true, false]),
            [2., 1., 0., 1., 2., 1., 0.]
        );
    }
}
