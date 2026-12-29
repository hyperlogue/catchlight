//! How a value is read between the cells of a binding's grid.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum InterpolateMode {
    Nearest,
    Linear,
    /// Hold a key's value from its own position until the next key.
    Stepped,
    Cubic,
}

/// The pair of key-position indices that bracket `t`. Each interval is
/// closed below and open above, except the last, so a pose exactly on an
/// interior key is the lower end of its bracket (what `Stepped` relies on).
pub(crate) fn bracket(axis: &[f32], t: f32) -> (usize, usize) {
    let last = axis.len().saturating_sub(1);
    if last == 0 {
        return (0, 0);
    }
    for i in 0..last {
        let below_next = if i + 1 == last {
            t <= axis[i + 1]
        } else {
            t < axis[i + 1]
        };
        if t >= axis[i] && below_next {
            return (i, i + 1);
        }
    }
    if t < axis[0] {
        (0, 1)
    } else {
        (last - 1, last)
    }
}

/// A normalized neutral key may round one f32 step differently in another client.
pub(crate) fn neutral_key(axis: &[f32], zero: f32) -> Option<usize> {
    axis.iter().position(|&p| p == zero).or_else(|| {
        axis.iter()
            .position(|&p| p >= zero.next_down() && p <= zero.next_up())
    })
}

/// Returns 0 when a == b, so a single-key-position axis doesn't NaN.
pub(crate) fn frac(t: f32, a: f32, b: f32) -> f32 {
    if (b - a).abs() < 1e-9 {
        0.0
    } else {
        ((t - a) / (b - a)).clamp(0.0, 1.0)
    }
}

/// Uniform Catmull-Rom from `p1`→`p2` (`t` in `[0,1]`). With a collapsed
/// neighbourhood (p0==p1, p2==p3) it reduces to `lerp`.
pub fn cubic<T>(p0: T, p1: T, p2: T, p3: T, t: f32) -> T
where
    T: Copy
        + std::ops::Add<Output = T>
        + std::ops::Sub<Output = T>
        + std::ops::Mul<f32, Output = T>,
{
    let m1 = (p2 - p0) * 0.5;
    let m2 = (p3 - p1) * 0.5;
    let t2 = t * t;
    let t3 = t2 * t;
    p1 * (2.0 * t3 - 3.0 * t2 + 1.0)
        + p2 * (-2.0 * t3 + 3.0 * t2)
        + m1 * (t3 - 2.0 * t2 + t)
        + m2 * (t3 - t2)
}

