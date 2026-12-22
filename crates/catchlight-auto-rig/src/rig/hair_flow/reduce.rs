//! Thin the aligned mesh against the original painted surface in every
//! sampled pose. Retaining endpoints keeps all existing bindings exact
//! there, even after several passes of edge collapses.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use catchlight_core::{Model, ModelError, NodeId, ParamId};
use glam::{DVec2, Vec2};

use super::{Flow, HairFlow, Slide, gaps, slots, turns};
use crate::error::Result;
use crate::ops::mesh::{Locator, Triangle};
use crate::ops::par;
use crate::rig::parts::PartMesh;
use crate::rigmeasure;

const MAX_ERROR_PX: f64 = 0.33;
const MIN_AREA_RATIO: f64 = 0.20;

type Ring = Vec<(usize, usize)>;

struct Surface<'a> {
    mesh: &'a PartMesh,
    poses: &'a [&'a [DVec2]],
    locator: Locator,
    tested: HashMap<Triangle, bool>,
}

// Signed altitude relative to the longest side.
fn quality(a: DVec2, b: DVec2, c: DVec2) -> f64 {
    let longest = a
        .distance_squared(b)
        .max(a.distance_squared(c))
        .max(b.distance_squared(c));
    (b - a).perp_dot(c - a) / longest.max(1e-12)
}

impl Surface<'_> {
    // Collapse only a single fan. Two locks can touch at a vertex
    // without sharing an edge.
    fn targets(&self, i: usize, edges: &[(usize, usize)], texels: DVec2) -> Option<Vec<usize>> {
        let mut targets = Vec::with_capacity(edges.len());
        let first = edges
            .iter()
            .map(|e| e.0)
            .find(|&u| !edges.iter().any(|&(_, v)| v == u))
            .unwrap_or(edges[0].0);
        let mut last = first;
        for _ in edges {
            if targets.contains(&last) {
                return None;
            }
            targets.push(last);
            last = edges.iter().find(|&&(u, _)| u == last)?.1;
        }
        if first == last {
            return Some(targets);
        }
        if targets.contains(&last) {
            return None;
        }
        // Boundary vertices may only merge along a straight outline.
        let pts = &self.mesh.verts;
        let line = pts[last] - pts[first];
        let x = (pts[i] - pts[first]).dot(line) / line.length_squared();
        if !(0.0..1.).contains(&x)
            || pts[i].distance(pts[first] + line * x) > 0.0001
            || crosses_texel([first, i, last].map(|j| self.mesh.uvs[j] * texels))
            || self.poses.iter().any(|p| {
                p[i].distance_squared(p[first].lerp(p[last], x)) > MAX_ERROR_PX * MAX_ERROR_PX
            })
        {
            return None;
        }
        Some(vec![first, last])
    }

    fn accepts(&mut self, t: Triangle) -> bool {
        let mut key = t;
        key.sort_unstable();
        if let Some(&ok) = self.tested.get(&key) {
            return ok;
        }
        let ok = self.check(t);
        self.tested.insert(key, ok);
        ok
    }

    fn check(&self, t: Triangle) -> bool {
        let mesh = self.mesh;
        let [a, b, c] = t.map(|i| mesh.verts[i]);
        let area = (b - a).perp_dot(c - a);
        if self.poses.iter().any(|pose| {
            let [u, v, w] = t.map(|i| pose[i]);
            (v - u).perp_dot(w - u) / area < MIN_AREA_RATIO
        }) {
            return false;
        }
        // The difference between two piecewise affine maps is affine on
        // every intersection polygon. Its norm peaks at one of the corners:
        // an original vertex, a retained vertex, or a crossing of edges.
        let [a, b, c] = t.map(|i| mesh.uvs[i]);
        let det = (b - a).perp_dot(c - a);
        if det.abs() < 1e-14 {
            return false;
        }
        let mut seen = Vec::new();
        for index in self.locator.overlapping(a.min(b).min(c), a.max(b).max(c)) {
            if seen.contains(&index) {
                continue;
            }
            seen.push(index);
            let [i, j, k] = mesh.tris[index];
            for (u, v) in [(i, j), (j, k), (k, i)] {
                let p = mesh.uvs[u];
                if !t.contains(&u) {
                    let x = (p - a).perp_dot(c - a) / det;
                    let y = (b - a).perp_dot(p - a) / det;
                    if x >= -1e-8
                        && y >= -1e-8
                        && x + y <= 1. + 1e-8
                        && self.poses.iter().any(|pose| {
                            let [l, m, n] = t.map(|i| pose[i]);
                            (l + (m - l) * x + (n - l) * y).distance_squared(pose[u])
                                > MAX_ERROR_PX * MAX_ERROR_PX
                        })
                    {
                        return false;
                    }
                }
                if !self.crossings_match(t, u, v) {
                    return false;
                }
            }
        }
        true
    }

    fn crossings_match(&self, t: Triangle, u: usize, v: usize) -> bool {
        let uv = &self.mesh.uvs;
        let p = uv[u];
        let edge = uv[v] - p;
        for (s, e) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            if u == s || u == e || v == s || v == e {
                continue;
            }
            let start = uv[s];
            let span = uv[e] - start;
            let d = edge.perp_dot(span);
            if d.abs() < 1e-14 {
                continue;
            }
            let x = (start - p).perp_dot(span) / d;
            let y = (start - p).perp_dot(edge) / d;
            if (0.0..1.).contains(&x)
                && (0.0..1.).contains(&y)
                && self.poses.iter().any(|pose| {
                    pose[u]
                        .lerp(pose[v], x)
                        .distance_squared(pose[s].lerp(pose[e], y))
                        > MAX_ERROR_PX * MAX_ERROR_PX
                })
            {
                return false;
            }
        }
        true
    }
}

