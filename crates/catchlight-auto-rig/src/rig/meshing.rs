use std::collections::{BTreeMap, BTreeSet};

use glam::DVec2;

use crate::ops::math::argmax;
use crate::ops::mesh::{Locator, Triangle, convex_hull, delaunay};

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

// All rows of a lid share the same evenly spaced columns in the aligned frame.
pub(super) fn band_columns(rest: &[DVec2], stride: usize, offsets: &[Vec<DVec2>]) -> Vec<usize> {
    // Canvas pixels per sampled deformation. Allow the two edges of
    // a cell to contribute one tolerance each on the diagonal.
    const ERROR: f64 = 0.03;
    let close = |p: DVec2, q: DVec2| p.distance_squared(q) <= ERROR * ERROR;
    let fits = |left: usize, right: usize| {
        for col in left + 1..right {
            let t = (col - left) as f64 / (right - left) as f64;
            for row in (0..rest.len()).step_by(stride) {
                let (a, b, i) = (row + left, row + right, row + col);
                let straight = |p: &[DVec2]| close(p[i], p[a].lerp(p[b], t));
                if !straight(rest) || !offsets.iter().all(|p| straight(p)) {
                    return false;
                }
                // A longer diagonal can change the motion inside a band
                // even when both edges are straight. Check where it crosses
                // each original column.
                if i + stride < rest.len() {
                    let across = rest[a].lerp(rest[b + stride], t);
                    let down = rest[i + stride] - rest[i];
                    let u = ((across - rest[i]).dot(down) / down.length_squared().max(1e-12))
                        .clamp(0., 1.);
                    if !offsets.iter().all(|p| {
                        p[a].lerp(p[b + stride], t)
                            .distance_squared(p[i].lerp(p[i + stride], u))
                            <= (2. * ERROR).powi(2)
                    }) {
                        return false;
                    }
                }
            }
        }
        true
    };
    // Preserve short spans where the parent turns the whole eye.
    let limit = (stride - 1).div_ceil(48);
    let mut columns = vec![0];
    let mut left = 0;
    while left + 1 < stride {
        let mut right = (left + limit).min(stride - 1);
        while !fits(left, right) {
            right -= 1;
        }
        columns.push(right);
        left = right;
    }
    columns
}

#[must_use]
pub fn simplify(
    points: Vec<DVec2>,
    triangles: Vec<Triangle>,
    motion: impl Fn(&[DVec2]) -> Vec<Vec<DVec2>>,
    tolerance: f64,
) -> (Vec<DVec2>, Vec<Triangle>) {
    let Some(simpler) = simplified(&points, &triangles, motion, tolerance) else {
        return (points, triangles);
    };
    simpler
}

fn simplified(
    points: &[DVec2],
    triangles: &[Triangle],
    motion: impl Fn(&[DVec2]) -> Vec<Vec<DVec2>>,
    tolerance: f64,
) -> Option<(Vec<DVec2>, Vec<Triangle>)> {
    if points.len() <= 4 {
        return None;
    }
    let edges: BTreeSet<[usize; 2]> = triangles
        .iter()
        .flat_map(|&[a, b, c]| [[a, b], [b, c], [c, a]])
        .map(|[a, b]| [a.min(b), a.max(b)])
        .collect();
    let mut probes = points.to_vec();
    probes.extend(edges.iter().map(|&[a, b]| points[a].midpoint(points[b])));
    probes.extend(
        triangles
            .iter()
            .map(|t| t.iter().map(|&i| points[i]).sum::<DVec2>() / 3.0),
    );
    let reference = motion(&probes);
    assert!(reference.iter().all(|pose| pose.len() == probes.len()));
    let mut selected: BTreeSet<usize> = convex_hull(points).into_iter().collect();
    while (selected.len() as f64) < points.len() as f64 * 0.85 {
        let indices: Vec<usize> = selected.iter().copied().collect();
        let vertices: Vec<DVec2> = indices.iter().map(|&i| probes[i]).collect();
        let cells = delaunay(&vertices);
        let locator = Locator::new(&vertices, &cells, 1e-9);
        let mut worst: BTreeMap<usize, (f64, usize)> = BTreeMap::new();
        for (i, &probe) in probes.iter().enumerate() {
            let (cell, weights) = locator.find(probe)?;
            let corners = cells[cell].map(|corner| indices[corner]);
            let error = reference
                .iter()
                .map(|pose| {
                    let corners = corners.iter().zip(weights);
                    let predicted: DVec2 = corners.map(|(&c, weight)| pose[c] * weight).sum();
                    predicted.distance(pose[i])
                })
                .fold(0.0, f64::max);
            let held = worst.entry(cell).or_insert((tolerance, i));
            if error > held.0 {
                *held = (error, i);
            }
        }
        worst.retain(|_, held| held.0 > tolerance);
        if worst.is_empty() {
            return Some((vertices, cells));
        }
        let before = selected.len();
        selected.extend(worst.values().map(|held| held.1));
        if selected.len() == before {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::layers::Rect;
    use crate::rig::parts::lattice;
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

    #[test]
    fn a_band_checks_motion_along_the_new_diagonal() {
        let (rest, _, _) = lattice(&Rect::new(0., 0., 96., 1.), 96, 1, &[]);
        let still = band_columns(&rest, 97, &[]);
        assert!(still.len() < 97);
        assert_eq!((still.first(), still.last()), (Some(&0), Some(&96)));

        // Both rows stay straight, but the lower one shears past the upper.
        let shear = rest.iter().map(|p| dvec2(p.x * p.y, 0.)).collect();
        assert_eq!(
            band_columns(&rest, 97, &[shear]),
            (0..97).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_mesh_keeps_only_what_its_motion_needs() {
        let bounds = Rect::new(0.0, 0.0, 8.0, 8.0);
        let (points, _, triangles) = lattice(&bounds, 8, 8, &[]);
        let straight = |points: &[DVec2]| vec![points.iter().map(|p| *p * 0.5).collect()];
        let (kept, cells) = simplify(points.clone(), triangles.clone(), straight, 1e-6);
        assert_eq!((kept.len(), cells.len()), (4, 2));
        let folded = |points: &[DVec2]| {
            vec![
                points
                    .iter()
                    .map(|p| dvec2(0.0, (p.x - 4.0).max(0.0)))
                    .collect(),
            ]
        };
        let (kept, _) = simplify(points.clone(), triangles.clone(), folded, 1e-6);
        assert!(kept.len() > 4 && kept.len() < 70);
        let wild = |points: &[DVec2]| {
            vec![
                points
                    .iter()
                    .map(|p| dvec2((p.x * 9.0).sin(), (p.y * 7.0).cos()))
                    .collect(),
            ]
        };
        let (kept, cells) = simplify(points.clone(), triangles.clone(), wild, 1e-6);
        assert_eq!((kept, cells), (points, triangles));
    }
}
