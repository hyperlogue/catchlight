//! Mesh groups: vertex-level deforms applied to a subtree.

use glam::swizzles::Vec4Swizzles;
use glam::{Affine2, BVec4A, Mat2, Mat4, Vec2, Vec4};

use crate::{
    components::{Mesh, MeshIndices, NodeIdx, NodeKind, checked_affine_inverse},
    deform::DeformSource,
    node::NodeTree,
    puppet::{Arena, GlobalTransforms},
};
use std::{collections::HashMap, sync::Arc};

/// At rest, reuse the baked weights. For a moving point the triangle is
/// only a hint and the current position decides containment.
#[derive(Debug, Clone)]
pub struct ChildPins {
    vertices: Vec<Pin>,
    child_to_group: Affine2,
    observed_vertices: Option<Box<[usize]>>,
}

#[derive(Debug, Clone, Copy)]
struct Pin {
    triangle: u32,
    // NaN marks an uncovered point. Triangle zero is also a valid hint.
    weights: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroupSample {
    pub(crate) parent: NodeIdx,
    generation: u64,
    to_group: Affine2,
    to_child: Affine2,
    observed_only: bool,
}

#[derive(Debug, Clone, Default)]
pub struct MeshGroupPins {
    /// Shared with the copies that [`Arena::retain_geometry`] thins out.
    lattice: Arc<RestLattice>,
    pub(crate) per_child: HashMap<NodeIdx, ChildPins>,
}

/// A mesh group's lattice at rest.
#[derive(Debug, Default)]
struct RestLattice {
    /// `v - origin`, the space points are looked up in.
    vertices: Vec<Vec2>,
    triangles: Vec<[u32; 3]>,
    slopes: Vec<Slopes>,
}

/// How the weights of a triangle's second and third vertex grow away from its
/// first. Good for telling that a point is clearly in or out, not for warping it.
#[derive(Debug, Clone, Copy)]
struct Slopes {
    corner: Vec2,
    v: Vec2,
    w: Vec2,
}

/// Above the `f32` error of any weight compared with it, so a weight farther
/// from zero has the sign [`contains_point`] sees.
const CLEAR: f32 = 1e-3;

impl Slopes {
    fn new([a, b, c]: [Vec2; 3]) -> Self {
        let (ab, ac) = (b.as_dvec2() - a.as_dvec2(), c.as_dvec2() - a.as_dvec2());
        let area = ab.perp_dot(ac);
        let (v, w) = (-ac.perp() / area, ab.perp() / area);
        // Longest edge over least height. The error grows with it: 7e-5 at 256.
        let stretch = v.length().max(w.length()) * ab.length().max(ac.length());
        if area.abs() >= 1e-10 && stretch < 256.0 {
            Self {
                corner: a,
                v: v.as_vec2(),
                w: w.as_vec2(),
            }
        } else {
            // Every point gets a weight of zero, and with it the exact test.
            Self {
                corner: a,
                v: Vec2::ZERO,
                w: Vec2::ZERO,
            }
        }
    }
}

impl RestLattice {
    fn new(mesh: &Mesh) -> Self {
        let vertices: Vec<_> = mesh.vertices.iter().map(|v| *v - mesh.origin).collect();
        let count = if vertices.is_empty() {
            0
        } else {
            triangle_count(&mesh.indices)
        };
        // One without three vertices holds no point, but still counts.
        let triangles: Vec<_> = (0..count)
            .map(|id| {
                triangle_indices(&mesh.indices, id, vertices.len())
                    .map_or([0; 3], |ids| ids.map(|i| i as u32))
            })
            .collect();
        let slopes = triangles
            .iter()
            .map(|ids| Slopes::new(ids.map(|i| vertices[i as usize])))
            .collect();
        Self {
            vertices,
            triangles,
            slopes,
        }
    }

    fn corners(&self, id: u32) -> [Vec2; 3] {
        self.triangles[id as usize].map(|i| self.vertices[i as usize])
    }

    fn holds(&self, id: u32, p: Vec2) -> bool {
        let [a, b, c] = self.corners(id);
        contains_point(p, a, b, c)
    }

    #[inline(always)]
    fn weights(&self, id: u32, p: Vec2) -> [f32; 3] {
        let [a, b, c] = self.corners(id);
        barycentric(p, a, b, c)
    }

    /// `None` when `p` is outside every triangle, so such vertices pass through
    /// unchanged. Where triangles overlap `hint` wins, then the first.
    fn locate(&self, bins: Option<&MgTriangleBins>, p: Vec2, hint: u32) -> Option<u32> {
        if (hint as usize) < self.triangles.len() && self.holds(hint, p) {
            return Some(hint);
        }
        self.find(bins, p)
    }

    /// The first triangle that holds `p`.
    fn find(&self, bins: Option<&MgTriangleBins>, p: Vec2) -> Option<u32> {
        match bins {
            Some(bins) => bins.find(self, p),
            None => (0..self.triangles.len() as u32).find(|&id| self.holds(id, p)),
        }
    }

    /// Which of the triangles may hold `p`, and which surely do, as bit masks.
    #[inline(always)]
    fn sift(&self, ids: &[u32; 4], p: Vec2) -> (u32, u32) {
        let slopes = ids.map(|id| &self.slopes[id as usize]);
        let (ax, ay) = columns(slopes.map(|s| &s.corner));
        let (vx, vy) = columns(slopes.map(|s| &s.v));
        let (wx, wy) = columns(slopes.map(|s| &s.w));
        let (x, y) = (p.x - ax, p.y - ay);
        let (v, w) = (x * vx + y * vy, x * wx + y * wy);
        let weights = [1.0 - v - w, v, w];
        (
            all_above(weights, -CLEAR).bitmask(),
            all_above(weights, CLEAR).bitmask(),
        )
    }
}

#[inline(always)]
const fn columns([a, b, c, d]: [&Vec2; 4]) -> (Vec4, Vec4) {
    (Vec4::new(a.x, b.x, c.x, d.x), Vec4::new(a.y, b.y, c.y, d.y))
}

#[inline(always)]
fn corner_columns(vertices: &[Vec2], ids: [&[u32; 3]; 4]) -> [(Vec4, Vec4); 3] {
    [
        columns(ids.map(|t| &vertices[t[0] as usize])),
        columns(ids.map(|t| &vertices[t[1] as usize])),
        columns(ids.map(|t| &vertices[t[2] as usize])),
    ]
}

#[inline(always)]
fn points(x: Vec4, y: Vec4) -> [Vec2; 4] {
    let (x, y) = (x.to_array(), y.to_array());
    std::array::from_fn(|i| Vec2::new(x[i], y[i]))
}

#[inline(always)]
fn all_above([u, v, w]: [Vec4; 3], limit: f32) -> BVec4A {
    let limit = Vec4::splat(limit);
    u.cmpgt(limit) & v.cmpgt(limit) & w.cmpgt(limit)
}

/// [`Affine2::transform_point2`] of four points, to the same bits.
#[inline(always)]
fn transform_columns(m: &Affine2, x: Vec4, y: Vec4) -> (Vec4, Vec4) {
    let (a, b, t) = (m.matrix2.x_axis, m.matrix2.y_axis, m.translation);
    (x * a.x + y * b.x + t.x, x * a.y + y * b.y + t.y)
}

/// Spatial triangle candidates over one mesh group's rest lattice.
///
/// `find` returns exactly what a scan of every triangle does: bins only skip
/// triangles, and [`contains_point`] decides wherever [`Slopes`] are not clear.
#[derive(Debug, Clone)]
pub struct MgTriangleBins {
    /// Lower corner in the lattice's local space, floored.
    bounds_min: Vec2,
    bins_per_unit: Vec2,
    /// Bins along each axis.
    side: u32,
    /// Where each bin's run of `candidates` starts, then where the last one ends.
    starts: Vec<u32>,
    /// Triangles in every bin their padded bounds touch, in index order. Three
    /// more at the end let the last run be read four at a time.
    candidates: Vec<u32>,
    /// A triangle spanning many bins is stored once, in the full scan order.
    spanning: Vec<u32>,
}

const CONTAINMENT_EPSILON: f32 = 1e-5;

impl MgTriangleBins {
    pub(crate) fn build(mesh: &Mesh) -> Option<Self> {
        if mesh.indices.is_empty() || mesh.vertices.is_empty() {
            return None;
        }
        let mut min = Vec2::splat(f32::MAX);
        let mut max = Vec2::splat(f32::MIN);
        for v in &mesh.vertices {
            let p = *v - mesh.origin;
            min = min.min(p);
            max = max.max(p);
        }
        if !min.is_finite() || !max.is_finite() {
            return None;
        }
        let bounds_min = min.floor();
        let extent = (max.ceil() - bounds_min + Vec2::ONE).max(Vec2::ONE);
        if !extent.is_finite() {
            return None;
        }

        let tri_count = triangle_count(&mesh.indices);
        let side = (tri_count as f32).sqrt().clamp(16.0, 128.0) as u32;
        let mut bins = Self {
            bounds_min,
            bins_per_unit: side as f32 / extent,
            side,
            starts: vec![0; (side * side) as usize + 1],
            candidates: Vec::new(),
            spanning: Vec::new(),
        };
        let mut touching = Vec::with_capacity(tri_count as usize);
        for tri in 0..tri_count {
            let Some(ids) = triangle_indices(&mesh.indices, tri, mesh.vertices.len()) else {
                continue;
            };
            let [a, b, c] = ids.map(|i| mesh.vertices[i] - mesh.origin);
            let (lower, upper) = (a.min(b).min(c), a.max(b).max(c));
            // Two weights may lie just below zero at an accepted edge.
            let padding = (upper - lower) * (2.0 * CONTAINMENT_EPSILON)
                + lower.abs().max(upper.abs()) * (4.0 * f32::EPSILON);
            let lo = bins.bin(lower - padding);
            let hi = bins.bin(upper + padding);
            if (hi.0 - lo.0 + 1) * (hi.1 - lo.1 + 1) > 2 * side {
                bins.spanning.push(tri);
            } else {
                touching.push((tri, lo, hi));
            }
        }
        let touched = |&(_, lo, hi): &(u32, (u32, u32), (u32, u32))| {
            (lo.1..=hi.1).flat_map(move |y| (lo.0..=hi.0).map(move |x| (y * side + x) as usize))
        };
        for bin in touching.iter().flat_map(touched) {
            bins.starts[bin] += 1;
        }
        let mut end = 0;
        for start in &mut bins.starts {
            end += *start;
            *start = end;
        }
        // Bound the allocation on highly overlapping input; the caller keeps the
        // exact scan.
        if end > 1_048_576 {
            return None;
        }
        // Filled from the back, each run's end moves down to its start.
        bins.candidates = vec![0; end as usize + 3];
        for triangle in touching.iter().rev() {
            for bin in touched(triangle) {
                bins.starts[bin] -= 1;
                bins.candidates[bins.starts[bin] as usize] = triangle.0;
            }
        }
        Some(bins)
    }

    fn bin(&self, p: Vec2) -> (u32, u32) {
        let scaled = (p - self.bounds_min) * self.bins_per_unit;
        (
            (scaled.x as u32).min(self.side - 1),
            (scaled.y as u32).min(self.side - 1),
        )
    }

    fn find(&self, lattice: &RestLattice, p: Vec2) -> Option<u32> {
        let nearby = self.find_nearby(lattice, p);
        self.spanning
            .iter()
            .copied()
            .take_while(|&id| nearby.is_none_or(|found| id < found))
            .find(|&id| lattice.holds(id, p))
            .or(nearby)
    }