fn alignment(pts: &[DVec2], axes: &[Option<DVec2>], i: usize, q: usize) -> f64 {
    axes[i].map_or(0., |d| d.dot((pts[q] - pts[i]).normalize_or_zero()).abs())
}

fn rank_targets(
    pts: &[DVec2],
    axes: &[Option<DVec2>],
    ring: &[Ring],
    i: usize,
    targets: Vec<usize>,
) -> Vec<(f64, usize)> {
    let edges = &ring[i];
    let mut options = Vec::new();
    'candidate: for q in targets {
        let mut shape = 1_f64;
        for &(a, b) in edges {
            if a != q && b != q {
                let sign = (pts[a] - pts[i]).perp_dot(pts[b] - pts[i]).signum();
                shape = shape.min(quality(pts[q], pts[a], pts[b]) * sign);
            }
        }
        if shape < 0.105 {
            continue;
        }
        let along = alignment(pts, axes, i, q);
        let mut continuity = 0.;
        for &(j, _) in edges {
            if j == q {
                continue;
            }
            if let Some(axis) = axes[j] {
                let projection = |k: usize| axis.dot((pts[k] - pts[j]).normalize_or_zero());
                let old = projection(i);
                let new = projection(q);
                let other = ring[j]
                    .iter()
                    .flat_map(|&(u, v)| [u, v])
                    .filter(|&k| k != i)
                    .map(|k| projection(k) * old.signum())
                    .fold(0., f64::max);
                let next = other.max(new * old.signum());
                // Keep a strong tangent on the same side of the neighbour.
                // The two cosines allow about 3 degrees of slack.
                if old.abs() > 0.98 && next < 0.97 {
                    continue 'candidate;
                }
                continuity += next.powi(32) - other.max(old.abs()).powi(32);
            }
        }
        options.push((shape + 0.55 * along.powi(8) + 0.8 * continuity, q));
    }
    options.sort_by(|a, b| b.0.total_cmp(&a.0));
    options
}

