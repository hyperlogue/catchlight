use glam::{DVec2, Vec2};

use super::tree::Model;
use crate::clm::NodeKind;
use crate::ops::mesh::{Triangle, barycentric};

// In canvas pixels per key. A rigid turn or a shear can move a long way
// without requiring any extra vertices in the interior.
const ERROR: f64 = 0.17;

fn offsets(model: &Model, index: usize, points: &[DVec2]) -> Option<Vec<Vec<DVec2>>> {
    let mut poses = Vec::new();
    let chain = std::iter::successors(Some(index), |&i| model.nodes[i].parent);
    for node in chain {
        let mut cells = model
            .bindings
            .iter()
            .filter(|b| b.node == node)
            .filter_map(|b| b.values.deform_cells())
            .flatten()
            .peekable();
        if cells.peek().is_none() {
            continue;
        }
        // A hair sheet may have no offsets of its own. Sample each
        // enclosing grid independently at the part's rest positions.
        let mut basis = Vec::new();
        if node != index {
            let NodeKind::MeshGroup(grid) = &model.nodes[node].kind else {
                return None;
            };
            for site in barycentric(points, &grid.verts, &grid.tris) {
                let (face, weights) = site?;
                basis.push((grid.tris[face], weights));
            }
        }
        for cell in cells {
            let d = cell.value.as_chunks::<2>().0;
            let read = |i: usize| Vec2::from(d[i]).as_dvec2();
            let values = if node == index {
                (0..points.len()).map(read).collect()
            } else {
                basis
                    .iter()
                    .map(|&(tri, w)| {
                        let [a, b, c] = tri.map(read);
                        a * w[0] + b * w[1] + c * w[2]
                    })
                    .collect()
            };
            poses.push(values);
        }
    }
    Some(poses)
}

pub(super) fn thin(
    model: &Model,
    index: usize,
    pts: &[DVec2],
    tris: &mut Vec<Triangle>,
    pins: &[usize],
) {
    let Some(fields) = offsets(model, index, pts) else {
        return;
    };
    for _ in 0..3 {
        let before = tris.len();
        reduce(pts, tris, pins, &fields);
        if before == tris.len() {
            break;
        }
    }
}

fn bends(i: usize, edges: &[(usize, usize)], pts: &[DVec2], fields: &[Vec<DVec2>]) -> bool {
    // Predict the whole fan from the same two independent directions
    // in every key. Preserve any bend in the sheet or its parents.
    let x = edges[0].0;
    let dx = pts[x] - pts[i];
    let Some(y) = edges.iter().map(|e| e.0).max_by(|&a, &b| {
        dx.perp_dot(pts[a] - pts[i])
            .abs()
            .total_cmp(&dx.perp_dot(pts[b] - pts[i]).abs())
    }) else {
        return true;
    };
    let dy = pts[y] - pts[i];
    let det = dx.perp_dot(dy);
    if det.abs() < 1e-8 {
        return true;
    }
    edges.iter().any(|&(a, _)| {
        let da = pts[a] - pts[i];
        let u = da.perp_dot(dy) / det;
        let v = dx.perp_dot(da) / det;
        fields.iter().any(|f| {
            (f[i] + (f[x] - f[i]) * u + (f[y] - f[i]) * v).distance_squared(f[a]) > ERROR * ERROR
        })
    })
}

pub(super) fn reduce(
    pts: &[DVec2],
    tris: &mut Vec<Triangle>,
    pins: &[usize],
    fields: &[Vec<DVec2>],
) {
    let mut blocked = vec![false; pts.len()];
    for &i in pins {
        blocked[i] = true;
    }
    let mut ring = vec![vec![]; pts.len()];
    for &[a, b, c] in tris.iter() {
        for (i, u, v) in [(a, b, c), (b, c, a), (c, a, b)] {
            ring[i].push((u, v));
        }
    }
    let mut remap: Vec<_> = (0..pts.len()).collect();
    for (i, edges) in ring.iter().enumerate() {
        // Only a closed fan can lose its centre without changing the outline.
        if blocked[i]
            || edges.len() < 3
            || edges
                .iter()
                .any(|&(_, v)| edges.iter().filter(|&&(a, _)| a == v).count() != 1)
        {
            continue;
        }
        if !fields.is_empty() && bends(i, edges, pts, fields) {
            continue;
        }
        // Collapse to the neighbour maximizing the worst altitude/base
        // ratio. The signed ratio rejects flipped or flat triangles.
        let mut best = 0.1;
        for &(q, _) in edges {
            let mut score: f64 = 1.;
            for &(a, b) in edges {
                if a == q || b == q {
                    continue;
                }
                let (u, v) = (pts[a] - pts[q], pts[b] - pts[q]);
                let winding = (pts[a] - pts[i]).perp_dot(pts[b] - pts[i]).signum();
                score = score.min(
                    winding * u.perp_dot(v)
                        / u.length_squared()
                            .max(v.length_squared())
                            .max(u.distance_squared(v)),
                );
            }
            if score > best {
                best = score;
                remap[i] = q;
            }
        }
        // Never change two corners of the same triangle in one pass.
        if remap[i] != i {
            for &(a, _) in edges {
                blocked[a] = true;
            }
        }
    }
    for i in tris.as_flattened_mut() {
        *i = remap[*i];
    }
    tris.retain(|&[a, b, c]| a != b && b != c && a != c);
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::dvec2;

    #[test]
    fn an_interior_point_can_go_only_when_the_whole_fan_moves_together() {
        let points = [
            DVec2::ZERO,
            DVec2::X,
            DVec2::ONE,
            DVec2::Y,
            DVec2::splat(0.5),
        ];
        let fan = vec![[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]];
        let shear: Vec<_> = points.iter().map(|p| dvec2(9. * p.y, -2. * p.x)).collect();
        let mut flat = fan.clone();
        reduce(&points, &mut flat, &[], std::slice::from_ref(&shear));
        assert_eq!(flat.len(), 2);
        for [a, b, c] in flat {
            assert!((points[b] - points[a]).perp_dot(points[c] - points[a]) > 0.);
        }
        let mut pinned = fan.clone();
        reduce(&points, &mut pinned, &[4], &[]);
        assert_eq!(pinned, fan);
        let mut bend = shear.clone();
        bend[4].x += 1.;
        let mut moving = fan.clone();
        reduce(&points, &mut moving, &[], &[shear, bend]);
        assert_eq!(moving, fan);
        let mut open = fan[1..].to_vec();
        reduce(&points, &mut open, &[], &[]);
        assert_eq!(open, fan[1..]);
    }
}