    #[inline(always)]
    fn find_nearby(&self, lattice: &RestLattice, p: Vec2) -> Option<u32> {
        let (x, y) = self.bin(p);
        let bin = (y * self.side + x) as usize;
        let (start, end) = (self.starts[bin] as usize, self.starts[bin + 1] as usize);
        for at in (start..end).step_by(4) {
            let four = self.candidates[at..].first_chunk()?;
            let (mut maybe, surely) = lattice.sift(four, p);
            maybe &= (1 << (end - at).min(4)) - 1;
            while maybe != 0 {
                let i = maybe.trailing_zeros();
                let id = four[i as usize];
                if surely >> i & 1 == 1 || lattice.holds(id, p) {
                    return Some(id);
                }
                maybe &= maybe - 1;
            }
        }
        None
    }
}

#[inline]
fn barycentric(p: Vec2, a: Vec2, b: Vec2, c: Vec2) -> [f32; 3] {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (xx, xy, yy) = (ab.dot(ab), ab.dot(ac), ac.dot(ac));
    let product = xx * yy;
    let det = product - xy * xy;
    // Keep existing keyform interpolation on regular triangles. At small
    // angles the dot products lose the difference between the two edges.
    if det > 0.01 * product && det > 1e-20 {
        let (xp, yp) = (ap.dot(ab), ap.dot(ac));
        let v = (yy * xp - xy * yp) / det;
        let w = (xx * yp - xy * xp) / det;
        return [1.0 - v - w, v, w];
    }
    signed_weights(p, a, b, c)
}

fn triangle_areas(p: Vec2, a: Vec2, b: Vec2, c: Vec2) -> [f64; 3] {
    let a = a.as_dvec2();
    let (ab, ac, ap) = (b.as_dvec2() - a, c.as_dvec2() - a, p.as_dvec2() - a);
    [ab.perp_dot(ac), ap.perp_dot(ac), ab.perp_dot(ap)]
}

#[inline]
fn contains_point(p: Vec2, a: Vec2, b: Vec2, c: Vec2) -> bool {
    let [area, v, w] = triangle_areas(p, a, b, c);
    let edge = area.abs() * f64::from(CONTAINMENT_EPSILON);
    if area >= 1e-10 {
        v >= -edge && w >= -edge && v + w <= area + edge
    } else {
        area <= -1e-10 && v <= edge && w <= edge && v + w >= area - edge
    }
}

fn signed_weights(p: Vec2, a: Vec2, b: Vec2, c: Vec2) -> [f32; 3] {
    let [area, v, w] = triangle_areas(p, a, b, c);
    if area.abs() < 1e-10 {
        return [f32::NAN; 3];
    }
    let (v, w) = (v / area, w / area);
    [(1.0 - v - w) as f32, v as f32, w as f32]
}

#[cfg(test)]
fn inside(w: [f32; 3]) -> bool {
    w.iter().all(|&v| v >= -CONTAINMENT_EPSILON)
}

#[inline]
fn triangle_indices(indices: &MeshIndices, tri: u32, count: usize) -> Option<[usize; 3]> {
    let start = tri as usize * 3;
    let [a, b, c] = match indices {
        MeshIndices::U16(v) => v.get(start..)?.first_chunk::<3>()?.map(usize::from),
        MeshIndices::U32(v) => v.get(start..)?.first_chunk::<3>()?.map(|i| i as usize),
    };
    (a.max(b).max(c) < count).then_some([a, b, c])
}

const fn triangle_count(indices: &MeshIndices) -> u32 {
    (indices.len() / 3) as u32
}

fn descendant_meshed_nodes(tree: &NodeTree, root: NodeIdx, arena: &Arena) -> Vec<NodeIdx> {
    let mut out = Vec::new();
    let mut stack: Vec<NodeIdx> = tree.children(root).collect();
    while let Some(id) = stack.pop() {
        match arena.get(id).map(|n| &n.kind) {
            Some(NodeKind::Part(_)) => {
                out.push(id);
                stack.extend(tree.children(id));
            }
            // A Composite propagates only when `propagate_mesh_group` is set.
            Some(NodeKind::Composite(c)) => {
                if c.propagate_mesh_group {
                    stack.extend(tree.children(id));
                }
            }
            Some(NodeKind::MeshGroup(_)) => {
                out.push(id);
            }
            Some(NodeKind::MotionResponse) => {
                stack.extend(tree.children(id));
            }
            _ => {}
        }
    }
    out
}

fn drawable_mesh_vertices(arena: &Arena, id: NodeIdx) -> Option<&[Vec2]> {
    match arena.get(id).map(|n| &n.kind)? {
        NodeKind::Part(p) => Some(&p.mesh.vertices),
        NodeKind::MeshGroup(mg) => Some(&mg.mesh.vertices),
        _ => None,
    }
}

fn drawable_mesh_origin(arena: &Arena, id: NodeIdx) -> Vec2 {
    match arena.get(id).map(|n| &n.kind) {
        Some(NodeKind::Part(p)) => p.mesh.origin,
        Some(NodeKind::MeshGroup(mg)) => mg.mesh.origin,
        _ => Vec2::ZERO,
    }
}

#[cfg_attr(
    target_arch = "wasm32",
    expect(
        clippy::missing_const_for_fn,
        reason = "glam's SIMD `Mat2::from_cols` on native targets is not const"
    )
)]
pub fn linear_mat2(m: Mat4) -> Mat2 {
    Mat2::from_cols(
        Vec2::new(m.x_axis.x, m.x_axis.y),
        Vec2::new(m.y_axis.x, m.y_axis.y),
    )
}

/// Not `Mat3::from_mat4` + `Affine2::from_mat3`: that round-trip reads the
/// translation from the Z column and drops it.
pub fn affine2_from_mat4(m: Mat4) -> Affine2 {
    Affine2::from_cols(m.x_axis.xy(), m.y_axis.xy(), m.w_axis.xy())
}

/// Pins are found in MG-local space; `transforms` must be the arena's
/// globals computed immediately before baking.
pub fn bake_mesh_group_pins(
    arena: &Arena,
    transforms: &GlobalTransforms,
    mesh_group_id: NodeIdx,
) -> MeshGroupPins {
    let Some(NodeKind::MeshGroup(mg)) = arena.get(mesh_group_id).map(|n| &n.kind) else {
        return MeshGroupPins::default();
    };
    let mut out = MeshGroupPins {
        lattice: Arc::new(RestLattice::new(&mg.mesh)),
        per_child: HashMap::new(),
    };
    if mg.mesh.indices.is_empty() || mg.mesh.vertices.is_empty() {
        return out;
    }

    let mg_global = transforms.get(mesh_group_id);
    let Some(mg_global_inv) = checked_affine_inverse(mg_global) else {
        return out;
    };

    for child_id in descendant_meshed_nodes(&arena.tree, mesh_group_id, arena) {
        let Some(child_verts) = drawable_mesh_vertices(arena, child_id) else {
            continue;
        };
        let child_origin = drawable_mesh_origin(arena, child_id);

        let child_global = transforms.get(child_id);
        let child_to_group = affine2_from_mat4(mg_global_inv * child_global);

        // A closest-edge fallback smears edge deformation and drifts features at
        // extreme poses. GPU draws `v - origin`; lookups use the same space.
        let mut vertices = Vec::with_capacity(child_verts.len());
        for &v in child_verts {
            let p = child_to_group.transform_point2(v - child_origin);
            let hit = out.lattice.locate(mg.bins.as_deref(), p, 0);
            vertices.push(Pin {
                triangle: hit.unwrap_or(0),
                weights: hit.map_or([f32::NAN; 3], |id| out.lattice.weights(id, p)),
            });
        }
        if !vertices.is_empty() {
            out.per_child.insert(
                child_id,
                ChildPins {
                    vertices,
                    child_to_group,
                    observed_vertices: None,
                },
            );
        }
    }

    out
}

/// The first of a `translateChildren` MG's targets at or after `at` and before
/// `end`, the MG's subtree end, with the index its walk resumes from. Targets
/// are the mesh-less descendants reached through parts, responses and
/// propagating composites. Nested MGs are excluded: they already receive
/// vertex deformation, and a shift would double it.
fn next_translate_target(
    arena: &Arena,
    mut at: NodeIdx,
    end: NodeIdx,
) -> Option<(NodeIdx, NodeIdx)> {
    while at.0 < end.0 {
        let kind = arena.get(at).map(|n| &n.kind);
        let descends = match kind {
            Some(NodeKind::Part(_) | NodeKind::MotionResponse) => true,
            Some(NodeKind::Composite(c)) => c.propagate_mesh_group,
            _ => false,
        };
        if descends {
            at = NodeIdx(at.0 + 1);
            continue;
        }
        let past = arena.tree.subtree_end(at);
        if !matches!(kind, Some(NodeKind::Composite(_) | NodeKind::MeshGroup(_))) {
            return Some((at, past));
        }
        at = past;
    }
    None
}

impl Arena {
    /// Valid only when a fold changed inputs unrelated to the group pass.
    pub(super) fn restore_mesh_group_deforms(
        &mut self,
        transforms: &mut GlobalTransforms,
        root: Mat4,
    ) {
        for i in 0..self.mg_written_sources.len() {
            let (child, group) = self.mg_written_sources[i];
            let Some(node) = self.get_mut(child) else {
                continue;
            };
            let stack = match &mut node.kind {
                NodeKind::Part(p) => &mut p.deform_stack,
                NodeKind::MeshGroup(g) => &mut g.deform_stack,
                _ => continue,
            };
            stack.reactivate(DeformSource::Node(group));
        }
        for i in 0..self.mg_shifts.len() {
            let (id, shift) = self.mg_shifts[i];
            if let Some(node) = self.get_mut(id) {
                node.transform.translation.x += shift.x;
                node.transform.translation.y += shift.y;
            }
            self.mark_transform_dirty(id);
            self.recompute_subtree_transforms(transforms, id, root);
        }
    }

    pub(super) fn retain_geometry(
        &mut self,
        needed: &std::collections::HashSet<NodeIdx>,
        points: &[(NodeIdx, Option<u32>)],
    ) {
        let mut vertices: HashMap<NodeIdx, Vec<usize>> = HashMap::new();
        for &(part, vertex) in points {
            if let Some(v) = vertex {
                vertices.entry(part).or_default().push(v as usize);
            }
        }
        for weld in self.welds.iter() {
            for pair in &weld.pairs {
                vertices
                    .entry(weld.a)
                    .or_default()
                    .push(pair.a_vert as usize);
                vertices
                    .entry(weld.b)
                    .or_default()
                    .push(pair.b_vert as usize);
            }
        }
        for indices in vertices.values_mut() {
            indices.sort_unstable();
            indices.dedup();
        }
        // Keep transform slots stable; unobserved branches release their meshes.
        for (slot, node) in self.nodes.iter_mut().enumerate() {
            if !needed.contains(&NodeIdx(slot as u32)) {
                node.kind = NodeKind::Group;
            }
        }
        self.active.retain(|n| needed.contains(n));
        self.deform_node_ids.retain(|n| needed.contains(n));
        self.mesh_group_node_ids.retain(|n| needed.contains(n));
        let groups: std::collections::HashSet<_> =
            self.mesh_group_node_ids.iter().copied().collect();
        for i in 0..self.mesh_group_node_ids.len() {
            let id = self.mesh_group_node_ids[i];
            if let Some(NodeKind::MeshGroup(group)) = self.get_mut(id).map(|n| &mut n.kind) {
                Arc::make_mut(&mut group.pins)
                    .per_child
                    .retain(|child, pins| {
                        pins.observed_vertices =
                            vertices.get(child).map(|v| v.clone().into_boxed_slice());
                        pins.observed_vertices.is_some() || groups.contains(child)
                    });
            }
        }
    }
}