fn simplify(mesh: &PartMesh, flow: &Flow, pins: &[usize], poses: &[&[DVec2]]) -> Vec<Triangle> {
    let pts = &mesh.verts;
    let mut tris = mesh.tris.clone();
    let mut surface = Surface {
        mesh,
        poses,
        locator: Locator::new(&mesh.uvs, &mesh.tris, 0.),
        tested: HashMap::new(),
    };
    let mut fixed = vec![false; pts.len()];
    for &i in pins {
        fixed[i] = true;
    }
    for &t in &mesh.tris {
        let area = |points: &[DVec2]| {
            let [u, v, w] = t.map(|i| points[i]);
            (v - u).perp_dot(w - u)
        };
        let rest = area(pts);
        if poses.iter().any(|pose| area(pose) / rest < MIN_AREA_RATIO) {
            for i in t {
                fixed[i] = true;
            }
        }
    }
    let axes: Vec<_> = mesh
        .uvs
        .iter()
        .map(|&p| flow.at(p).map(|(axis, _)| axis))
        .collect();
    loop {
        let mut ring = vec![Vec::new(); pts.len()];
        for &[a, b, c] in &tris {
            for (i, u, v) in [(a, b, c), (b, c, a), (c, a, b)] {
                ring[i].push((u, v));
            }
        }
        // Adjacent collapses must wait for the new connectivity.
        let mut blocked = fixed.clone();
        let mut remap: Vec<_> = (0..pts.len()).collect();
        let mut order = Vec::new();
        for (i, edges) in ring.iter().enumerate() {
            if fixed[i] || edges.len() < 2 {
                continue;
            }
            let best = edges
                .iter()
                .map(|&(u, _)| alignment(pts, &axes, i, u))
                .fold(0., f64::max);
            order.push((best, i));
        }
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, i) in order {
            if blocked[i] {
                continue;
            }
            let edges = &ring[i];
            let Some(targets) = surface.targets(i, edges, flow.texels) else {
                continue;
            };
            let options = rank_targets(pts, &axes, &ring, i, targets);
            for (_, q) in options {
                if edges
                    .iter()
                    .all(|&(a, b)| a == q || b == q || surface.accepts([q, a, b]))
                {
                    remap[i] = q;
                    for &(a, b) in edges {
                        blocked[a] = true;
                        blocked[b] = true;
                    }
                    break;
                }
            }
        }
        let before = tris.len();
        for i in tris.as_flattened_mut() {
            *i = remap[*i];
        }
        tris.retain(|&[a, b, c]| a != b && b != c && a != c);
        if tris.len() == before {
            break;
        }
    }
    orient(&mut surface, &mut tris, &axes, &fixed);
    tris
}

pub(super) fn apply(flow: HairFlow, models: &mut [&mut Model]) -> Result<()> {
    let ids = || flow.0.iter().map(|(id, _)| id);
    let mut poses = turns(models[0], ids())?;
    if poses.is_empty() {
        return Ok(());
    }
    let mut axes = Vec::new();
    for (axis, name) in [
        "head_yaw",
        "head_pitch",
        "head_roll",
        "body_yaw",
        "body_pitch",
        "body_roll",
    ]
    .into_iter()
    .enumerate()
    {
        let id = ParamId::new(name).map_err(ModelError::from)?;
        if let Some(p) = models[0].param(&id) {
            axes.push((axis, id, p.min, p.max));
        }
    }
    // Pair the eight head corners with matching and opposing body turns.
    for key in 0..16 {
        let pose: Vec<_> = axes
            .iter()
            .map(|&(j, ref id, min, max)| {
                (
                    id,
                    f64::from(if (key & (1 << (j % 3)) == 0) ^ (j >= 3 && key >= 8) {
                        min
                    } else {
                        max
                    }),
                )
            })
            .collect();
        poses.push(rigmeasure::geometry(models[0], &pose, ids())?);
    }
    for swing in par::map(models, |model| rigmeasure::swing_geometry(model, ids())) {
        poses.extend(swing?);
    }
    let mut edits = Vec::new();
    for edit in par::map(&flow.0, |(id, field)| {
        propose(models, id, field, &poses, &[])
    }) {
        if let Some(edit) = edit? {
            edits.push(edit);
        }
    }
    // A spring can peak between samples. Retry only the affected layers,
    // preserving the dense neighbourhood around each squeezed face.
    let folds = folded_faces(models, &edits)?;
    let mut retry = Vec::new();
    for edit in edits {
        if let Some(indices) = folds.get(&edit.id) {
            let corners: Vec<_> = indices
                .iter()
                .flat_map(|&t| edit.reduced.tris[t].map(|i| edit.kept[i]))
                .flat_map(|i| {
                    edit.extra
                        .iter()
                        .find(|s| s.i == i)
                        .map_or([i; 3], |s| s.tri)
                })
                .collect();
            if let Some((id, field)) = flow.0.iter().find(|(id, _)| *id == edit.id)
                && let Some(next) = propose(models, id, field, &poses, &corners)?
            {
                retry.push(next);
            }
        } else {
            for m in &mut *models {
                edit.install(m)?;
            }
        }
    }
    drop(poses);
    let remaining = folded_faces(models, &retry)?;
    for edit in retry {
        if !remaining.contains_key(&edit.id) {
            for m in &mut *models {
                edit.install(m)?;
            }
        }
    }
    Ok(())
}

