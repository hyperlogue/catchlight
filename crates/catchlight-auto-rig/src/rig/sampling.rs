use glam::DVec2;

const EXACT: f64 = 1e-5;

fn lerp_index(axis: &[f64], held: &[usize]) -> Vec<(usize, usize, f64)> {
    if held.len() == 1 {
        return vec![(held[0], held[0], 0.0); axis.len()];
    }
    axis.iter()
        .map(|&at| {
            let right = held
                .partition_point(|&i| axis[i] <= at)
                .clamp(1, held.len() - 1);
            let (low, high) = (held[right - 1], held[right]);
            (low, high, (at - axis[low]) / (axis[high] - axis[low]))
        })
        .collect()
}

#[must_use]
pub fn keys(
    positions: &[Vec<f64>; 2],
    defaults: [f64; 2],
    probes: &[Vec<DVec2>],
) -> [Vec<usize>; 2] {
    let axes = [0, 1].map(|d| -> Vec<f64> {
        positions[d]
            .iter()
            .map(|&at| f64::from(at as f32))
            .collect()
    });
    let columns = axes[1].len();
    assert_eq!(probes.len(), axes[0].len() * columns);
    let mut keep = [0, 1].map(|d| -> Vec<usize> {
        let last = axes[d].len() - 1;
        (0..=last)
            .filter(|&i| i == 0 || i == last || (axes[d][i] - defaults[d]).abs() < 1e-6)
            .collect()
    });
    let worst = |keep: &[Vec<usize>; 2]| {
        let along = lerp_index(&axes[0], &keep[0]);
        let across = lerp_index(&axes[1], &keep[1]);
        let mut worst = (0.0, [0, 0]);
        for (i, &(a, b, t)) in along.iter().enumerate() {
            for (j, &(c, d, s)) in across.iter().enumerate() {
                if (i == a && t == 0. || i == b && t == 1.)
                    && (j == c && s == 0. || j == d && s == 1.)
                {
                    continue;
                }
                let corner = |row: usize, column: usize| &probes[row * columns + column];
                let corners = [corner(a, c), corner(b, c), corner(a, d), corner(b, d)];
                let target = corner(i, j);
                let error = (0..target.len())
                    .map(|k| {
                        let near = corners[0][k] * (1.0 - t) + corners[1][k] * t;
                        let far = corners[2][k] * (1.0 - t) + corners[3][k] * t;
                        target[k].distance(near * (1.0 - s) + far * s)
                    })
                    .fold(0.0, f64::max);
                if error > worst.0 {
                    worst = (error, [i, j]);
                }
            }
        }
        worst
    };
    let mut current = worst(&keep);
    loop {
        let (error, at) = current;
        if error <= EXACT {
            return keep;
        }
        let trials = [0, 1].into_iter().filter_map(|d| {
            let slot = keep[d].binary_search(&at[d]).err()?;
            let mut trial = keep.clone();
            trial[d].insert(slot, at[d]);
            let size = trial[0].len() * trial[1].len();
            let (error, at) = worst(&trial);
            Some((error, size, at, trial))
        });
        let best = trials.min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let Some((error, _, at, trial)) = best else {
            return keep;
        };
        current = (error, at);
        keep = trial;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::dvec2;

    fn sampled(positions: &[Vec<f64>; 2], motion: impl Fn(f64, f64) -> f64) -> Vec<Vec<DVec2>> {
        let mut out = Vec::new();
        for &x in &positions[0] {
            for &y in &positions[1] {
                out.push(vec![DVec2::ZERO, dvec2(0.0, motion(x, y))]);
            }
        }
        out
    }

    #[test]
    fn only_keys_that_bend_the_motion_are_kept() {
        let positions = [vec![0.0, 0.25, 0.5, 0.75, 1.0], vec![0.0, 0.5, 1.0]];
        let straight = sampled(&positions, |x, y| x * y);
        assert_eq!(
            keys(&positions, [0.5, 0.0], &straight),
            [vec![0, 2, 4], vec![0, 2]]
        );
        let bent = sampled(&positions, |x, y| y * (x - 0.75).max(0.0));
        assert_eq!(
            keys(&positions, [0.0, 0.0], &bent),
            [vec![0, 3, 4], vec![0, 2]]
        );
    }

    #[test]
    fn a_single_axis_has_one_row() {
        let positions = [vec![0.0, 0.5, 1.0], vec![0.0]];
        let bent = sampled(&positions, |x, _| x * x);
        assert_eq!(
            keys(&positions, [0.0, 0.0], &bent),
            [vec![0, 1, 2], vec![0]]
        );
    }
}
