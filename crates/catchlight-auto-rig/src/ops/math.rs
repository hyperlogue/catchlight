#[must_use]
pub fn argmax<T: PartialOrd>(values: &[T]) -> usize {
    first_best(values, |a, b| a > b)
}

#[must_use]
pub fn argmin<T: PartialOrd>(values: &[T]) -> usize {
    first_best(values, |a, b| a < b)
}

fn first_best<T>(values: &[T], better: impl Fn(&T, &T) -> bool) -> usize {
    (1..values.len()).fold(0, |best, i| {
        if better(&values[i], &values[best]) {
            i
        } else {
            best
        }
    })
}

#[must_use]
pub fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 0 to 1, level at both ends and straight between them.
#[must_use]
pub fn ramp(t: f64) -> f64 {
    const EASE: f64 = 0.2;
    let end = |t: f64| t * t / (2.0 * EASE * (1.0 - EASE));
    match t.clamp(0.0, 1.0) {
        t if t < EASE => end(t),
        t if t > 1.0 - EASE => 1.0 - end(1.0 - t),
        t => (t - 0.5 * EASE) / (1.0 - EASE),
    }
}

#[must_use]
pub fn smoothstep_f32(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Where between two places `f` rises from below 0 to above it, or the end that
/// is nearer to that. Of several such places it is always the same one.
pub fn crossing([mut low, mut high]: [f64; 2], f: impl Fn(f64) -> f64) -> f64 {
    let close = 1e-11 * (high - low);
    for _ in 0..7 {
        let middle = f64::midpoint(low, high);
        if f(middle) < 0.0 {
            low = middle;
        } else {
            high = middle;
        }
    }
    let (mut below, mut above) = (f(low), f(high));
    if below >= 0.0 || above <= 0.0 {
        return if below >= 0.0 { low } else { high };
    }
    // False position. An end that stays where it is counts half as much the
    // next time, or it would stay for good.
    let (mut at, mut rose) = (low, None);
    for _ in 0..60 {
        let next = low - below * (high - low) / (above - below);
        let there = f(next);
        if there == 0.0 || (next - at).abs() < close {
            return next;
        }
        let rises = there > 0.0;
        if rises {
            (high, above) = (next, there);
        } else {
            (low, below) = (next, there);
        }
        if rose == Some(rises) {
            *(if rises { &mut below } else { &mut above }) *= 0.5;
        }
        (at, rose) = (next, Some(rises));
    }
    at
}

#[must_use]
pub fn round_to(value: f64, digits: i32) -> f64 {
    let scale = 10.0_f64.powi(digits);
    (value * scale).round_ties_even() / scale
}

#[must_use]
pub fn linspace(start: f64, stop: f64, count: usize) -> Vec<f64> {
    let step = (stop - start) / count.saturating_sub(1).max(1) as f64;
    (0..count)
        .map(|i| {
            if i > 0 && i + 1 == count {
                stop
            } else {
                i as f64 * step + start
            }
        })
        .collect()
}

// numpy's pairwise order, so that single precision totals agree to the last bit.
#[must_use]
pub fn sum_f32(values: &[f32]) -> f32 {
    if values.len() > 128 {
        let half = values.len() / 2;
        let (low, high) = values.split_at(half - half % 8);
        return sum_f32(low) + sum_f32(high);
    }
    let (blocks, rest) = values.as_chunks::<8>();
    let mut lanes = [0.0; 8];
    for block in blocks {
        for (lane, v) in lanes.iter_mut().zip(block) {
            *lane += v;
        }
    }
    let [a, b, c, d, e, f, g, h] = lanes;
    let total = ((a + b) + (c + d)) + ((e + f) + (g + h));
    rest.iter().fold(total, |total, v| total + v)
}

#[must_use]
pub fn arange(start: f64, stop: f64, step: f64) -> Vec<f64> {
    let count = ((stop - start) / step).ceil().max(0.0) as usize;
    let second = start + step;
    (0..count)
        .map(|i| match i {
            1 => second,
            _ => start + i as f64 * (second - start),
        })
        .collect()
}

#[must_use]
pub fn gradient(values: &[f64], step: f64) -> Vec<f64> {
    let last = values.len().saturating_sub(1);
    (0..values.len())
        .map(|i| {
            if i == 0 || i == last {
                let at = i.max(1);
                (values[at.min(last)] - values[at - 1]) / step
            } else {
                (values[i + 1] - values[i - 1]) / (2.0 * step)
            }
        })
        .collect()
}

/// The least and the greatest of the values.
pub fn range(values: impl IntoIterator<Item = f64>) -> (f64, f64) {
    let ends = (f64::INFINITY, f64::NEG_INFINITY);
    let values = values.into_iter();
    values.fold(ends, |(low, high), v| (low.min(v), high.max(v)))
}

#[must_use]
pub fn convolve_valid(values: &[f64], kernel: &[f64]) -> Vec<f64> {
    if kernel.len() > values.len() {
        return convolve_valid(kernel, values);
    }
    if kernel.is_empty() {
        return Vec::new();
    }
    values
        .windows(kernel.len())
        .map(|span| {
            span.iter()
                .zip(kernel.iter().rev())
                .map(|(a, b)| a * b)
                .sum()
        })
        .collect()
}

#[must_use]
pub fn interp(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    assert!(!xs.is_empty() && xs.len() == ys.len());
    interp_or(x, xs, ys, ys[0], ys[ys.len() - 1])
}

#[must_use]
pub fn interp_or(x: f64, xs: &[f64], ys: &[f64], left: f64, right: f64) -> f64 {
    assert!(!xs.is_empty() && xs.len() == ys.len());
    let last = xs.len() - 1;
    if x.is_nan() {
        return x;
    }
    if x < xs[0] {
        return left;
    }
    if x > xs[last] {
        return right;
    }
    let i = xs.partition_point(|&at| at <= x) - 1;
    if i == last || xs[i] == x {
        return ys[i];
    }
    (ys[i + 1] - ys[i]) / (xs[i + 1] - xs[i]) * (x - xs[i]) + ys[i]
}

/// As [`interp`], but along a curve without corners, which goes past none of the
/// points.
#[must_use]
pub fn interp_smooth(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    assert!(xs.len() > 1 && xs.len() == ys.len());
    let last = xs.len() - 1;
    let x = x.clamp(xs[0], xs[last]);
    let i = xs.partition_point(|&at| at <= x).clamp(1, last) - 1;
    let rise = |i: usize| (ys[i + 1] - ys[i]) / (xs[i + 1] - xs[i]);
    let slope = |at: usize| {
        if at == 0 || at == last {
            return rise(at.min(last - 1));
        }
        let (a, b) = (rise(at - 1), rise(at));
        if a * b > 0.0 {
            2.0 * a * b / (a + b)
        } else {
            0.0
        }
    };
    let step = xs[i + 1] - xs[i];
    let t = (x - xs[i]) / step;
    let (a, b) = (slope(i) * step, slope(i + 1) * step);
    let by = ys[i + 1] - ys[i];
    ys[i] + t * (a + t * ((3.0 * by - 2.0 * a - b) + t * (a + b - 2.0 * by)))
}

#[must_use]
pub fn interp_periodic(x: &[f64], xs: &[f64], ys: &[f64], period: f64) -> Vec<f64> {
    assert!(!xs.is_empty() && xs.len() == ys.len());
    let mut points: Vec<(f64, f64)> = xs
        .iter()
        .zip(ys)
        .map(|(x, &y)| (x.rem_euclid(period), y))
        .collect();
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (first, last) = (points[0], points[points.len() - 1]);
    points.insert(0, (last.0 - period, last.1));
    points.push((first.0 + period, first.1));
    let (xs, ys): (Vec<f64>, Vec<f64>) = points.into_iter().unzip();
    x.iter()
        .map(|x| interp(x.rem_euclid(period), &xs, &ys))
        .collect()
}

#[must_use]
pub fn pad_odd(values: &[f64], by: usize) -> Vec<f64> {
    let last = values.len() as isize - 1;
    if last < 1 {
        return values.repeat(1 + 2 * by);
    }
    let (first, end) = (values[0], values[values.len() - 1]);
    let by = by as isize;
    (-by..=last + by)
        .map(|i| {
            let turns = 2.0 * (end - first) * i.div_euclid(2 * last) as f64;
            let i = i.rem_euclid(2 * last);
            turns
                + if i > last {
                    2.0 * end - values[(2 * last - i) as usize]
                } else {
                    values[i as usize]
                }
        })
        .collect()
}

fn sorted(values: &[f64]) -> Option<Vec<f64>> {
    if values.is_empty() || values.iter().any(|v| v.is_nan()) {
        return None;
    }
    let mut out = values.to_vec();
    out.sort_unstable_by(f64::total_cmp);
    Some(out)
}

#[must_use]
pub fn median(values: &[f64]) -> f64 {
    sorted(values).map_or(f64::NAN, |sorted| {
        let half = sorted.len() / 2;
        if sorted.len() % 2 == 1 {
            sorted[half]
        } else {
            (sorted[half - 1] + sorted[half]) / 2.0
        }
    })
}

#[must_use]
pub fn median_f32(values: &[f32]) -> f32 {
    if values.is_empty() || values.iter().any(|v| v.is_nan()) {
        return f32::NAN;
    }
    let mut held = values.to_vec();
    let half = held.len() / 2;
    let (below, &mut high, _) = held.select_nth_unstable_by(half, f32::total_cmp);
    if values.len() % 2 == 1 {
        return high;
    }
    let low = below.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    f32::midpoint(low, high)
}

#[must_use]
pub fn median_rgb<const N: usize>(values: &[[f32; N]]) -> [f32; N] {
    std::array::from_fn(|c| median_f32(&values.iter().map(|p| p[c]).collect::<Vec<_>>()))
}

fn bracket(len: usize, fraction: f64) -> (usize, usize, f64) {
    let at = (len - 1) as f64 * fraction;
    let low = at.floor();
    if at >= (len - 1) as f64 {
        return (len - 1, len - 1, at - low);
    }
    (low as usize, low as usize + 1, at - low)
}

#[must_use]
pub fn quantile(values: &[f64], fraction: f64) -> f64 {
    sorted(values).map_or(f64::NAN, |sorted| {
        let (low, high, t) = bracket(sorted.len(), fraction);
        let (a, b) = (sorted[low], sorted[high]);
        if t >= 0.5 {
            b - (b - a) * (1.0 - t)
        } else {
            a + (b - a) * t
        }
    })
}

#[must_use]
pub fn percentile(values: &[f64], percent: f64) -> f64 {
    quantile(values, percent / 100.0)
}

fn bracket_f32(values: &[f32], fraction: f64) -> Option<(f32, f32, f64)> {
    if values.is_empty() || values.iter().any(|v| v.is_nan()) {
        return None;
    }
    let mut held = values.to_vec();
    let (low, high, t) = bracket(held.len(), fraction);
    let (_, &mut a, above) = held.select_nth_unstable_by(low, f32::total_cmp);
    let b = if high == low {
        a
    } else {
        above.iter().copied().fold(f32::INFINITY, f32::min)
    };
    Some((a, b, t))
}

#[must_use]
pub fn quantile_f32(values: &[f32], fraction: f64) -> f32 {
    bracket_f32(values, fraction).map_or(f32::NAN, |(a, b, t)| {
        if t >= 0.5 {
            b - (b - a) * ((1.0 - t) as f32)
        } else {
            a + (b - a) * (t as f32)
        }
    })
}

#[must_use]
pub fn percentile_f32(values: &[f32], percent: f64) -> f32 {
    quantile_f32(values, percent / 100.0)
}

// numpy widens float32 data to float64 when it is given a list of percentages.
#[must_use]
pub fn percentiles_f32<const N: usize>(values: &[f32], percents: [f64; N]) -> [f64; N] {
    percents.map(|percent| {
        bracket_f32(values, percent / 100.0).map_or(f64::NAN, |(a, b, t)| {
            let step = f64::from(b - a);
            if t >= 0.5 {
                f64::from(b) - step * (1.0 - t)
            } else {
                f64::from(a) + step * t
            }
        })
    })
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// The minimum-norm solution for each of `targets`, with `columns` the
/// matrix's columns.
#[must_use]
pub fn least_squares(columns: &[Vec<f64>], targets: &[Vec<f64>], rcond: f64) -> Vec<Vec<f64>> {
    let n = columns.len();
    let mut turned = columns.to_vec();
    let mut basis: Vec<Vec<f64>> = (0..n)
        .map(|i| (0..n).map(|j| f64::from(u8::from(i == j))).collect())
        .collect();
    for _ in 0..60 {
        let mut settled = true;
        for p in 0..n {
            for q in p + 1..n {
                let (pp, qq) = (dot(&turned[p], &turned[p]), dot(&turned[q], &turned[q]));
                let pq = dot(&turned[p], &turned[q]);
                if pq == 0.0 || pq.abs() <= 1e-16 * (pp * qq).sqrt() {
                    continue;
                }
                settled = false;
                let zeta = (qq - pp) / (2.0 * pq);
                let t = zeta.signum() / (zeta.abs() + zeta.hypot(1.0));
                let cos = 1.0 / t.hypot(1.0);
                let sin = cos * t;
                for side in [&mut turned, &mut basis] {
                    let (low, high) = side.split_at_mut(q);
                    for (a, b) in low[p].iter_mut().zip(&mut high[0]) {
                        (*a, *b) = (cos * *a - sin * *b, sin * *a + cos * *b);
                    }
                }
            }
        }
        if settled {
            break;
        }
    }
    let squares: Vec<f64> = turned.iter().map(|v| dot(v, v)).collect();
    let cut = rcond * squares.iter().copied().fold(0.0, f64::max).sqrt();
    targets
        .iter()
        .map(|target| {
            let mut out = vec![0.0; n];
            for ((axis, side), square) in turned.iter().zip(&basis).zip(&squares) {
                if square.sqrt() > cut {
                    let amount = dot(axis, target) / square;
                    for (out, v) in out.iter_mut().zip(side) {
                        *out += amount * v;
                    }
                }
            }
            out
        })
        .collect()
}

#[must_use]
pub fn lstsq<const N: usize, const K: usize>(a: &[[f64; N]], b: &[[f64; K]]) -> [[f64; K]; N] {
    assert_eq!(a.len(), b.len());
    let columns: Vec<Vec<f64>> = (0..N).map(|i| a.iter().map(|r| r[i]).collect()).collect();
    let targets: Vec<Vec<f64>> = (0..K).map(|k| b.iter().map(|r| r[k]).collect()).collect();
    let rcond = f64::EPSILON * a.len().max(N) as f64;
    let found = least_squares(&columns, &targets, rcond);
    std::array::from_fn(|i| std::array::from_fn(|k| found[k][i]))
}

fn fit_powers(x: &[f64], y: &[f64], degree: usize) -> Vec<f64> {
    assert_eq!(x.len(), y.len());
    let mut columns = vec![vec![1.0; x.len()]];
    for power in 0..degree {
        let next = columns[power].iter().zip(x).map(|(v, x)| v * x).collect();
        columns.push(next);
    }
    let scales: Vec<f64> = columns
        .iter_mut()
        .map(|column| {
            let scale = dot(column, column).sqrt();
            let scale = if scale == 0.0 { 1.0 } else { scale };
            column.iter_mut().for_each(|v| *v /= scale);
            scale
        })
        .collect();
    let rcond = f64::EPSILON * x.len() as f64;
    let found = least_squares(&columns, &[y.to_vec()], rcond);
    found[0].iter().zip(&scales).map(|(c, s)| c / s).collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Polynomial {
    coefficients: Vec<f64>,
    offset: f64,
    scale: f64,
}

impl Polynomial {
    #[must_use]
    pub fn fit(x: &[f64], y: &[f64], degree: usize) -> Self {
        let low = x.iter().copied().fold(f64::INFINITY, f64::min);
        let high = x.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if low == high {
            return Self::fit_in(x, y, degree, (low - 1.0, high + 1.0));
        }
        Self::fit_in(x, y, degree, (low, high))
    }

    #[must_use]
    pub fn fit_in(x: &[f64], y: &[f64], degree: usize, (low, high): (f64, f64)) -> Self {
        let offset = (-high - low) / (high - low);
        let scale = 2.0 / (high - low);
        let mapped: Vec<f64> = x.iter().map(|x| offset + scale * x).collect();
        Self {
            coefficients: fit_powers(&mapped, y, degree),
            offset,
            scale,
        }
    }

    #[must_use]
    pub fn at(&self, x: f64) -> f64 {
        let x = self.offset + self.scale * x;
        self.coefficients.iter().rev().fold(0.0, |v, c| c + v * x)
    }
}

#[must_use]
pub fn polyfit(x: &[f64], y: &[f64], degree: usize) -> Vec<f64> {
    let mut out = fit_powers(x, y, degree);
    out.reverse();
    out
}

#[must_use]
pub fn polyval(coefficients: &[f64], x: f64) -> f64 {
    coefficients.iter().fold(0.0, |v, c| v * x + c)
}

fn sign(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v.signum() }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pchip {
    xs: Vec<f64>,
    pieces: Vec<[f64; 4]>,
}

impl Pchip {
    #[must_use]
    pub fn new(xs: &[f64], ys: &[f64]) -> Self {
        assert!(xs.len() >= 2 && xs.len() == ys.len());
        let steps: Vec<f64> = xs.windows(2).map(|x| x[1] - x[0]).collect();
        let slopes: Vec<f64> = ys
            .windows(2)
            .zip(&steps)
            .map(|(y, h)| (y[1] - y[0]) / h)
            .collect();
        let last = steps.len() - 1;
        let end = |h0: f64, h1: f64, m0: f64, m1: f64| {
            let d = ((2.0 * h0 + h1) * m0 - h0 * m1) / (h0 + h1);
            if sign(d) != sign(m0) {
                0.0
            } else if sign(m0) != sign(m1) && d.abs() > 3.0 * m0.abs() {
                3.0 * m0
            } else {
                d
            }
        };
        let rates: Vec<f64> = (0..xs.len())
            .map(|i| {
                if last == 0 {
                    slopes[0]
                } else if i == 0 {
                    end(steps[0], steps[1], slopes[0], slopes[1])
                } else if i > last {
                    end(steps[last], steps[last - 1], slopes[last], slopes[last - 1])
                } else {
                    let (m0, m1) = (slopes[i - 1], slopes[i]);
                    if sign(m0) != sign(m1) || m0 == 0.0 || m1 == 0.0 {
                        return 0.0;
                    }
                    let w0 = 2.0 * steps[i] + steps[i - 1];
                    let w1 = steps[i] + 2.0 * steps[i - 1];
                    1.0 / ((w0 / m0 + w1 / m1) / (w0 + w1))
                }
            })
            .collect();
        let pieces = (0..=last)
            .map(|i| {
                let (h, slope) = (steps[i], slopes[i]);
                let t = (rates[i] + rates[i + 1] - 2.0 * slope) / h;
                [ys[i], rates[i], (slope - rates[i]) / h - t, t / h]
            })
            .collect();
        Self {
            xs: xs.to_vec(),
            pieces,
        }
    }

    #[must_use]
    pub fn at(&self, x: f64) -> f64 {
        let i = self
            .xs
            .partition_point(|&at| at <= x)
            .clamp(1, self.pieces.len())
            - 1;
        let s = x - self.xs[i];
        let [c0, c1, c2, c3] = self.pieces[i];
        c0 + c1 * s + c2 * (s * s) + c3 * (s * s * s)
    }
}

fn apart<const N: usize>(a: &[f64; N], b: &[f64; N]) -> f64 {
    a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum()
}

fn quantile_centres<const N: usize>(points: &[[f64; N]], k: usize) -> Vec<[f64; N]> {
    let spread: [f64; N] = std::array::from_fn(|c| {
        let mean = points.iter().map(|p| p[c]).sum::<f64>() / points.len() as f64;
        points.iter().map(|p| (p[c] - mean).powi(2)).sum()
    });
    let axis = argmax(&spread);
    let mut order: Vec<&[f64; N]> = points.iter().collect();
    order.sort_by(|a, b| a[axis].total_cmp(&b[axis]));
    (0..k)
        .map(|i| *order[(2 * i + 1) * order.len() / (2 * k)])
        .collect()
}

fn distant_centres<const N: usize>(points: &[[f64; N]], k: usize) -> Vec<[f64; N]> {
    let mean: [f64; N] =
        std::array::from_fn(|c| points.iter().map(|p| p[c]).sum::<f64>() / points.len() as f64);
    let mut gaps: Vec<f64> = points.iter().map(|p| apart(p, &mean)).collect();
    let mut centres = vec![points[argmax(&gaps)]];
    gaps.fill(f64::INFINITY);
    while centres.len() < k {
        let last = centres[centres.len() - 1];
        for (gap, point) in gaps.iter_mut().zip(points) {
            *gap = gap.min(apart(point, &last));
        }
        centres.push(points[argmax(&gaps)]);
    }
    centres
}

#[must_use]
pub fn kmeans2<const N: usize>(points: &[[f64; N]], k: usize) -> (Vec<[f64; N]>, Vec<usize>) {
    assert!(!points.is_empty() && k > 0);
    let spread = |(centres, labels): &(Vec<[f64; N]>, Vec<usize>)| -> f64 {
        let nearest = points.iter().zip(labels);
        nearest.map(|(p, &label)| apart(p, &centres[label])).sum()
    };
    let found = settle(points, quantile_centres(points, k));
    let other = settle(points, distant_centres(points, k));
    if spread(&other) < spread(&found) {
        other
    } else {
        found
    }
}

fn settle<const N: usize>(
    points: &[[f64; N]],
    mut centres: Vec<[f64; N]>,
) -> (Vec<[f64; N]>, Vec<usize>) {
    let k = centres.len();
    let mut labels = vec![0; points.len()];
    for _ in 0..10 {
        let mut sums = vec![([0.0; N], 0_usize); k];
        for (label, point) in labels.iter_mut().zip(points) {
            let gaps: Vec<f64> = centres.iter().map(|c| apart(point, c)).collect();
            *label = argmin(&gaps);
            let (sum, count) = &mut sums[*label];
            for (sum, v) in sum.iter_mut().zip(point) {
                *sum += v;
            }
            *count += 1;
        }
        for (centre, (sum, count)) in centres.iter_mut().zip(&sums) {
            if *count > 0 {
                *centre = sum.map(|v| v / *count as f64);
            }
        }
    }
    (centres, labels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_precision_sums_pair_like_numpy() {
        for (count, want) in [(5, 1.450_980_4), (20_011, 10_003.588), (90_001, 44_999.188)] {
            let values: Vec<f32> = (0..count).map(|i| (i * 37 % 256) as f32 / 255.0).collect();
            assert_eq!(sum_f32(&values).to_bits(), f32::to_bits(want));
        }
    }

    fn close(got: &[f64], want: &[f64]) {
        assert_eq!(got.len(), want.len());
        for (a, b) in got.iter().zip(want) {
            assert!((a - b).abs() < 1e-9, "{got:?} != {want:?}");
        }
    }

    #[test]
    fn odd_padding() {
        let got = pad_odd(&[1., 2., 5.], 5);
        let want = [-8., -7., -6., -3., 0., 1., 2., 5., 8., 9., 10., 13., 16.];
        close(&got, &want[..]);
        close(&pad_odd(&[3.], 1), &[3., 3., 3.]);
    }

    #[test]
    fn interpolation() {
        let (xs, ys) = ([0., 1., 1., 3.], [1., 2., 5., 9.]);
        let got = [-1., 0.5, 1., 2., 4.].map(|x| interp(x, &xs, &ys));
        close(&got, &[1., 1.5, 5., 7., 9.]);
        close(&[interp_or(4., &xs, &ys, 0., -2.)], &[-2.]);
        close(
            &interp_periodic(
                &[0., 5., 350., -20.],
                &[10., 300., 370.],
                &[1., 2., 4.],
                360.,
            ),
            &[
                1.1428571428571428,
                1.0714285714285716,
                1.2857142857142856,
                1.4285714285714286,
            ],
        );
    }

    #[test]
    fn smooth_interpolation_has_no_corners_and_passes_no_point() {
        let xs = [0.0, 1.0, 3.0, 4.0, 6.0];
        let ys = [0.0, 2.0, 3.0, 3.0, 1.0];
        let at = |x: f64| interp_smooth(x, &xs, &ys);
        for (x, y) in xs.into_iter().zip(ys) {
            assert!((at(x) - y).abs() < 1e-12);
        }
        assert_eq!([at(-1.0), at(9.0)], [0.0, 1.0]);
        for x in &xs[1..4] {
            let step = 1e-5;
            let [before, after] = [at(*x) - at(x - step), at(x + step) - at(*x)];
            assert!(
                (before - after).abs() < 1e-3 * step,
                "{x}: {before} {after}"
            );
        }
        for (x, y) in xs.windows(2).zip(ys.windows(2)) {
            for share in [0.1, 0.5, 0.9] {
                let between = at(x[0] + share * (x[1] - x[0]));
                assert!(
                    (y[0].min(y[1])..=y[0].max(y[1])).contains(&between),
                    "{between}"
                );
            }
        }
    }

    #[test]
    fn a_crossing_is_found_where_halving_finds_it() {
        let halved = |[mut low, mut high]: [f64; 2], f: &dyn Fn(f64) -> f64| {
            for _ in 0..60 {
                let middle = f64::midpoint(low, high);
                if f(middle) < 0.0 {
                    low = middle;
                } else {
                    high = middle;
                }
            }
            low
        };
        let bent = |x: f64| x + 0.8 * (1.0 - x.abs()).max(0.0) - 0.3;
        let steep = |x: f64| (x - 1.0).powi(5) + 1e-3 * (x - 1.0);
        let twice = |x: f64| x * (x - 0.5) * (x + 0.7);
        let step = |x: f64| if x < 0.123 { -1.0 } else { 3.0 };
        let all: [&dyn Fn(f64) -> f64; 7] = [
            &bent,
            &steep,
            &twice,
            &step,
            &|x| x - 9.0,
            &|x| x + 9.0,
            &|x| x,
        ];
        for f in all {
            let ends = [-4.0, 4.0];
            let (found, wanted) = (crossing(ends, f), halved(ends, f));
            assert!((found - wanted).abs() < 1e-9, "{found} {wanted}");
        }
    }

    #[test]
    fn ranges() {
        assert_eq!(arange(0.5, 2.0, 0.5), [0.5, 1.0, 1.5]);
        assert_eq!(arange(0.1, 0.4, 0.1), [0.1, 0.2, 0.30000000000000004, 0.4]);
        assert!(arange(2.0, 1.0, 0.5).is_empty());
    }

    #[test]
    fn order_statistics() {
        let values = [0.5, 4., 1., 9., 2.5, 7.];
        close(
            &[
                percentile(&values, 75.),
                quantile(&values, 0.1),
                median(&values),
            ],
            &[6.25, 0.75, 3.25],
        );
        assert!(median(&[]).is_nan() && percentile(&[1., f64::NAN], 5.).is_nan());
        let narrow = values.map(|v| v as f32 * 0.1);
        assert_eq!(percentile_f32(&narrow, 99.7), 0.897);
        assert_eq!(quantile_f32(&narrow, 0.3), 0.175);
        assert_eq!(median_f32(&narrow), 0.325);
        assert_eq!(
            percentiles_f32(&narrow, [10., 40.]),
            [0.07500000111758709, 0.25]
        );
        assert_eq!(median_rgb(&[[1., 5.], [3., 4.]]), [2., 4.5]);
        assert_eq!((argmax(&[1, 3, 3]), argmin(&[2, 0, 0])), (1, 1));
    }

    #[test]
    fn least_squares_is_minimum_norm() {
        let b = [[1.], [3.], [2.], [5.]];
        let full = [[1., 0., 1.], [1., 1., 2.], [1., 2., 3.], [1., 3., 5.]];
        close(&lstsq(&full, &b).concat(), &[-0.5, -1.5, 2.]);
        let flat = full.map(|[a, b, _]| [a, b, a + b]);
        close(
            &lstsq(&flat, &b).concat(),
            &[0.36666666666666675, 0.36666666666666636, 0.7333333333333334],
        );
    }

    #[test]
    fn polynomials() {
        let x = [100., 110., 125., 140., 160.];
        let p = Polynomial::fit(&x, &[3., 5., 4., 8., 6.], 2);
        close(
            &[p.at(90.), p.at(130.)],
            &[1.3962723416092944, 6.076987273106614],
        );
        let p = Polynomial::fit_in(&[0., 0.2, 0.5, 1.], &[1., 3., 2., 4.], 1, (0., 1.));
        close(
            &[p.at(0.), p.at(0.5)],
            &[1.4889867841409692, 2.6784140969162995],
        );
        let p = Polynomial::fit(&[5., 5.], &[1., 3.], 1);
        close(&[p.at(5.), p.at(6.)], &[2., 2.]);
        let found = polyfit(&[0., 1., 2., 3.], &[1., 2., 0., 5.], 2);
        close(&found, &[1., -2., 1.5]);
        close(&[polyval(&found, 3.)], &[4.5]);
    }

    #[test]
    fn pchip_keeps_the_shape_and_extrapolates() {
        let curve = Pchip::new(&[0., 1., 2., 4.], &[0., 2., 1., 1.5]);
        let got = [-0.5, 0.25, 1.5, 3., 4.5].map(|x| curve.at(x));
        close(&got, &[-1.9375, 0.8046875, 1.5, 1.0625, 1.9765625]);
        close(&[Pchip::new(&[0., 2.], &[1., 5.]).at(3.)], &[7.]);
    }

    #[test]
    fn line_helpers() {
        let line = [1., 2., 4., 8.];
        assert_eq!(convolve_valid(&line, &[1., 10., 100.]), [124., 248.]);
        assert_eq!(gradient(&line, 0.5), [2., 3., 6., 8.]);
        assert_eq!(linspace(1., 2., 3), [1., 1.5, 2.]);
        assert_eq!(linspace(1., 2., 1), [1.]);
        assert_eq!([-1., 0.5, 2.].map(smoothstep), [0., 0.5, 1.]);
        assert_eq!(smoothstep_f32(0.25), 0.15625);
    }

    #[test]
    fn clusters_survive_outliers_and_repeats() {
        let mut points: Vec<[f64; 2]> = (0..40)
            .map(|i| [if i < 15 { 10. } else { 30. } + f64::from(i % 5), 1.])
            .collect();
        points.push([90., 1.]);
        let (centres, labels) = kmeans2(&points, 2);
        assert!((centres[0][0] - 12.).abs() < 1e-9);
        assert_eq!(labels.iter().filter(|&&label| label == 0).count(), 15);
        let mut points: Vec<[f64; 1]> = (0..12).map(|i| [f64::from(i % 2)]).collect();
        points.extend([[50.], [50.], [100.], [100.]]);
        let mut centres = kmeans2(&points, 3).0;
        centres.sort_by(|a, b| a[0].total_cmp(&b[0]));
        assert_eq!(centres, [[0.5], [50.], [100.]]);
        let (centres, labels) = kmeans2(&[[4.], [4.]], 3);
        assert_eq!((centres, labels), (vec![[4.]; 3], vec![0, 0]));
    }

    #[test]
    fn rounding_to_digits_sends_ties_to_even() {
        for ((value, digits), wanted) in [
            ((0.123_456_5, 6), 0.123_456),
            ((-1.5, 0), -2.0),
            ((2.5, 0), 2.0),
            ((2.675, 2), 2.68),
            ((12.345_678_9, 6), 12.345_679),
        ] {
            assert_eq!(round_to(value, digits).to_string(), wanted.to_string());
        }
    }
}