fn propose(
    models: &[&mut Model],
    id: &NodeId,
    field: &Flow,
    poses: &[rigmeasure::Geometry],
    corners: &[usize],
) -> Result<Option<Reduction>> {
    let Some(original) = models[0].node_mesh(id) else {
        return Ok(None);
    };
    if original.origin != [0.; 2]
        || models
            .iter()
            .skip(1)
            .any(|m| m.node_mesh(id) != Some(original))
    {
        return Ok(None);
    }
    let mut mesh = rigmeasure::mesh(models[0], id)?;
    if mesh.uvs.len() != mesh.verts.len() || mesh.tris.len() < 3 {
        return Ok(None);
    }
    let mut pins: Vec<_> = models
        .iter()
        .flat_map(|m| slots(m, id))
        .map(|(_, v)| v as usize)
        .collect();
    if !corners.is_empty() {
        for &t in &mesh.tris {
            if t.iter().any(|i| corners.contains(i)) {
                pins.extend(t);
            }
        }
    }
    let samples: Vec<_> = poses.iter().map(|g| g[id].as_slice()).collect();
    let tris = simplify(&mesh, field, &pins, &samples);
    let unchanged = tris.len() == mesh.tris.len();
    mesh.tris = tris;
    let mut protected = vec![false; mesh.verts.len()];
    for &i in corners {
        protected[i] = true;
    }
    for &t in &mesh.tris {
        let area = |pts: &[DVec2]| {
            let [a, b, c] = t.map(|i| pts[i]);
            (b - a).perp_dot(c - a)
        };
        let rest = area(&mesh.verts);
        if samples.iter().any(|pose| area(pose) / rest < 0.35) {
            for i in t {
                protected[i] = true;
            }
        }
    }
    let extra = gaps::open(&mut mesh, &field.paint, &protected);
    if unchanged && extra.is_none() {
        return Ok(None);
    }
    let (reduced, kept) = PartMesh::indexed(&mesh.verts, &mesh.uvs, mesh.tris, &pins);
    Ok(Some(Reduction {
        id: id.clone(),
        reduced,
        kept,
        extra: extra.unwrap_or_default(),
    }))
}

fn folded_faces(
    models: &[&mut Model],
    edits: &[Reduction],
) -> Result<BTreeMap<NodeId, BTreeSet<usize>>> {
    let mut bad = BTreeMap::<NodeId, BTreeSet<usize>>::new();
    if edits.is_empty() {
        return Ok(bad);
    }
    let parts = edits.iter().map(|edit| edit.id.clone()).collect();
    let trials = par::map(models, |model| -> Result<_> {
        let mut trial = (**model).clone();
        for edit in edits {
            edit.install(&mut trial)?;
        }
        let run = |release| -> Result<_> {
            let mut found = Vec::new();
            rigmeasure::inspect_hair_folds(&trial, &parts, release, |id, face| {
                found.push((id.clone(), face));
            })?;
            Ok(found)
        };
        Ok(par::join(|| run(false), || run(true)))
    });
    for result in trials {
        let (burst, release) = result?;
        for (id, face) in burst?.into_iter().chain(release?) {
            bad.entry(id).or_default().insert(face);
        }
    }
    Ok(bad)
}

struct Reduction {
    id: NodeId,
    reduced: PartMesh,
    kept: Vec<usize>,
    extra: Vec<Slide>,
}

impl Reduction {
    fn install(&self, model: &mut Model) -> Result<()> {
        let anchors = slots(model, &self.id);
        model.set_node_mesh_with(&self.id, crate::clm::mesh(&self.reduced), |_, _, d| {
            let pairs = d.as_chunks::<2>().0;
            self.kept
                .iter()
                .flat_map(|&i| {
                    if i < pairs.len() {
                        pairs[i]
                    } else {
                        self.extra[i - pairs.len()]
                            .interpolate(|j| Vec2::from(pairs[j]).as_dvec2())
                            .as_vec2()
                            .to_array()
                    }
                })
                .collect()
        })?;
        for (slot, v) in anchors {
            // PartMesh::indexed preserves order and every slot was pinned.
            let index = self.kept.partition_point(|&i| i < v as usize);
            model.slot_fill(&self.id, &slot, index as u32)?;
        }
        Ok(())
    }
}

// A straight edge in canvas pixels can have a tiny kink after UVs are
// rounded to f32. Even that kink can straddle a texel centre.
fn crosses_texel([a, b, c]: [DVec2; 3]) -> bool {
    let det = (b - a).perp_dot(c - a);
    if det == 0. {
        return false;
    }
    let sign = det.signum();
    let lo = a.min(b).min(c).floor();
    let hi = a.max(b).max(c).ceil();
    for y in lo.y as usize..hi.y as usize {
        for x in lo.x as usize..hi.x as usize {
            let p = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
            if [(a, b), (b, c), (c, a)]
                .iter()
                .all(|&(u, v)| (v - u).perp_dot(p - u) * sign >= -1e-7)
            {
                return true;
            }
        }
    }
    false
}

