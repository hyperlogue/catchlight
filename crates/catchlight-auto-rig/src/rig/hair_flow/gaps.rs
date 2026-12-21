//! Cut only the faces over wide empty areas after the spring roots are
//! fixed. The patch boundary is constrained so adjacent locks and the
//! rest of the mesh keep their existing edges.

use std::collections::BTreeSet;

use glam::{DVec2, dvec2};
use spade::{ConstrainedDelaunayTriangulation, Point2, Triangulation};

use super::{PartMesh, Slide};
use crate::grid::Mask;
use crate::ops::cv;
use crate::ops::mesh::{Locator, Triangle};

fn hits(mask: &Mask, [a, b, c]: [DVec2; 3]) -> bool {
    let lo = a.min(b).min(c).floor();
    let hi = a.max(b).max(c).ceil();
    let sign = (b - a).perp_dot(c - a).signum();
    for y in lo.y as usize..(hi.y as usize).min(mask.h()) {
        for x in lo.x as usize..(hi.x as usize).min(mask.w()) {
            if !mask[(y, x)] {
                continue;
            }
            let p = dvec2(x as f64 + 0.5, y as f64 + 0.5);
            if [(a, b), (b, c), (c, a)]
                .iter()
                .all(|&(u, v)| (v - u).perp_dot(p - u) * sign >= -1e-6)
            {
                return true;
            }
        }
    }
    false
}

// A new rim point almost on top of a constrained edge would leave
// a sliver that can flip on a turn. Skip points in very tight corners.
fn inset(
    mut p: DVec2,
    boundary: &BTreeSet<[usize; 2]>,
    tex: &[DVec2],
    scale: f64,
    loc: &Locator,
) -> Option<DVec2> {
    for _ in 0..4 {
        loc.find(p)?;
        let mut next = p;
        for &[i, j] in boundary {
            let d = tex[j] - tex[i];
            let u = (p - tex[i]).dot(d) / d.length_squared();
            let closest = tex[i] + u.clamp(0., 1.) * d;
            let delta = p - closest;
            let margin = (0.08 * d.length()).max(2.5 * scale);
            if delta.length() < margin - 1e-4 {
                next = closest + delta.normalize_or_zero() * margin;
                break;
            }
        }
        if next == p {
            return Some(p);
        }
        p = next;
    }
    None
}

