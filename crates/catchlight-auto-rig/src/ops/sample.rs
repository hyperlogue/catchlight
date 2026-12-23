use super::filter::Edge;
use super::{cv, par};
use crate::grid::{Gray, Grid, Mask, Real, Rgb, Window};

fn place(at: f64, n: usize, edge: Edge) -> Option<([usize; 2], [f64; 2])> {
    let last = n.checked_sub(1)? as f64;
    let edge = match edge {
        Edge::Constant if !(0.0..=last).contains(&at) => return None,
        Edge::Constant => Edge::Nearest,
        other => other,
    };
    let start = at.floor();
    let fraction = at - start;
    let start = start as isize;
    let cells = [
        edge.index(start, n)?,
        edge.index(start.saturating_add(1), n)?,
    ];
    Some((cells, [1.0 - fraction, fraction]))
}

fn blend(
    y: f64,
    x: f64,
    (h, w): (usize, usize),
    edge: Edge,
    v: impl Fn(usize, usize) -> f64,
) -> f64 {
    let (Some((ys, wy)), Some((xs, wx))) = (place(y, h, edge), place(x, w, edge)) else {
        return 0.0;
    };
    let mut total = 0.0;
    for i in 0..2 {
        for j in 0..2 {
            total += v(ys[i], xs[j]) * wy[i] * wx[j];
        }
    }
    total
}

#[must_use]
pub fn at<T: Real>(grid: &Grid<T>, y: f64, x: f64, edge: Edge) -> f64 {
    blend(y, x, grid.shape(), edge, |y, x| grid[(y, x)].to_f64())
}

#[must_use]
pub fn at_rgb<T: Real, const N: usize>(
    grid: &Grid<[T; N]>,
    y: f64,
    x: f64,
    edge: Edge,
) -> [f64; N] {
    std::array::from_fn(|c| blend(y, x, grid.shape(), edge, |y, x| grid[(y, x)][c].to_f64()))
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

#[must_use]
pub fn zoom<T: Real>(grid: &Grid<T>, h: usize, w: usize) -> Grid<T> {
    if grid.shape() == (h, w) {
        return grid.clone();
    }
    let ratio = |from: usize, to: usize| {
        if to > 1 {
            (from as f64 - 1.0) / (to as f64 - 1.0)
        } else {
            1.0
        }
    };
    let (ry, rx) = (ratio(grid.h(), h), ratio(grid.w(), w));
    Grid::from_fn(h, w, |y, x| {
        T::from_f64(at(grid, y as f64 * ry, x as f64 * rx, Edge::Constant))
    })
}

#[must_use]
pub fn zoom_grid<T: Real, const N: usize>(grid: &Grid<[T; N]>, h: usize, w: usize) -> Grid<[T; N]> {
    if grid.shape() == (h, w) {
        return grid.clone();
    }
    let (ry, rx) = (grid.h() as f64 / h as f64, grid.w() as f64 / w as f64);
    Grid::from_fn(h, w, |y, x| {
        let (y, x) = ((y as f64 + 0.5) * ry - 0.5, (x as f64 + 0.5) * rx - 0.5);
        at_rgb(grid, y, x, Edge::Nearest).map(T::from_f64)
    })
}

#[must_use]
pub fn shift<T: Real>(grid: &Grid<T>, dy: f64, dx: f64) -> Grid<T> {
    Grid::from_fn(grid.h(), grid.w(), |y, x| {
        T::from_f64(at(grid, y as f64 - dy, x as f64 - dx, Edge::Constant))
    })
}

#[derive(Debug, Clone, Copy)]
struct Site {
    x: usize,
    y: i32,
    off: f64,
}

fn features(mask: &Mask, (sy, sx): (f64, f64)) -> Grid<(i32, i32)> {
    let (h, w) = mask.shape();
    let mut rows = Grid::new(h, w, -1_i32);
    let mut above = vec![-1_i32; w];
    for y in 0..h {
        let cells = rows.row_mut(y).iter_mut().zip(mask.row(y));
        for ((row, &set), above) in cells.zip(&mut above) {
            *above = if set { *above } else { y as i32 };
            *row = *above;
        }
    }
    let mut below = vec![-1_i32; w];
    for y in (0..h).rev() {
        let at = y as i32;
        for (row, below) in rows.row_mut(y).iter_mut().zip(&mut below) {
            let above = *row;
            let nearer = *below >= 0 && (above < 0 || *below - at < at - above);
            *below = if above == at { at } else { *below };
            *row = if above != at && nearer { *below } else { above };
        }
    }
    let mut out = Grid::new(h, w, (-1, 0));
    let sites = || Vec::<Site>::with_capacity(w);
    par::chunks(out.data_mut(), w, sites, |sites, y, out| {
        let at = y as i32;
        sites.clear();
        for (x, &row) in rows.row(y).iter().enumerate() {
            if row < 0 {
                continue;
            }
            let off = (f64::from(row - at) * sy).powi(2);
            while let [.., u, v] = sites[..] {
                let a = (v.x - u.x) as f64 * sx;
                let b = (x - v.x) as f64 * sx;
                let c = a + b;
                if c * v.off - b * u.off - a * off - a * b * c <= 0.0 {
                    break;
                }
                sites.pop();
            }
            sites.push(Site { x, y: row, off });
        }
        let Some((&first, rest)) = sites.split_first() else {
            return;
        };
        let (mut held, mut rest) = (first, rest.iter().copied().peekable());
        let far = |site: Site, x: usize| site.off + ((site.x as f64 - x as f64) * sx).powi(2);
        for (x, out) in out.iter_mut().enumerate() {
            let mut best = far(held, x);
            while let Some(next) = rest.peek().copied() {
                let reach = far(next, x);
                if best <= reach {
                    break;
                }
                (held, best) = (next, reach);
                rest.next();
            }
            *out = (held.y, held.x as i32);
        }
    });
    out
}

fn distances(found: &Grid<(i32, i32)>, (sy, sx): (f64, f64)) -> Grid<f64> {
    Grid::par_from_fn(found.h(), found.w(), |y, x| {
        let (fy, fx) = found[(y, x)];
        let dy = (f64::from(fy) - y as f64) * sy;
        let dx = (f64::from(fx) - x as f64) * sx;
        (dy * dy + dx * dx).sqrt()
    })
}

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
    distances(&features(mask, sampling), sampling)
}