fn orient(
    surface: &mut Surface<'_>,
    tris: &mut [Triangle],
    axes: &[Option<DVec2>],
    fixed: &[bool],
) {
    let pts = &surface.mesh.verts;
    let score = |i: usize, j: usize| {
        let d = (pts[i] - pts[j]).normalize_or_zero();
        [i, j]
            .into_iter()
            .map(|k| axes[k].map_or(0., |axis| axis.dot(d).powi(32)))
            .sum::<f64>()
    };
    for _ in 0..2 {
        let mut across = HashMap::new();
        let mut changed = vec![false; tris.len()];
        for i in 0..tris.len() {
            let [a, b, c] = tris[i];
            for (u, v, r) in [(a, b, c), (b, c, a), (c, a, b)] {
                let Some((j, s)) = across.remove(&(v, u)) else {
                    across.insert((u, v), (i, r));
                    continue;
                };
                if changed[j]
                    || [u, v, r, s].iter().any(|&k| fixed[k])
                    || score(r, s) < score(u, v) + 0.16
                {
                    continue;
                }
                let sign = quality(pts[u], pts[v], pts[r]).signum();
                let pair = [[u, s, r], [v, r, s]];
                if pair
                    .iter()
                    .all(|&[x, y, z]| quality(pts[x], pts[y], pts[z]) * sign >= 0.11)
                    && pair.into_iter().all(|t| surface.accepts(t))
                {
                    [tris[i], tris[j]] = pair;
                    changed[i] = true;
                    changed[j] = true;
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::dvec2;

    #[test]
    fn a_collapse_continues_the_painted_row_through_the_removed_vertex() {
        let pts = [DVec2::ZERO, DVec2::X, DVec2::Y, -DVec2::X, -DVec2::Y];
        let mut ring = vec![vec![]; 5];
        ring[0] = vec![(1, 2), (2, 3), (3, 4), (4, 1)];
        ring[1] = vec![(2, 0), (0, 4)];
        let mut axes = [None; 5];
        axes[1] = Some(DVec2::X);
        let ranked = rank_targets(&pts, &axes, &ring, 0, vec![2, 3, 4]);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].1, 3);
    }

    #[test]
    fn a_preset_can_squeeze_a_new_face_even_with_subpixel_motion() {
        let mesh = PartMesh {
            verts: vec![DVec2::ZERO, DVec2::X, DVec2::ONE, DVec2::Y],
            uvs: vec![DVec2::ZERO, DVec2::X, DVec2::ONE, DVec2::Y],
            tris: vec![[0, 1, 2], [0, 2, 3]],
        };
        let mut release = mesh.verts.clone();
        release[0] = DVec2::splat(0.42);
        let mut surface = Surface {
            mesh: &mesh,
            poses: &[&mesh.verts, &release],
            locator: Locator::new(&mesh.uvs, &mesh.tris, 0.),
            tested: HashMap::new(),
        };
        // The original pair retains 58% of its area. Changing the
        // diagonal would leave only 16% on one side.
        assert!(mesh.tris.iter().all(|&t| surface.accepts(t)));
        assert!(!surface.accepts([0, 1, 3]));
    }

    #[test]
    fn a_new_diagonal_can_move_paint_between_unchanged_corners() {
        let verts = vec![DVec2::ZERO, DVec2::X, DVec2::ONE, DVec2::Y];
        let mesh = PartMesh {
            uvs: verts.clone(),
            verts,
            tris: vec![[0, 1, 2], [0, 2, 3]],
        };
        let accepted = |pose: &[DVec2]| {
            Surface {
                mesh: &mesh,
                poses: &[pose],
                locator: Locator::new(&mesh.uvs, &mesh.tris, 0.),
                tested: HashMap::new(),
            }
            .check([0, 1, 3])
        };
        assert!(accepted(&mesh.verts));
        let mut moved = mesh.verts.clone();
        moved[1].x = 2.;
        assert!(!accepted(&moved));
    }

    #[test]
    fn a_subpixel_outline_change_can_still_clip_a_texel() {
        let outline = |y| [dvec2(0., y), dvec2(1.5, y - 0.00002), dvec2(3., y)];
        assert!(crosses_texel(outline(0.50001)));
        assert!(!crosses_texel(outline(0.51)));
    }
}