/// Children are sampled at their current position (`base + cur_deform`,
/// excluding this MG's prior source), not the base: sampling at the base
/// double-pulls against the child's own Param deltas at extreme values.
pub fn propagate_mesh_group_deforms(
    arena: &mut Arena,
    transforms: &mut GlobalTransforms,
    root: Mat4,
) {
    let _span = tracing::trace_span!("propagate_mesh_group_deforms").entered();
    arena.mg_written_sources.clear();
    arena.mg_shifts.clear();

    let mut scratch = std::mem::take(&mut arena.mg_propagate_scratch);
    let mut cur_deform_scratch = std::mem::take(&mut arena.mg_cur_deform_scratch);
    let mut deformed_mg_vertices = std::mem::take(&mut arena.mg_deformed_vertices_scratch);
    let mut missed = std::mem::take(&mut arena.mg_missed_scratch);

    // Ancestor-first, so an outer MG pushes into a nested MG's stack before
    // the inner combines.
    for i in 0..arena.mesh_group_node_ids.len() {
        let mg_id = arena.mesh_group_node_ids[i];
        let Some(NodeKind::MeshGroup(mg)) = arena.get_mut(mg_id).map(|n| &mut n.kind) else {
            continue;
        };
        mg.deform_stack.combine();
        let generation = mg.deform_stack.generation();
        let (pins, bins) = (Arc::clone(&mg.pins), mg.bins.clone());

        // Propagation still runs at zero MG deform: a child may have its own.
        let mg_combined = mg.deform_stack.combined();
        let mg_zero = mg_combined.iter().all(|v| *v == Vec2::ZERO);
        let mg_rest = &pins.lattice.vertices;
        deformed_mg_vertices.clear();
        if mg_combined.len() == mg_rest.len() {
            deformed_mg_vertices.extend(mg_rest.iter().zip(mg_combined).map(|(v, d)| *v + *d));
        } else {
            deformed_mg_vertices.extend_from_slice(mg_rest);
        }

        // Shift before pushing, so targets move by own Params plus every outer push.
        if mg.translate_children {
            shift_translate_children(arena, mg_id, transforms, root);
        }

        // Per frame: params that drive transforms make load-time
        // `child_to_mg_2d` stale.
        let mg_global = transforms.get(mg_id);
        let Some(mg_global_inv) = checked_affine_inverse(mg_global) else {
            continue;
        };

        let warp = GroupWarp {
            lattice: &pins.lattice,
            bins: bins.as_deref(),
            deformed: &deformed_mg_vertices,
            zero: mg_zero,
        };

        for (&child_id, child_pins) in &pins.per_child {
            let child_global = transforms.get(child_id);
            let Some(child_global_inv) = checked_affine_inverse(child_global) else {
                continue;
            };
            let child_to_mg_4 = mg_global_inv * child_global;
            let mg_to_child_4 = child_global_inv * mg_global;
            let sample = GroupSample {
                parent: mg_id,
                generation,
                to_group: affine2_from_mat4(child_to_mg_4),
                to_child: affine2_from_mat4(mg_to_child_4),
                observed_only: child_pins.observed_vertices.is_some(),
            };
            if propagate_to_child(
                arena,
                sample,
                child_id,
                child_pins,
                &warp,
                &mut scratch,
                &mut cur_deform_scratch,
                &mut missed,
            ) {
                arena.mg_written_sources.push((child_id, mg_id));
            }
        }
    }

    arena.mg_propagate_scratch = scratch;
    arena.mg_cur_deform_scratch = cur_deform_scratch;
    arena.mg_deformed_vertices_scratch = deformed_mg_vertices;
    arena.mg_missed_scratch = missed;
}

/// Shift one MG's `translate_children` targets, then recompute the globals
/// under each.
///
///   centerMatrix = MG.global.inverse * parent.global
///   cVertex      = centerMatrix * `local_translation`
///   newPos       = (in-lattice) `deformed_triangle_warp(cVertex)`
///   delta        = (parent.global.inv * MG.global)_linear * (newPos - cVertex)
///   transform.translation += delta
///
/// One MG's targets are disjoint subtrees, so a shift never moves an earlier
/// target's parent.
fn shift_translate_children(
    arena: &mut Arena,
    mg_id: NodeIdx,
    transforms: &mut GlobalTransforms,
    root: Mat4,
) {
    let _span = tracing::trace_span!("shift_translate_children").entered();

    let end = arena.tree.subtree_end(mg_id);
    let mut at = NodeIdx(mg_id.0 + 1);
    if next_translate_target(arena, at, end).is_none() {
        return;
    }

    let mg_global = transforms.get(mg_id);
    let Some(mg_global_inv) = checked_affine_inverse(mg_global) else {
        return;
    };

    while let Some((target_id, resume)) = next_translate_target(arena, at, end) {
        at = resume;
        let delta_parent = translate_children_delta(
            arena,
            mg_id,
            mg_global,
            mg_global_inv,
            transforms,
            target_id,
        );

        if delta_parent == Vec2::ZERO {
            continue;
        }

        if let Some(node) = arena.get_mut(target_id) {
            node.transform.translation.x += delta_parent.x;
            node.transform.translation.y += delta_parent.y;
        }
        arena.mg_shifts.push((target_id, delta_parent));
        arena.mark_transform_dirty(target_id);
        arena.recompute_subtree_transforms(transforms, target_id, root);
    }
}

/// In the target's parent space; `Vec2::ZERO` whenever the shift does not
/// apply.
fn translate_children_delta(
    arena: &Arena,
    mg_id: NodeIdx,
    mg_global: Mat4,
    mg_global_inv: Mat4,
    transforms: &GlobalTransforms,
    target_id: NodeIdx,
) -> Vec2 {
    let Some(parent_id) = arena.tree.get_parent(target_id) else {
        return Vec2::ZERO;
    };
    let parent_global = transforms.get(parent_id);

    // transform.translation already includes this frame's param shift.
    let Some(node) = arena.get(target_id) else {
        return Vec2::ZERO;
    };
    let cur_local = Vec2::new(node.transform.translation.x, node.transform.translation.y);
    let world_cur = parent_global * Vec4::new(cur_local.x, cur_local.y, 0.0, 1.0);
    let cvertex_full = mg_global_inv * world_cur;
    let cvertex_proj = Vec2::new(cvertex_full.x, cvertex_full.y);

    let Some(delta_mg) = warp_at(arena, mg_id, cvertex_proj) else {
        return Vec2::ZERO;
    };

    // Linear part only: this maps a displacement, not a point.
    let Some(parent_global_inv) = checked_affine_inverse(parent_global) else {
        return Vec2::ZERO;
    };
    let mg_to_parent = parent_global_inv * mg_global;
    linear_mat2(mg_to_parent) * delta_mg
}

/// `None` outside the lattice, where the warp is the identity.
fn warp_at(arena: &Arena, mg_id: NodeIdx, p: Vec2) -> Option<Vec2> {
    let Some(NodeKind::MeshGroup(mg)) = arena.get(mg_id).map(|n| &n.kind) else {
        return None;
    };
    let lattice = &mg.pins.lattice;
    let id = lattice.locate(mg.bins.as_deref(), p, 0)?;
    let w = lattice.weights(id, p);
    if w[0].is_nan() {
        return None;
    }
    let combined = mg.deform_stack.combined();
    let [a, b, c] = lattice.triangles[id as usize].map(|i| combined.get(i as usize).copied());
    Some(a? * w[0] + b? * w[1] + c? * w[2])
}

/// One mesh group's warp in this fold.
struct GroupWarp<'a> {
    lattice: &'a RestLattice,
    bins: Option<&'a MgTriangleBins>,
    /// The lattice's vertices with the group's deform on them.
    deformed: &'a [Vec2],
    /// The group's deform is zero.
    zero: bool,
}

/// Whether the child now holds the group's offsets.
#[expect(
    clippy::too_many_arguments,
    reason = "the inputs are independent, with no type that groups them"
)]
fn propagate_to_child(
    arena: &mut Arena,
    sample: GroupSample,
    child_id: NodeIdx,
    pins: &ChildPins,
    group: &GroupWarp<'_>,
    scratch: &mut Vec<Vec2>,
    cur_deform_scratch: &mut Vec<Vec2>,
    missed: &mut Vec<u32>,
) -> bool {
    let (mesh, stack) = match arena.get_mut(child_id).map(|n| &mut n.kind) {
        Some(NodeKind::Part(p)) => (&p.mesh, &mut p.deform_stack),
        Some(NodeKind::MeshGroup(mg)) => (&mg.mesh, &mut mg.deform_stack),
        _ => return false,
    };
    if stack.reuse_group(sample) {
        return true;
    }
    let n = mesh.vertices.len();
    if stack.vert_count() != n || pins.vertices.len() != n {
        return false;
    }
    let current = stack.active_offsets(cur_deform_scratch);
    if group.zero && current.is_none_or(|offsets| offsets.iter().all(|d| *d == Vec2::ZERO)) {
        return false;
    }
    let rest = current.is_none() && pins.child_to_group == sample.to_group;
    let deltas = match current {
        Some(deltas) => deltas,
        None if rest => &[],
        None => {
            cur_deform_scratch.clear();
            cur_deform_scratch.resize(n, Vec2::ZERO);
            cur_deform_scratch
        }
    };

    let warp = ChildWarp {
        lattice: group.lattice,
        bins: group.bins,
        deformed: group.deformed,
        origin: mesh.origin,
        to_group: sample.to_group,
        to_child: sample.to_child,
        vertices: &mesh.vertices[..n],
        pins: &pins.vertices[..n],
        deltas,
    };
    scratch.clear();
    scratch.resize(n, Vec2::ZERO);
    if let Some(observed) = &pins.observed_vertices {
        for &i in observed {
            if let Some(out) = scratch.get_mut(i) {
                *out = if rest {
                    warp.resting(i)
                } else {
                    warp.moving(i)
                };
            }
        }
    } else if rest {
        warp.all_resting(scratch);
    } else {
        warp.all_moving(scratch, missed);
    }
    stack.write_group(sample, scratch)
}

/// Where one group's warp takes one child's vertices, as offsets.
#[derive(Clone, Copy)]
struct ChildWarp<'a> {
    lattice: &'a RestLattice,
    bins: Option<&'a MgTriangleBins>,
    deformed: &'a [Vec2],
    origin: Vec2,
    to_group: Affine2,
    to_child: Affine2,
    vertices: &'a [Vec2],
    pins: &'a [Pin],
    /// Where the vertices already moved to. Empty at rest.
    deltas: &'a [Vec2],
}