/// A param value's position in its range, `0..=1`; a degenerate range reads 0.
pub(crate) fn normalize(value: f32, min: f32, max: f32) -> f32 {
    let span = max - min;
    if span.abs() > 1e-9 {
        ((value.clamp(min, max) - min) / span).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// The keys of an axis that a value is read from, each with its share of the
/// result. The shares sum to one, and none is zero.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Keys {
    read: [(u32, f32); 4],
    count: u32,
}

impl Keys {
    const NONE: Self = Self {
        read: [(0, 0.0); 4],
        count: 0,
    };

    /// The first key, which is all of an axis that no param drives.
    pub(crate) const FIRST: Self = Self {
        read: [(0, 1.0), (0, 0.0), (0, 0.0), (0, 0.0)],
        count: 1,
    };

    /// Finds what a normalized value reads of an axis that is not empty.
    pub(crate) fn find(
        axis: &[f32],
        normalized: f32,
        neutral_output: bool,
        mode: InterpolateMode,
    ) -> Self {
        let neutral = || neutral_key(axis, normalized).filter(|_| neutral_output);
        let (lo, hi) = neutral().map_or_else(|| bracket(axis, normalized), |key| (key, key));
        let t = frac(normalized, axis[lo], axis[hi]);
        let last = axis.len() - 1;
        let mut keys = Self::NONE;
        match mode {
            InterpolateMode::Nearest => keys.push(if t < 0.5 { lo } else { hi }, 1.0),
            // The lower key, except at the very top of the axis, whose last
            // cell would otherwise be out of reach.
            InterpolateMode::Stepped => {
                keys.push(if t >= 1.0 && hi == last { hi } else { lo }, 1.0);
            }
            InterpolateMode::Linear => {
                keys.push(lo, 1.0 - t);
                keys.push(hi, t);
            }
            InterpolateMode::Cubic => {
                // Repeating the outermost keys makes the cells there linear.
                let around = [lo.saturating_sub(1), lo, hi, (hi + 1).min(last)];
                for (key, share) in around.into_iter().zip(cubic_shares(t)) {
                    keys.push(key, share);
                }
            }
        }
        keys
    }

    fn push(&mut self, key: usize, share: f32) {
        if share != 0.0 {
            self.read[self.count as usize] = (key as u32, share);
            self.count += 1;
        }
    }

    fn iter(&self) -> impl Iterator<Item = (usize, f32)> {
        let read = self.read.iter().take(self.count as usize);
        read.map(|(key, share)| (*key as usize, *share))
    }
}

/// Calls `each` with every cell read where `x` and `y` cross in a row-major
/// grid of `width` keys along x, and with the cell's share.
#[inline(always)]
pub(crate) fn read_cells(width: usize, x: &Keys, y: &Keys, mut each: impl FnMut(usize, f32)) {
    for (row, down) in y.iter() {
        for (column, across) in x.iter() {
            each(row * width + column, down * across);
        }
    }
}

/// The value there. Between equal cells it is exactly theirs.
pub(crate) fn read_value(cells: &[f32], width: usize, x: &Keys, y: &Keys) -> f32 {
    let first = cells[y.read[0].0 as usize * width + x.read[0].0 as usize];
    let mut value = first;
    read_cells(width, x, y, |cell, share| {
        value += share * (cells[cell] - first);
    });
    value
}

/// How much of each point [`cubic`] takes at `t`.
fn cubic_shares(t: f32) -> [f32; 4] {
    let of = |k: usize| {
        let [a, b, c, d] = std::array::from_fn(|i| if i == k { 1.0 } else { 0.0 });
        cubic::<f32>(a, b, c, d, t)
    };
    [of(0), of(1), of(2), of(3)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bracket_picks_surrounding_indices() {
        let axis = [0.0, 0.5, 1.0];
        assert_eq!(bracket(&axis, 0.25), (0, 1));
        assert_eq!(bracket(&axis, 0.75), (1, 2));
        assert_eq!(bracket(&axis, 0.0), (0, 1));
        assert_eq!(bracket(&axis, 1.0), (1, 2));
    }

    #[test]
    fn an_interior_key_is_the_lower_end_of_its_bracket() {
        let axis = [0.0, 0.25, 0.5, 1.0];
        assert_eq!(bracket(&axis, 0.25), (1, 2));
        assert_eq!(bracket(&axis, 0.5), (2, 3));
        assert_eq!(frac(0.5, axis[2], axis[3]), 0.0);
    }

    #[test]
    fn bracket_single_point_axis_returns_degenerate() {
        let axis = [0.0];
        assert_eq!(bracket(&axis, 0.7), (0, 0));
    }

    const MODES: [InterpolateMode; 4] = [
        InterpolateMode::Nearest,
        InterpolateMode::Linear,
        InterpolateMode::Stepped,
        InterpolateMode::Cubic,
    ];

    fn read(mode: InterpolateMode, value: f32) -> Vec<(usize, f32)> {
        let axis = [0.0, 0.25, 0.5, 1.0];
        Keys::find(&axis, value, false, mode).iter().collect()
    }

    #[test]
    fn a_value_on_a_key_reads_that_key_alone() {
        for mode in MODES {
            for (key, value) in [0.0, 0.25, 0.5, 1.0].into_iter().enumerate() {
                assert_eq!(read(mode, value), [(key, 1.0)], "{mode:?} at {value}");
            }
        }
        assert_eq!(Keys::find(&[0.7], 0.2, false, MODES[1]), Keys::FIRST);
    }

    #[test]
    fn a_value_between_keys_reads_what_its_mode_says() {
        assert_eq!(read(InterpolateMode::Nearest, 0.8), [(3, 1.0)]);
        assert_eq!(read(InterpolateMode::Stepped, 0.8), [(2, 1.0)]);
        assert_eq!(read(InterpolateMode::Linear, 0.625), [(2, 0.75), (3, 0.25)]);
        let cubic = read(InterpolateMode::Cubic, 0.375);
        assert_eq!(
            cubic.iter().map(|(key, _)| *key).collect::<Vec<_>>(),
            [0, 1, 2, 3]
        );
        for ((_, share), expected) in cubic.iter().zip([-0.0625, 0.5625, 0.5625, -0.0625]) {
            assert!((share - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn a_neutral_output_reads_its_key_past_the_rounding_of_another_client() {
        let axis = [0.0, 0.3f32.next_up(), 1.0];
        let find = |neutral| Keys::find(&axis, 0.3, neutral, InterpolateMode::Linear);
        assert_eq!(find(true).iter().collect::<Vec<_>>(), [(1, 1.0)]);
        assert_eq!(find(false).iter().count(), 2);
    }

    #[test]
    fn a_grid_is_read_across_both_axes() {
        let cells: Vec<f32> = (0..12)
            .map(|i| (i % 4) as f32 + 10.0 * (i / 4) as f32)
            .collect();
        let (columns, rows) = ([0.0, 0.2, 0.6, 1.0], [0.0, 0.5, 1.0]);
        let linear = |axis: &[f32], at| Keys::find(axis, at, false, InterpolateMode::Linear);
        let value = read_value(&cells, 4, &linear(&columns, 0.4), &linear(&rows, 0.75));
        assert!((value - 16.5).abs() < 1e-5, "{value}");
        for mode in MODES {
            let x = Keys::find(&columns, 0.31, false, mode);
            let y = Keys::find(&rows, 0.62, false, mode);
            assert_eq!(read_value(&[0.1; 12], 4, &x, &y), 0.1, "{mode:?}");
        }
    }
}