#[must_use]
pub fn distance_1d(mask: &[bool]) -> Vec<f64> {
    distance(&Grid::from_fn(mask.len(), 1, |x, _| mask[x])).into_data()
}

#[must_use]
pub fn nearest(mask: &Mask) -> (Grid<f64>, Grid<(usize, usize)>) {
    nearest_scaled(mask, (1.0, 1.0))
}

// A mask with no false cell yields scipy's row -1, which numpy indexing reads as the last row.
#[must_use]
pub fn nearest_scaled(mask: &Mask, sampling: (f64, f64)) -> (Grid<f64>, Grid<(usize, usize)>) {
    let found = features(mask, sampling);
    let last = mask.h().saturating_sub(1);
    let cells = found.par_map(|&(y, x)| {
        (
            usize::try_from(y).unwrap_or(last),
            usize::try_from(x).unwrap_or(0),
        )
    });
    (distances(&found, sampling), cells)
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
        let wide = cv::resize_linear(&out, (2 * out.h(), 2 * out.w()));
        out = Grid::par_from_fn(fine.h(), fine.w(), |y, x| {
            let ([r, g, b, w], up) = (fine[(y, x)], wide[(y, x)]);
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
    fn resizing_and_shifting() {
        let b = grid(&B);
        close(
            zoom(&b, 3, 5).data(),
            &[
                1., 1.5, 2., 2.5, 3., 2.5, 3.25, 4., 4.75, 5.5, 4., 5., 6., 7., 8.,
            ],
        );
        let cells = zoom_grid(&b.map(|&v| [v]), 4, 4).map(|v| v[0]);
        close(
            &cells.data()[..8],
            &[1., 1.625, 2.375, 3., 1.75, 2.53125, 3.46875, 4.25],
        );
        close(shift(&b, 0.25, -1.0).data(), &[0., 0., 0., 5., 6.75, 0.]);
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