impl ChildWarp<'_> {
    /// The offset of a vertex that lies where it was pinned.
    fn resting(&self, i: usize) -> Vec2 {
        let pin = &self.pins[i];
        self.offset(i, Vec2::ZERO, pin.triangle, pin.weights)
    }

    /// The offset of a vertex that may have left its pin's triangle.
    fn moving(&self, i: usize) -> Vec2 {
        let p = self.position(i);
        let hit = self.lattice.locate(self.bins, p, self.pins[i].triangle);
        self.offset_in(i, p, hit)
    }

    #[inline(always)]
    fn position(&self, i: usize) -> Vec2 {
        self.to_group
            .transform_point2(self.vertices[i] - self.origin + self.deltas[i])
    }

    #[inline(always)]
    fn offset_in(&self, i: usize, p: Vec2, triangle: Option<u32>) -> Vec2 {
        triangle.map_or(Vec2::ZERO, |id| {
            self.offset(i, self.deltas[i], id, self.lattice.weights(id, p))
        })
    }

    #[inline(always)]
    fn offset(&self, i: usize, delta: Vec2, triangle: u32, w: [f32; 3]) -> Vec2 {
        if w[0].is_nan() {
            return Vec2::ZERO;
        }
        let ids = self.lattice.triangles[triangle as usize];
        let [a, b, c] = ids.map(|i| self.deformed[i as usize]);
        let p = a * w[0] + b * w[1] + c * w[2];
        self.to_child.transform_point2(p) - (self.vertices[i] - self.origin) - delta
    }

    /// [`Self::resting`] for every vertex, to the same bits.
    fn all_resting(&self, out: &mut [Vec2]) {
        let whole = out.len() / 4 * 4;
        for (i, out) in out.iter_mut().enumerate().skip(whole) {
            *out = self.resting(i);
        }
        let vertices = self.vertices.as_chunks::<4>().0;
        let pins = self.pins.as_chunks::<4>().0;
        let fours = vertices.iter().zip(pins);
        for ((vertices, pins), out) in fours.zip(out.as_chunks_mut::<4>().0) {
            let (x, y) = columns(vertices.each_ref());
            let (x, y) = (x - self.origin.x, y - self.origin.y);
            let weights = [0, 1, 2].map(|k| Vec4::from_array(pins.map(|pin| pin.weights[k])));
            let (px, py) = self.warped(self.pinned(pins), weights);
            let covered = weights[0].cmpeq(weights[0]);
            *out = points(
                Vec4::select(covered, px - x, Vec4::ZERO),
                Vec4::select(covered, py - y, Vec4::ZERO),
            );
        }
    }

    /// [`Self::moving`] for every vertex, to the same bits.
    fn all_moving(&self, out: &mut [Vec2], missed: &mut Vec<u32>) {
        let whole = out.len() / 4 * 4;
        for (i, out) in out.iter_mut().enumerate().skip(whole) {
            *out = self.moving(i);
        }
        // The vertices that left their pin's triangle. About a third do, in no
        // order a branch predictor could learn, so listing them takes no branch.
        missed.resize(out.len(), 0);
        let mut misses = 0;
        let vertices = self.vertices.as_chunks::<4>().0;
        let pins = self.pins.as_chunks::<4>().0;
        let deltas = self.deltas.as_chunks::<4>().0;
        let fours = vertices.iter().zip(pins).zip(deltas);
        let outs = out.as_chunks_mut::<4>().0;
        for (first, (((vertices, pins), deltas), out)) in (0..).step_by(4).zip(fours.zip(outs)) {
            let (x, y) = columns(vertices.each_ref());
            let (x, y) = (x - self.origin.x, y - self.origin.y);
            let (dx, dy) = columns(deltas.each_ref());
            let (px, py) = transform_columns(&self.to_group, x + dx, y + dy);
            let ids = self.pinned(pins);
            let (weights, inside, outside) = self.weights(ids, px, py);
            let (px, py) = self.warped(ids, weights);
            *out = points(px - x - dx, py - y - dy);
            for k in 0..4 {
                missed[misses] = (first + k) as u32;
                misses += (outside >> k & 1) as usize;
            }
            let unsure = !(inside | outside) & 15;
            if unsure != 0 {
                for (k, out) in out.iter_mut().enumerate() {
                    if unsure >> k & 1 == 1 {
                        *out = self.moving(first + k);
                    }
                }
            }
        }
        for &i in &missed[..misses] {
            let i = i as usize;
            let p = self.position(i);
            out[i] = self.offset_in(i, p, self.lattice.find(self.bins, p));
        }
    }

    #[inline(always)]
    fn pinned(&self, pins: &[Pin; 4]) -> [&[u32; 3]; 4] {
        pins.each_ref()
            .map(|pin| &self.lattice.triangles[pin.triangle as usize])
    }

    /// [`barycentric`] of four points in a triangle each, with bit masks of the
    /// points surely inside theirs and surely outside. The other weights are
    /// not good enough to use.
    #[inline(always)]
    fn weights(&self, ids: [&[u32; 3]; 4], px: Vec4, py: Vec4) -> ([Vec4; 3], u32, u32) {
        let [(ax, ay), (bx, by), (cx, cy)] = corner_columns(&self.lattice.vertices, ids);
        let (abx, aby, acx, acy) = (bx - ax, by - ay, cx - ax, cy - ay);
        let (apx, apy) = (px - ax, py - ay);
        let xx = abx * abx + aby * aby;
        let xy = abx * acx + aby * acy;
        let yy = acx * acx + acy * acy;
        let product = xx * yy;
        let det = product - xy * xy;
        let (xp, yp) = (apx * abx + apy * aby, apx * acx + apy * acy);
        let v = (yy * xp - xy * yp) / det;
        let w = (xx * yp - xy * xp) / det;
        let weights = [1.0 - v - w, v, w];
        // The error grows with the ratio of the edges over the squared sine
        // between them. These limits keep it under a fifth of `CLEAR`.
        let precise = det.cmpgt(0.1 * product)
            & det.cmpgt(Vec4::splat(1e-18))
            & xx.cmplt(100.0 * yy)
            & yy.cmplt(100.0 * xx);
        let inside = precise & all_above(weights, CLEAR);
        let outside = precise & !all_above(weights, -CLEAR);
        (weights, inside.bitmask(), outside.bitmask())
    }

    /// Where the group takes points with these weights, in the child's space.
    #[inline(always)]
    fn warped(&self, ids: [&[u32; 3]; 4], [u, v, w]: [Vec4; 3]) -> (Vec4, Vec4) {
        let [(ax, ay), (bx, by), (cx, cy)] = corner_columns(self.deformed, ids);
        let (x, y) = (ax * u + bx * v + cx * w, ay * u + by * v + cy * w);
        transform_columns(&self.to_child, x, y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lookup by definition: the hint, then every triangle in order.
    fn strict_scan(mesh: &Mesh, p: Vec2, hint: u32) -> Option<u32> {
        std::iter::once(hint)
            .chain(0..triangle_count(&mesh.indices))
            .find(|&id| {
                triangle_indices(&mesh.indices, id, mesh.vertices.len()).is_some_and(|ids| {
                    let [a, b, c] = ids.map(|i| mesh.vertices[i] - mesh.origin);
                    contains_point(p, a, b, c)
                })
            })
    }

    #[test]
    fn a_response_chain_passes_group_deformation_through_to_its_art() {
        use crate::components::Node;
        let mut arena = Arena::new();
        let group = arena.insert_child(
            arena.root(),
            Node {
                kind: NodeKind::MeshGroup(Box::default()),
                ..Node::default()
            },
        );
        let row = arena.insert_child(
            group,
            Node {
                kind: NodeKind::MotionResponse,
                ..Node::default()
            },
        );
        let tip = arena.insert_child(
            row,
            Node {
                kind: NodeKind::MotionResponse,
                ..Node::default()
            },
        );
        let art = arena.insert_child(
            tip,
            Node {
                kind: NodeKind::Part(Box::default()),
                ..Node::default()
            },
        );
        assert_eq!(descendant_meshed_nodes(&arena.tree, group, &arena), [art]);
        assert!(translate_targets(&arena, group).is_empty());
    }

    fn translate_targets(arena: &Arena, mg_id: NodeIdx) -> Vec<NodeIdx> {
        let end = arena.tree.subtree_end(mg_id);
        let mut at = NodeIdx(mg_id.0 + 1);
        let mut out = Vec::new();
        while let Some((target, resume)) = next_translate_target(arena, at, end) {
            out.push(target);
            at = resume;
        }
        out
    }

    #[test]
    fn translate_targets_are_the_first_mesh_less_nodes_down_each_branch() {
        use crate::components::{CompositeData, Node};
        let node = |kind| Node {
            kind,
            ..Node::default()
        };
        let mut arena = Arena::new();
        let mg = arena.insert_child(arena.root(), node(NodeKind::MeshGroup(Box::default())));
        let part = arena.insert_child(mg, node(NodeKind::Part(Box::default())));
        let under_part = arena.insert_child(part, node(NodeKind::Group));
        arena.insert_child(under_part, node(NodeKind::Group));
        let closed = arena.insert_child(
            mg,
            node(NodeKind::Composite(Box::new(CompositeData {
                propagate_mesh_group: false,
                ..Default::default()
            }))),
        );
        arena.insert_child(closed, node(NodeKind::Group));
        let nested = arena.insert_child(mg, node(NodeKind::MeshGroup(Box::default())));
        arena.insert_child(nested, node(NodeKind::Group));
        let open = arena.insert_child(
            mg,
            node(NodeKind::Composite(Box::new(CompositeData {
                propagate_mesh_group: true,
                ..Default::default()
            }))),
        );
        let under_open = arena.insert_child(open, node(NodeKind::Group));
        let direct = arena.insert_child(mg, node(NodeKind::Group));
        arena.insert_child(arena.root(), node(NodeKind::Group));

        assert_eq!(
            translate_targets(&arena, mg),
            [under_part, under_open, direct]
        );
    }

    #[test]
    fn non_propagating_composite_halts_mesh_group_descent() {
        use crate::components::{CompositeData, Node};

        let mut arena = Arena::new();
        let root = arena.root();
        let mg_id = arena.insert_child(
            root,
            Node {
                kind: NodeKind::MeshGroup(Box::default()),
                ..Default::default()
            },
        );

        let mut with_composite = |propagate: bool| {
            let comp_id = arena.insert_child(
                mg_id,
                Node {
                    kind: NodeKind::Composite(Box::new(CompositeData {
                        propagate_mesh_group: propagate,
                        ..Default::default()
                    })),
                    ..Default::default()
                },
            );
            arena.insert_child(
                comp_id,
                Node {
                    kind: NodeKind::Part(Box::default()),
                    ..Default::default()
                },
            )
        };
        let opted_out_part = with_composite(false);
        let normal_part = with_composite(true);

        let reached = descendant_meshed_nodes(&arena.tree, mg_id, &arena);
        assert!(
            reached.contains(&normal_part),
            "a propagating Composite must not stop the walk"
        );
        assert!(
            !reached.contains(&opted_out_part),
            "propagate_mesh_group=false must halt descent"
        );
    }

    #[test]
    fn barycentric_inside_triangle_sums_to_one() {
        let a = Vec2::new(0.0, 0.0);
        let b = Vec2::new(10.0, 0.0);
        let c = Vec2::new(0.0, 10.0);
        let p = Vec2::new(2.0, 3.0);
        let w = barycentric(p, a, b, c);
        assert!((w[0] + w[1] + w[2] - 1.0).abs() < 1e-5);
        assert!(inside(w));
        let recon = a * w[0] + b * w[1] + c * w[2];
        assert!((recon - p).length() < 1e-4);
    }

    #[test]
    fn barycentric_outside_has_negative_weight() {
        let a = Vec2::new(0.0, 0.0);
        let b = Vec2::new(10.0, 0.0);
        let c = Vec2::new(0.0, 10.0);
        let p = Vec2::new(-1.0, -1.0);
        let w = barycentric(p, a, b, c);
        assert!(!inside(w));
    }

    #[test]
    fn bins_match_strict_scan_on_quad() {
        let mesh = Mesh::new(
            vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(10.0, 0.0),
                Vec2::new(10.0, 10.0),
                Vec2::new(0.0, 10.0),
            ],
            vec![Vec2::ZERO; 4],
            MeshIndices::U16(vec![0, 1, 2, 0, 2, 3]),
            Vec2::ZERO,
        );
        let bins = MgTriangleBins::build(&mesh).expect("bins");
        let lattice = RestLattice::new(&mesh);
        for p in [
            Vec2::new(8.0, 1.0),
            Vec2::new(1.0, 8.0),
            // On the shared diagonal, where the hint decides.
            Vec2::new(5.0, 5.0),
            Vec2::new(-5.0, -5.0),
            Vec2::new(100.0, 100.0),
        ] {
            for hint in [0, 1, 7] {
                assert_eq!(
                    lattice.locate(Some(&bins), p, hint),
                    strict_scan(&mesh, p, hint),
                    "point {p:?}, hint {hint}"
                );
            }
        }
        assert_eq!(
            lattice.locate(Some(&bins), Vec2::new(100.0, 100.0), 0),
            None
        );
    }

    #[test]
    fn bins_cover_a_lattice_of_any_extent() {
        let side = 2.0e6;
        let mesh = Mesh::new(
            vec![
                Vec2::ZERO,
                Vec2::new(side, 0.0),
                Vec2::splat(side),
                Vec2::new(0.0, side),
            ],
            vec![],
            MeshIndices::U16(vec![0, 1, 2, 0, 2, 3]),
            Vec2::ZERO,
        );
        let bins = MgTriangleBins::build(&mesh).expect("bins for a huge lattice");
        let lattice = RestLattice::new(&mesh);
        for p in [
            Vec2::new(side * 0.75, side * 0.25),
            Vec2::new(side * 0.25, side * 0.75),
            Vec2::splat(-1.0),
        ] {
            assert_eq!(
                lattice.locate(Some(&bins), p, 0),
                strict_scan(&mesh, p, 0),
                "point {p:?}"
            );
        }
    }

    #[test]
    fn slivers_cost_one_entry_each_whatever_they_span() {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for i in 0..2000u16 {
            let o = f32::from(i) * 0.001;
            let base = vertices.len() as u16;
            vertices.extend([
                Vec2::new(0.0, o),
                Vec2::new(4000.0, 4000.0 - o),
                Vec2::new(4000.0, 3999.999 - o),
            ]);
            indices.extend([base, base + 1, base + 2]);
        }
        let mesh = Mesh::new(vertices, vec![], MeshIndices::U16(indices), Vec2::ZERO);
        let bins = MgTriangleBins::build(&mesh).expect("bins");
        let lattice = RestLattice::new(&mesh);
        let listed = bins.candidates.len() + bins.spanning.len();
        assert!(
            listed <= 2000 * bins.side as usize * 2,
            "{listed} entries for 2000 slivers"
        );
        let p = Vec2::new(2000.0, 2000.0);
        assert_eq!(lattice.locate(Some(&bins), p, 0), strict_scan(&mesh, p, 0),);
    }

    #[test]
    fn spatial_candidates_preserve_strict_lookup_at_fractional_edges() {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for y in 0..16 {
            for x in 0..16 {
                let base = vertices.len() as u16;
                let p = Vec2::new(x as f32 * 2.0 + 0.2, y as f32 * 2.0 + 0.2);
                vertices.extend([p, p + Vec2::new(0.6, 0.0), p + Vec2::new(0.0, 0.6)]);
                indices.extend([base, base + 1, base + 2]);
            }
        }
        let mesh = Mesh::new(vertices, vec![], MeshIndices::U16(indices), Vec2::ZERO);
        let bins = MgTriangleBins::build(&mesh).unwrap();
        let lattice = RestLattice::new(&mesh);
        for triangle in mesh.vertices.as_chunks::<3>().0 {
            for offset in [
                Vec2::ZERO,
                Vec2::splat(0.1),
                Vec2::splat(0.5),
                Vec2::new(-0.000003, 0.1),
                Vec2::new(0.6, 0.0),
                Vec2::splat(-0.01),
            ] {
                let p = triangle[0] + offset;
                for hint in [0, 17, 255] {
                    assert_eq!(
                        lattice.locate(Some(&bins), p, hint),
                        strict_scan(&mesh, p, hint),
                        "point {p:?}, hint {hint}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_distant_thin_triangle_cannot_claim_a_point_in_the_next_triangle() {
        let mesh = Mesh::new(
            vec![
                Vec2::ZERO,
                Vec2::X,
                Vec2::Y,
                Vec2::new(6.1465526, 3.4940288),
                Vec2::new(25.191957, 15.446337),
                Vec2::new(21.09729, 12.879735),
                Vec2::new(37.3, 23.04),
                Vec2::new(37.4, 23.04),
                Vec2::new(37.3, 23.14),
                Vec2::splat(50.0),
            ],
            vec![],
            MeshIndices::U16(vec![0, 1, 2, 3, 4, 5, 6, 7, 8]),
            Vec2::ZERO,
        );
        let bins = MgTriangleBins::build(&mesh).unwrap();
        let lattice = RestLattice::new(&mesh);
        let p = Vec2::new(37.332767, 23.065533);
        let scan = strict_scan(&mesh, p, 0);
        assert_eq!(scan, Some(2));
        assert_eq!(lattice.locate(Some(&bins), p, 0), scan);
        assert_eq!(lattice.locate(Some(&bins), p, 2), Some(2));
    }

    #[test]
    fn spatial_candidates_match_scan_across_scales_and_shapes() {
        let mut seed = 0x31579u32;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32
        };
        for scale in [0.001, 1.0, 64.0] {
            let mut vertices = Vec::new();
            let mut indices = Vec::new();
            for i in 0..128 {
                let a = Vec2::new(random() - 0.5, random() - 0.5) * 16.0 * scale;
                let edge = Vec2::new(random() - 0.5, random() - 0.5) * 8.0 * scale;
                let c = if i % 2 == 0 {
                    a + edge * random() + edge.perp() * 10f32.powf(-6.0 * random())
                } else {
                    a + Vec2::new(random() - 0.5, random() - 0.5) * 8.0 * scale
                };
                let base = vertices.len() as u16;
                vertices.extend([a, a + edge, c]);
                indices.extend([base, base + 1, base + 2]);
            }
            let origin = Vec2::new(3.25, -7.5) * scale;
            let mesh = Mesh::new(vertices, vec![], MeshIndices::U16(indices), origin);
            let bins = MgTriangleBins::build(&mesh).unwrap();
            let lattice = RestLattice::new(&mesh);
            for triangle in lattice.vertices.as_chunks::<3>().0 {
                let [a, b, c] = *triangle;
                for _ in 0..24 {
                    let p = a + (b - a) * (random() * 3.0 - 1.0) + (c - a) * (random() * 3.0 - 1.0);
                    for hint in [0, 63, 127] {
                        assert_eq!(
                            lattice.locate(Some(&bins), p, hint),
                            strict_scan(&mesh, p, hint),
                            "scale={scale}, point={p:?}, hint={hint}, triangle={triangle:?}",
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn propagation_gives_the_bits_of_the_plain_formula() {
        use crate::components::{MeshGroupData, Node, PartData};
        use crate::deform::DeformStack;
        // Odd, so the last vertices do not fill a group of four.
        const POINTS: usize = 403;
        let mut seed = 0x5bd1_e995_u32;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32
        };
        for (scale, case) in [0.01, 1.0, 300.0]
            .into_iter()
            .flat_map(|scale| (0..16).map(move |case| (scale, case)))
        {
            let [use_bins, deformed, moved, observed] =
                [0, 1, 2, 3].map(|bit| case >> bit & 1 == 1);
            let mut spread = |size: f32| Vec2::new(random() - 0.5, random() - 0.5) * size * scale;
            // Overlapping triangles, every other one thin.
            let mut vertices = Vec::new();
            for i in 0..120 {
                let (a, edge) = (spread(16.0), spread(8.0));
                let c = if i % 2 == 0 {
                    edge * 0.4 + edge.perp() * 10f32.powf(-0.05 * i as f32)
                } else {
                    spread(8.0)
                };
                vertices.extend([a, a + edge, a + c]);
            }
            let warp: Vec<_> = vertices.iter().map(|_| spread(4.0)).collect();
            let deltas: Vec<_> = (0..POINTS)
                .map(|i| spread([0.01, 1.0, 8.0][i % 3]))
                .collect();
            let points: Vec<_> = (0..POINTS)
                .map(|_| {
                    let corner = (random() * 120.0) as usize % 120 * 3;
                    let [a, b, c] = [0, 1, 2].map(|k| vertices[corner + k]);
                    // Inside, on an edge or a corner, just off one, and outside.
                    let [v, w] = [0, 1].map(|_| match (random() * 5.0) as u32 {
                        0 => 0.0,
                        1 => (random() - 0.5) * 4e-5,
                        2 => (random() - 0.5) * 4e-3,
                        _ => random() * 1.2 - 0.1,
                    });
                    a + (b - a) * v + (c - a) * w
                })
                .collect();
            let indices = (0..vertices.len() as u16).collect();
            let mesh = Mesh::new(
                vertices,
                vec![],
                MeshIndices::U16(indices),
                Vec2::new(3.25, -7.5) * scale,
            );
            let origin = Vec2::new(-1.5, 0.75) * scale;

            let mut arena = Arena::new();
            let group_id = arena.insert_child(
                arena.root(),
                Node {
                    kind: NodeKind::MeshGroup(Box::new(MeshGroupData {
                        bins: MgTriangleBins::build(&mesh)
                            .filter(|_| use_bins)
                            .map(Into::into),
                        deform_stack: DeformStack::new(mesh.vertices.len()),
                        mesh: mesh.clone().into(),
                        ..Default::default()
                    })),
                    ..Default::default()
                },
            );
            let part_id = arena.insert_child(
                group_id,
                Node {
                    kind: NodeKind::Part(Box::new(PartData {
                        mesh: Mesh::new(points.clone(), vec![], MeshIndices::U16(vec![]), origin)
                            .into(),
                        deform_stack: DeformStack::new(POINTS),
                        ..Default::default()
                    })),
                    ..Default::default()
                },
            );
            let to_part = |transforms: &GlobalTransforms| {
                let (group, part) = (transforms.get(group_id), transforms.get(part_id));
                (
                    affine2_from_mat4(checked_affine_inverse(group).unwrap() * part),
                    affine2_from_mat4(checked_affine_inverse(part).unwrap() * group),
                )
            };
            let mut transforms = GlobalTransforms::new();
            arena.compute_transforms(&mut transforms);
            let (baked, _) = to_part(&transforms);
            let mut pins = bake_mesh_group_pins(&arena, &transforms, group_id);
            let subset: Vec<_> = (0..POINTS).filter(|i| i % 3 != 1).collect();
            if observed {
                pins.per_child.get_mut(&part_id).unwrap().observed_vertices =
                    Some(subset.clone().into());
            }
            let NodeKind::MeshGroup(group) = &mut arena.get_mut(group_id).unwrap().kind else {
                panic!()
            };
            group.pins = pins.into();
            group
                .deform_stack
                .set(DeformSource::Param(0), warp.clone())
                .unwrap();
            if moved {
                let part = arena.get_mut(part_id).unwrap();
                part.transform.translation.x += 0.7 * scale;
                part.transform.rotation.z = 0.3;
                arena.mark_transform_dirty(part_id);
                arena.compute_transforms(&mut transforms);
            }
            let (to_group, to_child) = to_part(&transforms);
            let NodeKind::Part(part) = &mut arena.get_mut(part_id).unwrap().kind else {
                panic!()
            };
            if deformed {
                part.deform_stack
                    .set(DeformSource::Param(0), deltas.clone())
                    .unwrap();
            }
            propagate_mesh_group_deforms(&mut arena, &mut transforms, Mat4::IDENTITY);

            let NodeKind::Part(part) = &mut arena.get_mut(part_id).unwrap().kind else {
                panic!()
            };
            part.deform_stack.clear_source(DeformSource::Param(0));
            let mut unused = Vec::new();
            let offsets = part.deform_stack.active_offsets(&mut unused).unwrap();
            let mut warped = 0;
            for (i, offset) in offsets.iter().enumerate() {
                let base = points[i] - origin;
                let delta = if deformed { deltas[i] } else { Vec2::ZERO };
                let hint = strict_scan(&mesh, baked.transform_point2(base), 0).unwrap_or(0);
                let p = to_group.transform_point2(base + delta);
                let hit = strict_scan(&mesh, p, hint).filter(|_| !observed || subset.contains(&i));
                let expected = hit.map_or(Vec2::ZERO, |id| {
                    warped += 1;
                    let ids = triangle_indices(&mesh.indices, id, mesh.vertices.len()).unwrap();
                    let [a, b, c] = ids.map(|i| mesh.vertices[i] - mesh.origin);
                    let w = barycentric(p, a, b, c);
                    let [a, b, c] = ids.map(|i| mesh.vertices[i] - mesh.origin + warp[i]);
                    to_child.transform_point2(a * w[0] + b * w[1] + c * w[2]) - base - delta
                });
                assert_eq!(
                    offset.to_array().map(f32::to_bits),
                    expected.to_array().map(f32::to_bits),
                    "vertex {i} at {p:?}, scale {scale}, case {case:04b}: {offset:?}, {expected:?}"
                );
            }
            assert!(warped > 20, "only {warped} vertices were warped");
        }
    }

    fn fractional_fixture(
        vertices: Vec<Vec2>,
        indices: Vec<u16>,
        offsets: Vec<Vec2>,
        points: &[Vec2],
        use_bins: bool,
    ) -> (Vec<Vec2>, Vec<Vec2>) {
        use crate::components::{MeshGroupData, Node, PartData};
        let mut arena = Arena::new();
        let count = vertices.len();
        let mg_id = arena.insert_child(
            arena.root(),
            Node {
                kind: NodeKind::MeshGroup(Box::new(MeshGroupData {
                    mesh: Mesh::new(
                        vertices,
                        vec![Vec2::ZERO; count],
                        MeshIndices::U16(indices),
                        Vec2::ZERO,
                    )
                    .into(),
                    deform_stack: crate::deform::DeformStack::new(count),
                    translate_children: true,
                    ..Default::default()
                })),
                ..Default::default()
            },
        );
        let part_id = arena.insert_child(
            mg_id,
            Node {
                kind: NodeKind::Part(Box::new(PartData {
                    mesh: Mesh::new(
                        points.to_vec(),
                        vec![Vec2::ZERO; points.len()],
                        MeshIndices::U16(vec![]),
                        Vec2::ZERO,
                    )
                    .into(),
                    deform_stack: crate::deform::DeformStack::new(points.len()),
                    ..Default::default()
                })),
                ..Default::default()
            },
        );
        let anchors: Vec<_> = points
            .iter()
            .map(|p| {
                let mut node = Node::default();
                node.transform.translation.x = p.x;
                node.transform.translation.y = p.y;
                arena.insert_child(mg_id, node)
            })
            .collect();
        let mut transforms = GlobalTransforms::new();
        arena.compute_transforms(&mut transforms);
        let pins = bake_mesh_group_pins(&arena, &transforms, mg_id);
        let NodeKind::MeshGroup(mg) = &mut arena.get_mut(mg_id).unwrap().kind else {
            panic!()
        };
        mg.pins = pins.into();
        if use_bins {
            mg.bins = MgTriangleBins::build(&mg.mesh).map(Into::into);
        }
        mg.deform_stack
            .set(DeformSource::Param(0), offsets)
            .unwrap();
        propagate_mesh_group_deforms(&mut arena, &mut transforms, Mat4::IDENTITY);
        arena.combine_deforms();
        let NodeKind::Part(part) = &arena.get(part_id).unwrap().kind else {
            panic!()
        };
        let warped = points
            .iter()
            .zip(part.deform_stack.combined())
            .map(|(p, d)| *p + *d)
            .collect();
        let shifted = anchors
            .iter()
            .map(|id| {
                let t = arena.get(*id).unwrap().transform.translation;
                Vec2::new(t.x, t.y)
            })
            .collect();
        (warped, shifted)
    }

    #[test]
    fn fractional_warp_matches_exact_piecewise_affine_surface() {
        let points = [
            Vec2::new(0.99, 0.97),
            Vec2::new(1.01, 0.97),
            Vec2::new(0.99, 0.971),
            Vec2::new(0.25, 0.75),
            Vec2::new(0.75, 0.25),
        ];
        for bins in [false, true] {
            let (warped, shifted) = fractional_fixture(
                vec![
                    Vec2::ZERO,
                    Vec2::new(2., 0.),
                    Vec2::splat(2.),
                    Vec2::new(0., 2.),
                ],
                vec![0, 1, 2, 0, 2, 3],
                vec![
                    Vec2::ZERO,
                    Vec2::new(0.7, 0.),
                    Vec2::ZERO,
                    Vec2::new(0., 0.5),
                ],
                &points,
                bins,
            );
            for (i, p) in points.iter().enumerate() {
                let delta = if p.x >= p.y {
                    Vec2::new(0.35 * (p.x - p.y), 0.)
                } else {
                    Vec2::new(0., 0.25 * (p.y - p.x))
                };
                assert!(
                    (warped[i] - (*p + delta)).length() < 1e-5,
                    "part at {p:?}, bins={bins}: {:?}",
                    warped[i]
                );
                assert!(
                    (shifted[i] - (*p + delta)).length() < 1e-5,
                    "anchor at {p:?}, bins={bins}: {:?}",
                    shifted[i]
                );
            }
            let a = warped[1] - warped[0];
            let b = warped[2] - warped[0];
            assert!(a.perp_dot(b) > 0., "a thin child triangle must not flip");
        }
    }

    #[test]
    fn a_child_near_the_short_edge_of_a_thin_triangle_follows_its_parent() {
        for bins in [false, true] {
            let p = Vec2::new(0.281, 19.998);
            let (warped, shifted) = fractional_fixture(
                vec![Vec2::ZERO, Vec2::new(0.25, 20.0), Vec2::new(0.5, 20.0)],
                vec![0, 1, 2],
                vec![Vec2::X; 3],
                &[p],
                bins,
            );
            assert!((warped[0] - (p + Vec2::X)).length() < 1e-5);
            assert!((shifted[0] - (p + Vec2::X)).length() < 1e-5);
        }
    }

    #[test]
    fn a_fractional_point_decides_its_own_surface_membership() {
        for bins in [false, true] {
            let p = Vec2::splat(0.3);
            let (warped, shifted) = fractional_fixture(
                vec![Vec2::splat(0.2), Vec2::new(0.8, 0.2), Vec2::new(0.2, 0.8)],
                vec![0, 1, 2],
                vec![Vec2::X; 3],
                &[p],
                bins,
            );
            assert!((warped[0] - p - Vec2::X).length() < 1e-5);
            assert!((shifted[0] - p - Vec2::X).length() < 1e-5);
            let p = Vec2::splat(1.9);
            let (warped, shifted) = fractional_fixture(
                vec![Vec2::ZERO, Vec2::new(2., 0.), Vec2::new(0., 2.)],
                vec![0, 1, 2],
                vec![Vec2::X; 3],
                &[p],
                bins,
            );
            assert!((warped[0] - p).length() < 1e-5);
            assert!((shifted[0] - p).length() < 1e-5);
        }
    }

    #[test]
    fn bins_handle_an_empty_mesh() {
        let mesh = Mesh::new(
            Vec::<Vec2>::new(),
            Vec::<Vec2>::new(),
            MeshIndices::U16(vec![]),
            Vec2::ZERO,
        );
        assert!(MgTriangleBins::build(&mesh).is_none());
    }

    #[test]
    fn propagate_sets_deform_source_node_on_child() {
        use crate::components::{Mesh, MeshGroupData, MeshIndices, Node, NodeKind, PartData};

        let mut arena = Arena::new();
        let mg_mesh = Mesh::new(
            vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(10.0, 0.0),
                Vec2::new(10.0, 10.0),
                Vec2::new(0.0, 10.0),
            ],
            vec![Vec2::ZERO; 4],
            MeshIndices::U16(vec![0, 1, 2, 0, 2, 3]),
            Vec2::ZERO,
        );
        let mg = MeshGroupData {
            mesh: mg_mesh.into(),
            deform_stack: crate::deform::DeformStack::new(4),
            ..Default::default()
        };
        let mg_id = arena.insert_child(
            arena.root(),
            Node {
                kind: NodeKind::MeshGroup(Box::new(mg)),
                ..Default::default()
            },
        );

        let child_mesh = Mesh::new(
            vec![Vec2::new(5.0, 5.0), Vec2::new(2.0, 2.0)],
            vec![Vec2::ZERO; 2],
            MeshIndices::U16(vec![]),
            Vec2::ZERO,
        );
        let part = PartData {
            mesh: child_mesh.into(),
            deform_stack: crate::deform::DeformStack::new(2),
            ..Default::default()
        };
        let child_id = arena.insert_child(
            mg_id,
            Node {
                kind: NodeKind::Part(Box::new(part)),
                ..Default::default()
            },
        );

        let mut tx = GlobalTransforms::new();
        arena.compute_transforms(&mut tx);
        let pins = bake_mesh_group_pins(&arena, &tx, mg_id);
        assert!(pins.per_child.contains_key(&child_id));
        if let Some(node) = arena.get_mut(mg_id)
            && let NodeKind::MeshGroup(mg) = &mut node.kind
        {
            mg.pins = pins.into();
        }

        // Vertex 2 moves (+4,0); the child at (5,5) has baryc (0, 0.5, 0.5).
        if let Some(node) = arena.get_mut(mg_id)
            && let NodeKind::MeshGroup(mg) = &mut node.kind
        {
            mg.deform_stack
                .set(
                    DeformSource::Param(0),
                    vec![Vec2::ZERO, Vec2::ZERO, Vec2::new(4.0, 0.0), Vec2::ZERO],
                )
                .unwrap();
        }

        propagate_mesh_group_deforms(&mut arena, &mut tx, Mat4::IDENTITY);

        arena.combine_deforms();
        if let Some(node) = arena.get(child_id) {
            if let NodeKind::Part(p) = &node.kind {
                let c = p.deform_stack.combined();
                assert_eq!(c.len(), 2);
                assert!((c[0].x - 2.0).abs() < 1e-4, "got {:?}", c[0]);
                assert!(c[0].y.abs() < 1e-4, "got {:?}", c[0]);
                assert!((c[1].x - 0.8).abs() < 1e-4, "got {:?}", c[1]);
            } else {
                panic!("child isn't a part");
            }
        }
    }

    #[test]
    fn mg_deform_is_sampled_at_the_child_current_position() {
        use crate::components::{Mesh, MeshGroupData, MeshIndices, Node, NodeKind, PartData};

        fn build() -> (Arena, NodeIdx) {
            let mut arena = Arena::new();
            let mg_mesh = Mesh::new(
                vec![
                    Vec2::new(0.0, 0.0),
                    Vec2::new(10.0, 0.0),
                    Vec2::new(10.0, 10.0),
                    Vec2::new(0.0, 10.0),
                ],
                vec![Vec2::ZERO; 4],
                MeshIndices::U16(vec![0, 1, 2, 0, 2, 3]),
                Vec2::ZERO,
            );
            let mg = MeshGroupData {
                mesh: mg_mesh.into(),
                deform_stack: crate::deform::DeformStack::new(4),
                ..Default::default()
            };
            let mg_id = arena.insert_child(
                arena.root(),
                Node {
                    kind: NodeKind::MeshGroup(Box::new(mg)),
                    ..Default::default()
                },
            );

            let part = PartData {
                mesh: Mesh::new(
                    vec![Vec2::new(5.0, 5.0)],
                    vec![Vec2::ZERO; 1],
                    MeshIndices::U16(vec![]),
                    Vec2::ZERO,
                )
                .into(),
                deform_stack: crate::deform::DeformStack::new(1),
                ..Default::default()
            };
            let child_id = arena.insert_child(
                mg_id,
                Node {
                    kind: NodeKind::Part(Box::new(part)),
                    ..Default::default()
                },
            );

            let mut tx = GlobalTransforms::new();
            arena.compute_transforms(&mut tx);
            let pins = bake_mesh_group_pins(&arena, &tx, mg_id);
            if let Some(node) = arena.get_mut(mg_id)
                && let NodeKind::MeshGroup(mg) = &mut node.kind
            {
                mg.bins = MgTriangleBins::build(&mg.mesh).map(Into::into);
                mg.pins = pins.into();
                mg.deform_stack
                    .set(
                        DeformSource::Param(0),
                        vec![
                            Vec2::ZERO,
                            Vec2::new(2.0, 0.0),
                            Vec2::new(4.0, 0.0),
                            Vec2::ZERO,
                        ],
                    )
                    .unwrap();
            }

            if let Some(node) = arena.get_mut(child_id)
                && let NodeKind::Part(p) = &mut node.kind
            {
                p.deform_stack
                    .set(DeformSource::Param(1), vec![Vec2::new(2.0, 0.0)])
                    .unwrap();
            }

            (arena, child_id)
        }

        // Baryc of (7,5) in tri 0 is (0.3, 0.2, 0.5): MG gives (2.4,0), combined
        // (4.4,0). Sampling at the base would give (4.0,0).
        let (mut puppet, child_id) = build();
        let mut tx = GlobalTransforms::new();
        for (delta, translation, expected) in [
            (2., 0., 4.4),
            (2., 0., 4.4),
            (3., 0., 5.6),
            (3., 1., 5.8),
            (0., 0., 2.0),
            (0., 1., 2.2),
            (0., 8., 0.0),
        ] {
            let node = puppet.get_mut(child_id).unwrap();
            node.transform.translation.x = translation;
            let NodeKind::Part(part) = &mut node.kind else {
                panic!()
            };
            let value = Vec2::new(delta, 0.);
            let source = DeformSource::Param(1);
            part.deform_stack.reset();
            if !part.deform_stack.reuse_param(source, value) {
                assert!(part.deform_stack.write_param(source, value, &[value]));
            }
            puppet.mark_transform_dirty(child_id);
            puppet.compute_transforms(&mut tx);
            propagate_mesh_group_deforms(&mut puppet, &mut tx, Mat4::IDENTITY);
            puppet.combine_deforms();
            let NodeKind::Part(part) = &puppet.get(child_id).unwrap().kind else {
                panic!()
            };
            let c = part.deform_stack.combined()[0];
            assert!(
                (c.x - expected).abs() < 1e-4,
                "expected {expected}, got {c:?}"
            );
            assert!(c.y.abs() < 1e-4, "got {c:?}");
        }
    }

    #[test]
    fn nested_mesh_groups_compose_via_post_order() {
        use crate::components::{Mesh, MeshGroupData, MeshIndices, Node, NodeKind, PartData};

        let mut arena = Arena::new();

        let quad = |size: f32| {
            Mesh::new(
                vec![
                    Vec2::new(0.0, 0.0),
                    Vec2::new(size, 0.0),
                    Vec2::new(size, size),
                    Vec2::new(0.0, size),
                ],
                vec![Vec2::ZERO; 4],
                MeshIndices::U16(vec![0, 1, 2, 0, 2, 3]),
                Vec2::ZERO,
            )
        };

        let outer = MeshGroupData {
            mesh: quad(20.0).into(),
            deform_stack: crate::deform::DeformStack::new(4),
            ..Default::default()
        };
        let outer_id = arena.insert_child(
            arena.root(),
            Node {
                kind: NodeKind::MeshGroup(Box::new(outer)),
                ..Default::default()
            },
        );

        let inner = MeshGroupData {
            mesh: quad(10.0).into(),
            deform_stack: crate::deform::DeformStack::new(4),
            ..Default::default()
        };
        let inner_id = arena.insert_child(
            outer_id,
            Node {
                kind: NodeKind::MeshGroup(Box::new(inner)),
                ..Default::default()
            },
        );

        let part = PartData {
            mesh: Mesh::new(
                vec![Vec2::new(5.0, 5.0)],
                vec![Vec2::ZERO; 1],
                MeshIndices::U16(vec![]),
                Vec2::ZERO,
            )
            .into(),
            deform_stack: crate::deform::DeformStack::new(1),
            ..Default::default()
        };
        let part_id = arena.insert_child(
            inner_id,
            Node {
                kind: NodeKind::Part(Box::new(part)),
                ..Default::default()
            },
        );

        let mut tx = GlobalTransforms::new();
        arena.compute_transforms(&mut tx);
        let outer_pins = bake_mesh_group_pins(&arena, &tx, outer_id);
        let inner_pins = bake_mesh_group_pins(&arena, &tx, inner_id);
        assert!(!outer_pins.per_child.contains_key(&part_id));
        assert!(inner_pins.per_child.contains_key(&part_id));
        assert!(outer_pins.per_child.contains_key(&inner_id));

        if let Some(node) = arena.get_mut(outer_id)
            && let NodeKind::MeshGroup(mg) = &mut node.kind
        {
            mg.pins = outer_pins.into();
        }
        if let Some(node) = arena.get_mut(inner_id)
            && let NodeKind::MeshGroup(mg) = &mut node.kind
        {
            mg.pins = inner_pins.into();
        }

        // Outer pushes (4,0) everywhere on the inner; inner adds (+4,0) at vertex 2.
        // The part at (5,5) lands at (11,5): offset (6,0).
        if let Some(node) = arena.get_mut(outer_id)
            && let NodeKind::MeshGroup(mg) = &mut node.kind
        {
            mg.deform_stack
                .set(DeformSource::Param(0), vec![Vec2::new(4.0, 0.0); 4])
                .unwrap();
        }
        if let Some(node) = arena.get_mut(inner_id)
            && let NodeKind::MeshGroup(mg) = &mut node.kind
        {
            mg.deform_stack
                .set(
                    DeformSource::Param(0),
                    vec![Vec2::ZERO, Vec2::ZERO, Vec2::new(4.0, 0.0), Vec2::ZERO],
                )
                .unwrap();
        }

        propagate_mesh_group_deforms(&mut arena, &mut tx, Mat4::IDENTITY);
        arena.combine_deforms();

        let node = arena.get(part_id).expect("part");
        let NodeKind::Part(p) = &node.kind else {
            panic!("part isn't a part")
        };
        let c = p.deform_stack.combined();
        assert!(
            (c[0].x - 6.0).abs() < 1e-4,
            "nested part offset = {:?}",
            c[0]
        );
        assert!(c[0].y.abs() < 1e-4, "nested part offset = {:?}", c[0]);

        arena.reset_deforms();
        if let Some(node) = arena.get_mut(outer_id) {
            node.transform.scale = Vec2::splat(1e-7);
            if let NodeKind::MeshGroup(mg) = &mut node.kind {
                mg.deform_stack
                    .set(
                        DeformSource::Param(0),
                        vec![Vec2::ZERO, Vec2::ZERO, Vec2::new(4.0, 0.0), Vec2::ZERO],
                    )
                    .unwrap();
            }
        }
        if let Some(node) = arena.get_mut(inner_id)
            && let NodeKind::MeshGroup(mg) = &mut node.kind
        {
            mg.deform_stack
                .set(
                    DeformSource::Param(0),
                    vec![Vec2::ZERO, Vec2::ZERO, Vec2::new(4.0, 0.0), Vec2::ZERO],
                )
                .unwrap();
        }
        arena.mark_transform_dirty(outer_id);
        arena.compute_transforms(&mut tx);
        propagate_mesh_group_deforms(&mut arena, &mut tx, Mat4::IDENTITY);
        arena.combine_deforms();

        let Some(Node {
            kind: NodeKind::Part(part),
            ..
        }) = arena.get(part_id)
        else {
            panic!("nested part disappeared");
        };
        assert!(
            part.deform_stack
                .combined()
                .iter()
                .all(|offset| offset.is_finite() && *offset == Vec2::ZERO)
        );
    }

    #[test]
    fn outer_mg_deform_reaches_part_through_nested_mg() {
        use crate::components::{Mesh, MeshGroupData, MeshIndices, Node, NodeKind, PartData};

        let mut arena = Arena::new();

        let quad = || {
            Mesh::new(
                vec![
                    Vec2::new(0.0, 0.0),
                    Vec2::new(10.0, 0.0),
                    Vec2::new(10.0, 10.0),
                    Vec2::new(0.0, 10.0),
                ],
                vec![Vec2::ZERO; 4],
                MeshIndices::U16(vec![0, 1, 2, 0, 2, 3]),
                Vec2::ZERO,
            )
        };

        let outer = MeshGroupData {
            mesh: quad().into(),
            deform_stack: crate::deform::DeformStack::new(4),
            ..Default::default()
        };
        let outer_id = arena.insert_child(
            arena.root(),
            Node {
                kind: NodeKind::MeshGroup(Box::new(outer)),
                ..Default::default()
            },
        );

        let inner = MeshGroupData {
            mesh: quad().into(),
            deform_stack: crate::deform::DeformStack::new(4),
            ..Default::default()
        };
        let inner_id = arena.insert_child(
            outer_id,
            Node {
                kind: NodeKind::MeshGroup(Box::new(inner)),
                ..Default::default()
            },
        );

        let part = PartData {
            mesh: Mesh::new(
                vec![Vec2::new(5.0, 5.0)],
                vec![Vec2::ZERO; 1],
                MeshIndices::U16(vec![]),
                Vec2::ZERO,
            )
            .into(),
            deform_stack: crate::deform::DeformStack::new(1),
            ..Default::default()
        };
        let part_id = arena.insert_child(
            inner_id,
            Node {
                kind: NodeKind::Part(Box::new(part)),
                ..Default::default()
            },
        );

        let mut tx = GlobalTransforms::new();
        arena.compute_transforms(&mut tx);
        let outer_pins = bake_mesh_group_pins(&arena, &tx, outer_id);
        let inner_pins = bake_mesh_group_pins(&arena, &tx, inner_id);
        assert!(outer_pins.per_child.contains_key(&inner_id));

        if let Some(node) = arena.get_mut(outer_id)
            && let NodeKind::MeshGroup(mg) = &mut node.kind
        {
            mg.bins = MgTriangleBins::build(&mg.mesh).map(Into::into);
            mg.pins = outer_pins.into();
            mg.deform_stack
                .set(
                    DeformSource::Param(0),
                    vec![Vec2::ZERO, Vec2::ZERO, Vec2::new(4.0, 0.0), Vec2::ZERO],
                )
                .unwrap();
        }
        if let Some(node) = arena.get_mut(inner_id)
            && let NodeKind::MeshGroup(mg) = &mut node.kind
        {
            mg.pins = inner_pins.into();
        }

        propagate_mesh_group_deforms(&mut arena, &mut tx, Mat4::IDENTITY);
        arena.combine_deforms();

        let node = arena.get(part_id).unwrap();
        let NodeKind::Part(p) = &node.kind else {
            panic!()
        };
        let c = p.deform_stack.combined();
        assert!(
            (c[0].x - 2.0).abs() < 1e-4,
            "nested part offset = {:?}",
            c[0]
        );
        assert!(c[0].y.abs() < 1e-4, "nested part offset = {:?}", c[0]);
    }

    /// A nested `translate_children` MG shifts by the outer MG's same-frame
    /// deform as well as its own params.
    #[test]
    fn outer_mg_deform_shifts_group_child_through_nested_tc_mg() {
        use crate::components::{Mesh, MeshGroupData, MeshIndices, Node, NodeKind, Transform};
        use glam::Vec3;

        // root > outer MG > inner MG (translate_children) > Group at (5,5).
        fn build() -> (Arena, GlobalTransforms, NodeIdx, NodeIdx, NodeIdx) {
            let quad = || {
                Mesh::new(
                    vec![
                        Vec2::new(0.0, 0.0),
                        Vec2::new(10.0, 0.0),
                        Vec2::new(10.0, 10.0),
                        Vec2::new(0.0, 10.0),
                    ],
                    vec![Vec2::ZERO; 4],
                    MeshIndices::U16(vec![0, 1, 2, 0, 2, 3]),
                    Vec2::ZERO,
                )
            };

            let mut arena = Arena::new();
            let outer_id = arena.insert_child(
                arena.root(),
                Node {
                    kind: NodeKind::MeshGroup(Box::new(MeshGroupData {
                        mesh: quad().into(),
                        translate_children: false,
                        deform_stack: crate::deform::DeformStack::new(4),
                        ..Default::default()
                    })),
                    ..Default::default()
                },
            );
            let inner_id = arena.insert_child(
                outer_id,
                Node {
                    kind: NodeKind::MeshGroup(Box::new(MeshGroupData {
                        mesh: quad().into(),
                        translate_children: true,
                        deform_stack: crate::deform::DeformStack::new(4),
                        ..Default::default()
                    })),
                    ..Default::default()
                },
            );
            let at_5_5 = Transform {
                translation: Vec3::new(5.0, 5.0, 0.0),
                ..Default::default()
            };
            let group_id = arena.insert_child(
                inner_id,
                Node {
                    kind: NodeKind::Group,
                    transform: at_5_5,
                    base_transform: at_5_5,
                    ..Default::default()
                },
            );

            let mut tx = GlobalTransforms::new();
            arena.compute_transforms(&mut tx);
            let outer_pins = bake_mesh_group_pins(&arena, &tx, outer_id);
            let inner_pins = bake_mesh_group_pins(&arena, &tx, inner_id);
            assert!(outer_pins.per_child.contains_key(&inner_id));
            for (id, pins) in [(outer_id, outer_pins), (inner_id, inner_pins)] {
                if let Some(node) = arena.get_mut(id)
                    && let NodeKind::MeshGroup(mg) = &mut node.kind
                {
                    mg.bins = MgTriangleBins::build(&mg.mesh).map(Into::into);
                    mg.pins = pins.into();
                }
            }
            (arena, tx, outer_id, inner_id, group_id)
        }

        let corner_pull = || vec![Vec2::ZERO, Vec2::ZERO, Vec2::new(4.0, 0.0), Vec2::ZERO];
        let translation_of = |arena: &Arena, id: NodeIdx| {
            let t = arena.get(id).expect("group").transform.translation;
            Vec2::new(t.x, t.y)
        };

        {
            let (mut arena, mut tx, _outer_id, _inner_id, group_id) = build();
            propagate_mesh_group_deforms(&mut arena, &mut tx, Mat4::IDENTITY);
            assert_eq!(translation_of(&arena, group_id), Vec2::new(5.0, 5.0));
        }

        let own = {
            let (mut arena, mut tx, _outer_id, inner_id, group_id) = build();
            if let Some(node) = arena.get_mut(inner_id)
                && let NodeKind::MeshGroup(mg) = &mut node.kind
            {
                mg.deform_stack
                    .set(DeformSource::Param(0), corner_pull())
                    .unwrap();
            }
            propagate_mesh_group_deforms(&mut arena, &mut tx, Mat4::IDENTITY);
            let shifted = translation_of(&arena, group_id);
            assert!(
                (shifted - Vec2::new(7.0, 5.0)).length() < 1e-4,
                "own shift = {shifted:?}"
            );
            assert_eq!(tx.get(group_id).w_axis.x, shifted.x);
            shifted
        };

        {
            let (mut arena, mut tx, outer_id, _inner_id, group_id) = build();
            if let Some(node) = arena.get_mut(outer_id)
                && let NodeKind::MeshGroup(mg) = &mut node.kind
            {
                mg.deform_stack
                    .set(DeformSource::Param(0), corner_pull())
                    .unwrap();
            }
            propagate_mesh_group_deforms(&mut arena, &mut tx, Mat4::IDENTITY);
            let shifted = translation_of(&arena, group_id);
            assert!(
                (shifted - own).length() < 1e-4,
                "outer-driven shift = {shifted:?}, inner-driven = {own:?}"
            );
            assert!(
                (tx.get(group_id).w_axis.x - shifted.x).abs() < 1e-4,
                "global = {:?}",
                tx.get(group_id).w_axis
            );
        }
    }

    #[test]
    fn bake_and_propagate_respect_child_parent_transform_offset() {
        use crate::components::{
            Mesh, MeshGroupData, MeshIndices, Node, NodeKind, PartData, Transform,
        };
        use glam::Vec3;

        // MG at world (100,0); the child's (0,0) lands at MG-local (5,5).
        let mut arena = Arena::new();

        let mg_mesh = Mesh::new(
            vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(10.0, 0.0),
                Vec2::new(10.0, 10.0),
                Vec2::new(0.0, 10.0),
            ],
            vec![Vec2::ZERO; 4],
            MeshIndices::U16(vec![0, 1, 2, 0, 2, 3]),
            Vec2::ZERO,
        );
        let mg = MeshGroupData {
            mesh: mg_mesh.into(),
            deform_stack: crate::deform::DeformStack::new(4),
            ..Default::default()
        };
        let mg_id = arena.insert_child(
            arena.root(),
            Node {
                transform: Transform {
                    translation: Vec3::new(100.0, 0.0, 0.0),
                    ..Default::default()
                },
                base_transform: Transform {
                    translation: Vec3::new(100.0, 0.0, 0.0),
                    ..Default::default()
                },
                kind: NodeKind::MeshGroup(Box::new(mg)),
                ..Default::default()
            },
        );

        let child_part = PartData {
            mesh: Mesh::new(
                vec![Vec2::ZERO],
                vec![Vec2::ZERO; 1],
                MeshIndices::U16(vec![]),
                Vec2::ZERO,
            )
            .into(),
            deform_stack: crate::deform::DeformStack::new(1),
            ..Default::default()
        };
        let child_id = arena.insert_child(
            mg_id,
            Node {
                transform: Transform {
                    translation: Vec3::new(5.0, 5.0, 0.0),
                    ..Default::default()
                },
                base_transform: Transform {
                    translation: Vec3::new(5.0, 5.0, 0.0),
                    ..Default::default()
                },
                kind: NodeKind::Part(Box::new(child_part)),
                ..Default::default()
            },
        );

        let mut tx = GlobalTransforms::new();
        arena.compute_transforms(&mut tx);
        let pins = bake_mesh_group_pins(&arena, &tx, mg_id);
        let child_pins = pins.per_child.get(&child_id).expect("child pins present");
        assert_eq!(
            child_pins.vertices[0].triangle, 0,
            "should fall inside triangle 0"
        );
        if let Some(node) = arena.get_mut(mg_id)
            && let NodeKind::MeshGroup(mg) = &mut node.kind
        {
            mg.pins = pins.into();
            mg.deform_stack
                .set(
                    DeformSource::Param(0),
                    vec![Vec2::ZERO, Vec2::ZERO, Vec2::new(4.0, 0.0), Vec2::ZERO],
                )
                .unwrap();
        }
        propagate_mesh_group_deforms(&mut arena, &mut tx, Mat4::IDENTITY);
        arena.combine_deforms();

        let node = arena.get(child_id).unwrap();
        let NodeKind::Part(p) = &node.kind else {
            panic!("not a part")
        };
        let c = p.deform_stack.combined();
        assert!((c[0].x - 2.0).abs() < 1e-4, "expected 2.0, got {:?}", c[0]);
        assert!(c[0].y.abs() < 1e-4, "expected 0.0 y, got {:?}", c[0]);
    }

    #[test]
    fn offset_transforms_via_mg_to_child_rotation() {
        use crate::components::{
            Mesh, MeshGroupData, MeshIndices, Node, NodeKind, PartData, Transform,
        };
        use glam::Vec3;
        use std::f32::consts::FRAC_PI_2;

        // Child rotated +90deg relative to MG: MG-local (1,0) is child-local (0,-1).
        let mut arena = Arena::new();

        let mg_mesh = Mesh::new(
            vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(10.0, 0.0),
                Vec2::new(10.0, 10.0),
                Vec2::new(0.0, 10.0),
            ],
            vec![Vec2::ZERO; 4],
            MeshIndices::U16(vec![0, 1, 2, 0, 2, 3]),
            Vec2::ZERO,
        );
        let mg = MeshGroupData {
            mesh: mg_mesh.into(),
            deform_stack: crate::deform::DeformStack::new(4),
            ..Default::default()
        };
        let mg_id = arena.insert_child(
            arena.root(),
            Node {
                kind: NodeKind::MeshGroup(Box::new(mg)),
                ..Default::default()
            },
        );

        let child_part = PartData {
            mesh: Mesh::new(
                vec![Vec2::new(5.0, -5.0)],
                vec![Vec2::ZERO; 1],
                MeshIndices::U16(vec![]),
                Vec2::ZERO,
            )
            .into(),
            deform_stack: crate::deform::DeformStack::new(1),
            ..Default::default()
        };
        let child_id = arena.insert_child(
            mg_id,
            Node {
                transform: Transform {
                    rotation: Vec3::new(0.0, 0.0, FRAC_PI_2),
                    ..Default::default()
                },
                base_transform: Transform {
                    rotation: Vec3::new(0.0, 0.0, FRAC_PI_2),
                    ..Default::default()
                },
                kind: NodeKind::Part(Box::new(child_part)),
                ..Default::default()
            },
        );

        let mut tx = GlobalTransforms::new();
        arena.compute_transforms(&mut tx);
        let pins = bake_mesh_group_pins(&arena, &tx, mg_id);

        if let Some(node) = arena.get_mut(mg_id)
            && let NodeKind::MeshGroup(mg) = &mut node.kind
        {
            mg.pins = pins.into();
            mg.deform_stack
                .set(DeformSource::Param(0), vec![Vec2::new(1.0, 0.0); 4])
                .unwrap();
        }
        propagate_mesh_group_deforms(&mut arena, &mut tx, Mat4::IDENTITY);
        arena.combine_deforms();

        let node = arena.get(child_id).unwrap();
        let NodeKind::Part(p) = &node.kind else {
            panic!()
        };
        let c = p.deform_stack.combined();
        assert!(c[0].x.abs() < 1e-4, "expected x ~0, got {:?}", c[0]);
        assert!(
            (c[0].y + 1.0).abs() < 1e-4,
            "expected y ~-1, got {:?}",
            c[0]
        );
    }
}