pub(super) fn open(mesh: &mut PartMesh, paint: &Mask, protected: &[bool]) -> Option<Vec<Slide>> {
    let size = dvec2(paint.w() as f64, paint.h() as f64);
    // Ignore gaps too small for a sampling margin on both strands.
    // Scale the clearance with high-resolution source art.
    let scale = (size.max_element() / 1100.).max(1.);
    let radius = (5. * scale).round() as usize;
    let deep = cv::dilate(paint, 2 * radius + 1).not();
    let tex: Vec<_> = mesh.uvs.iter().map(|&p| p * size).collect();
    let (patch, mut rest): (Vec<_>, Vec<_>) = mesh
        .tris
        .iter()
        .copied()
        .partition(|t| !t.iter().any(|&i| protected[i]) && hits(&deep, t.map(|i| tex[i])));
    if patch.is_empty() {
        return None;
    }
    let mut boundary = BTreeSet::new();
    for &[a, b, c] in &patch {
        for (i, j) in [(a, b), (b, c), (c, a)] {
            let key = [i.min(j), i.max(j)];
            if !boundary.insert(key) {
                boundary.remove(&key);
            }
        }
    }
    let mut ids: Vec<_> = patch.iter().flatten().copied().collect();
    ids.sort_unstable();
    ids.dedup();
    let mut free = boundary.clone();
    for &[a, b, c] in &rest {
        for (i, j) in [(a, b), (b, c), (c, a)] {
            free.remove(&[i.min(j), i.max(j)]);
        }
    }
    let mut edges = Vec::new();
    let mut points: Vec<_> = ids.iter().map(|&i| tex[i]).collect();
    let loc = Locator::new(&tex, &patch, 0.);
    let mut extra = Vec::new();
    let clear = cv::dilate(&deep, 2 * (radius - 3) + 1);
    // Split exterior edges at the gap as well. A single uncut edge can
    // otherwise keep two detached tips joined at the end of a slit.
    for &[i, j] in &boundary {
        let [mut last, end] = [i, j].map(|k| ids.partition_point(|&v| v < k));
        if free.contains(&[i, j]) {
            let a = tex[i];
            let b = tex[j];
            let n = a.distance(b).ceil() as usize;
            let empty = |p: DVec2| {
                let p = p.clamp(DVec2::ZERO, size - 1.);
                clear[(p.y as usize, p.x as usize)]
            };
            let mut prev = empty(a);
            for k in 1..n {
                let u = k as f64 / n as f64;
                let p = a.lerp(b, u);
                let here = empty(p);
                if here != prev && p.distance(points[last]).min(p.distance(b)) >= 3. * scale {
                    let next = points.len();
                    edges.push([last, next]);
                    last = next;
                    let index = tex.len() + extra.len();
                    ids.push(index);
                    points.push(p);
                    extra.push(Slide {
                        i: index,
                        tri: [i, j, j],
                        weights: [1. - u, u, 0.],
                    });
                }
                prev = here;
            }
        }
        edges.push([last, end]);
    }
    for contour in cv::find_contours_all(&clear) {
        let path = cv::approx_poly(&contour, 1.6 * scale, true);
        if path.len() < 2 {
            continue;
        }
        for xy in crate::rig::parts::resample(&path, 23. * scale, true) {
            let Some(p) = inset(xy + 0.5, &boundary, &tex, scale, &loc) else {
                continue;
            };
            let Some((k, weights)) = loc.find(p) else {
                continue;
            };
            if weights.iter().any(|&w| w < 1e-6)
                || points
                    .iter()
                    .any(|&q| q.distance_squared(p) < (4. * scale).powi(2))
            {
                continue;
            }
            let i = tex.len() + extra.len();
            extra.push(Slide {
                i,
                tri: patch[k],
                weights,
            });
            ids.push(i);
            points.push(p);
        }
    }
    let sites = points.iter().map(|p| Point2::new(p.x, p.y)).collect();
    let mut conflict = false;
    let cdt =
        ConstrainedDelaunayTriangulation::<Point2<f64>>::try_bulk_load_cdt(sites, edges, |_| {
            conflict = true;
        })
        .ok()?;
    if conflict || cdt.num_vertices() != points.len() {
        return None;
    }
    // Preserve a texel of support for bilinear sampling.
    let paint = cv::dilate(paint, 3);
    for face in cdt.inner_faces() {
        let t: Triangle = face.vertices().map(|v| v.index());
        let [a, b, c] = t.map(|i| points[i]);
        let Some((k, _)) = loc.find((a + b + c) / 3.) else {
            continue;
        };
        if !hits(&paint, [a, b, c]) {
            continue;
        }
        let [x, y, z] = patch[k].map(|j| tex[j]);
        let mut face = t.map(|i| ids[i]);
        if (y - x).perp_dot(z - x) < 0. {
            face.swap(1, 2);
        }
        rest.push(face);
    }
    if rest.is_empty() {
        return None;
    }
    for s in &extra {
        mesh.verts.push(s.interpolate(|i| mesh.verts[i]));
        mesh.uvs.push(s.interpolate(|i| mesh.uvs[i]));
    }
    mesh.tris = rest;
    Some(extra)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet() -> PartMesh {
        let uvs = vec![DVec2::ZERO, DVec2::X, DVec2::ONE, DVec2::Y];
        PartMesh {
            verts: uvs.iter().map(|p| *p * 100.).collect(),
            uvs,
            tris: vec![[0, 1, 2], [0, 2, 3]],
        }
    }

    #[test]
    fn separate_locks_keep_their_paint_without_a_shared_triangle() {
        let paint = Mask::from_fn(100, 100, |_, x| !(20..80).contains(&x));
        let mut mesh = sheet();
        let added = open(&mut mesh, &paint, &[false; 4]).unwrap();
        assert!(!added.is_empty());
        let loc = Locator::new(&mesh.verts, &mesh.tris, 0.);
        for y in 0..100 {
            for x in 0..100 {
                let hit = loc.find(dvec2(x as f64 + 0.5, y as f64 + 0.5)).is_some();
                if paint[(y, x)] {
                    assert!(hit);
                }
                if (35..65).contains(&x) {
                    assert!(!hit);
                }
            }
        }
        for t in &mesh.tris {
            let [a, b, c] = t.map(|i| mesh.verts[i]);
            assert!((b - a).perp_dot(c - a) > 0.);
        }
    }

    #[test]
    fn a_shared_root_can_surround_an_opening() {
        let paint = Mask::from_fn(100, 100, |y, x| {
            !(15..85).contains(&y) || !(30..70).contains(&x)
        });
        let mut mesh = sheet();
        open(&mut mesh, &paint, &[false; 4]).unwrap();
        let loc = Locator::new(&mesh.verts, &mesh.tris, 0.);
        assert!(loc.find(dvec2(50., 50.)).is_none());
        assert!(loc.find(dvec2(50., 10.)).is_some());
        assert!(loc.find(dvec2(50., 90.)).is_some());
    }

    #[test]
    fn narrow_cracks_do_not_split_a_lock() {
        let paint = Mask::from_fn(100, 100, |_, x| x != 43);
        let mut mesh = sheet();
        assert!(open(&mut mesh, &paint, &[false; 4]).is_none());
        assert_eq!(mesh, sheet());
    }
}
