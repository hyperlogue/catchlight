use std::collections::BTreeSet;

use glam::DVec2;

use crate::ops::math::argmax;

#[must_use]
pub fn curve_indices(curves: &[Vec<DVec2>], tolerance: f64) -> Vec<usize> {
    let mut distance = vec![0.0];
    for pair in curves[0].windows(2) {
        distance.push(distance[distance.len() - 1] + pair[0].distance(pair[1]));
    }
    let last = distance.len() - 1;
    let mut selected = BTreeSet::from([0, last]);
    let mut intervals = vec![(0, last)];
    while let Some((start, end)) = intervals.pop() {
        if end - start <= 1 {
            continue;
        }
        let run = (distance[end] - distance[start]).max(1e-12);
        let error = |i: usize| {
            let t = (distance[i] - distance[start]) / run;
            let gap = |curve: &Vec<DVec2>| curve[i].distance(curve[start].lerp(curve[end], t));
            curves.iter().map(gap).fold(0.0, f64::max)
        };
        let errors: Vec<f64> = (start..=end).map(error).collect();
        let worst = argmax(&errors);
        let index = start + worst;
        if errors[worst] > tolerance && start < index && index < end {
            selected.insert(index);
            intervals.extend([(start, index), (index, end)]);
        }
    }
    selected.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::dvec2;

    #[test]
    fn a_curve_keeps_its_corners_in_every_pose() {
        let line = |bend: usize| -> Vec<DVec2> {
            (0..=8)
                .map(|i| dvec2(i as f64, if i == bend { 3.0 } else { 0.0 }))
                .collect()
        };
        assert_eq!(curve_indices(&[line(9)], 0.1), [0, 8]);
        assert_eq!(
            curve_indices(&[line(9), line(3), line(6)], 0.1),
            [0, 2, 3, 4, 5, 6, 7, 8]
        );
    }
}
