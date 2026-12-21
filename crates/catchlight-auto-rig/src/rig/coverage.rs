//! Preserve every parent triangle the player can sample at a child vertex.
//! Between those paths the grid can use larger faces. Beyond the swept
//! surface of the children it can be cut away entirely.

use std::collections::{HashMap, VecDeque};

use catchlight_core::formats::clm::{ClmBindingValues, ClmTransform};
use catchlight_core::{InterpolateMode, Model, ModelNodeKind, NodeId};
use glam::{DVec2, Vec2};

use super::layers::Rect;
use super::parts::PartMesh;
use crate::error::Result;
use crate::ops::mesh::{Locator, Triangle};

fn rest(points: &[DVec2]) -> Vec<Rect> {
    points
        .iter()
        .map(|p| Rect::new(p.x, p.y, p.x, p.y))
        .collect()
}

fn travel(model: &Model, child: &NodeId, points: &[DVec2]) -> Option<Vec<Rect>> {
    let mut boxes = rest(points);
    let mut offsets = vec![Rect::new(0., 0., 0., 0.); points.len()];
    for binding in model.bindings_of_node(child) {
        let cells = match binding.values() {
            ClmBindingValues::Deform(d) => &d.cells,
            ClmBindingValues::Opacity(_) => continue,
            _ => return None,
        };
        // Filling a missing corner can extrapolate beyond the authored keys.
        let count: usize = binding.key_positions().iter().map(Vec::len).product();
        if cells.len() != count || binding.interpolate_mode() != InterpolateMode::Linear {
            return None;
        }
        // Linear keys mix within a binding. Independent bindings add.
        offsets.fill(Rect::new(0., 0., 0., 0.));
        for cell in cells {
            for (r, &pair) in offsets.iter_mut().zip(cell.value.as_chunks::<2>().0) {
                let p = Vec2::from(pair).as_dvec2();
                *r = r.union(&Rect::new(p.x, p.y, p.x, p.y));
            }
        }
        for (r, d) in boxes.iter_mut().zip(&offsets) {
            r.x0 += d.x0;
            r.x1 += d.x1;
            r.y0 += d.y0;
            r.y1 += d.y1;
        }
    }
    Some(boxes)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Use {
    Removed,
    Empty,
    Surface,
    Sampled,
}

struct Coverage {
    locator: Locator,
    faces: Vec<Use>,
    padding: f64,
}

// Cut inwards from the rim. Deleting every empty triangle independently
// would punch holes and strand small islands around isolated spring roots.
fn trim(mesh: &PartMesh, faces: &mut [Use]) {
    let mut across = vec![[None; 3]; faces.len()];
    let mut edges = HashMap::<_, (usize, usize)>::new();
    for (i, &[a, b, c]) in mesh.tris.iter().enumerate() {
        for (slot, (u, v)) in [(b, c), (c, a), (a, b)].into_iter().enumerate() {
            let edge = (u.min(v), u.max(v));
            if let Some((j, other)) = edges.remove(&edge) {
                across[i][slot] = Some(j);
                across[j][other] = Some(i);
            } else {
                edges.insert(edge, (i, slot));
            }
        }
    }
    let mut rim = vec![false; mesh.verts.len()];
    for &(u, v) in edges.keys() {
        rim[u] = true;
        rim[v] = true;
    }
    let mut pending: VecDeque<_> = (0..faces.len())
        .filter(|&i| across[i].contains(&None))
        .collect();
    while let Some(i) = pending.pop_front() {
        if faces[i] != Use::Empty {
            continue;
        }
        let mut open = (0..3).filter(|&j| across[i][j].is_none_or(|n| faces[n] == Use::Removed));
        let Some(side) = open.next() else { continue };
        let opposite = mesh.tris[i][side];
        // With only one exposed edge, cutting through another boundary
        // vertex would split the surface. A second exposed edge frees it.
        if open.next().is_none() && rim[opposite] {
            continue;
        }
        rim[opposite] = true;
        faces[i] = Use::Removed;
        pending.extend(across[i].into_iter().flatten());
    }
}

impl Coverage {
    fn new(verts: &[DVec2], tris: &[Triangle]) -> Self {
        // Include ties on grid lines after accumulation in f32.
        let scale = verts
            .iter()
            .map(|p| p.abs().max_element())
            .fold(1., f64::max);
        Self {
            locator: Locator::new(verts, tris, 0.),
            faces: vec![Use::Empty; tris.len()],
            padding: scale * 1e-4,
        }
    }

    fn cover(&mut self, r: Rect, mark: Use) {
        let [lo, _, hi, _] = r.pad(0., self.padding).corners();
        for i in self.locator.overlapping(lo, hi) {
            self.faces[i] = self.faces[i].max(mark);
        }
    }

    fn child(&mut self, ranges: &[Rect], triangles: &[Triangle]) {
        for t in triangles {
            let [a, b, c] = t.map(|i| ranges[i]);
            self.cover(a.union(&b).union(&c), Use::Surface);
        }
        for &r in ranges {
            self.cover(r, Use::Sampled);
        }
    }

    fn compact(mut self, mesh: &PartMesh) -> Option<Vec<Triangle>> {
        if !self.faces.contains(&Use::Sampled) {
            return None;
        }
        trim(mesh, &mut self.faces);
        let mut tris = Vec::new();
        let mut pins = Vec::new();
        for (&tri, usage) in mesh.tris.iter().zip(self.faces) {
            match usage {
                Use::Removed => continue,
                Use::Sampled => pins.extend(tri),
                Use::Empty | Use::Surface => {}
            }
            tris.push(tri);
        }
        loop {
            let before = tris.len();
            super::interior::reduce(&mesh.verts, &mut tris, &pins, &[]);
            if before == tris.len() {
                break;
            }
        }
        if tris.len() == mesh.tris.len() {
            return None;
        }
        Some(tris)
    }
}

pub(super) fn fixed(mesh: &PartMesh, placed: &[DVec2], part: &PartMesh) -> Option<Vec<Triangle>> {
    let mut coverage = Coverage::new(placed, &mesh.tris);
    coverage.child(&rest(&part.verts), &part.tris);
    coverage.compact(mesh)
}

fn compact(models: &[&mut Model], id: &NodeId) -> Result<Option<(PartMesh, Vec<usize>)>> {
    let model = &models[0];
    let Some(group) = model.node(id) else {
        return Ok(None);
    };
    let ModelNodeKind::MeshGroup(grid) = &group.kind else {
        return Ok(None);
    };
    if grid.mesh().triangle_count() <= 2 || grid.mesh().origin != [0.; 2] {
        return Ok(None);
    }
    if models
        .iter()
        .skip(1)
        .any(|m| m.node_mesh(id) != Some(grid.mesh()))
    {
        return Ok(None);
    }
    let mesh = crate::rigmeasure::mesh(model, id)?;
    let mut coverage = Coverage::new(&mesh.verts, &mesh.tris);
    for child in group.children() {
        // The mouth-lead control can still move this child after fitting.
        if child.as_str() == super::mouth_follow::MOUTH {
            return Ok(None);
        }
        let Some(node) = model.node(child) else {
            return Ok(None);
        };
        if matches!(node.kind, ModelNodeKind::MotionResponse(_)) {
            continue;
        }
        let Some(shape) = node.mesh() else {
            return Ok(None);
        };
        if shape.origin != [0.; 2]
            || node.properties.transform != ClmTransform::default()
            || node.properties.lock_to_root
            || (matches!(node.kind, ModelNodeKind::Part(_)) && !node.children().is_empty())
        {
            return Ok(None);
        }
        let part = crate::rigmeasure::mesh(model, child)?;
        let Some(mut ranges) = travel(model, child, &part.verts) else {
            return Ok(None);
        };
        for m in &models[1..] {
            if m.node_mesh(child) != Some(shape) {
                return Ok(None);
            }
            let Some(bounds) = travel(m, child, &part.verts) else {
                return Ok(None);
            };
            for (r, b) in ranges.iter_mut().zip(bounds) {
                *r = r.union(&b);
            }
        }
        coverage.child(&ranges, &part.tris);
    }
    Ok(coverage
        .compact(&mesh)
        .map(|tris| PartMesh::indexed(&mesh.verts, &mesh.uvs, tris, &[])))
}

// A fitted strand may now move a part that had no local motion at
// construction. All presets must agree on the same vertex ordering.
pub fn grids<'a>(
    base: &'a mut Model,
    presets: impl IntoIterator<Item = &'a mut Model>,
) -> Result<()> {
    let order = base.nodes_in_order();
    let mut models: Vec<_> = std::iter::once(base).chain(presets).collect();
    // A trimmed child can in turn free up space in its own parent.
    for id in order.into_iter().rev() {
        let Some((mesh, kept)) = compact(&models, &id)? else {
            continue;
        };
        let mesh = crate::clm::mesh(&mesh);
        for model in &mut models {
            model.set_node_mesh_with(&id, mesh.clone(), |_, _, offsets| {
                let pairs = offsets.as_chunks::<2>().0;
                kept.iter().flat_map(|&i| pairs[i]).collect()
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use catchlight_core::{ModelMeshGroup, ModelNode};
    use glam::dvec2;

    use super::*;
    use crate::rig::fixture::{add_param, add_part, bend, deform, node, param, sheet};
    use crate::rigmeasure::{geometry, mesh};

    fn nested(swing: f64) -> Result<Model> {
        let mut model = Model::new();
        let mut parent = model.roots()[0].clone();
        for name in ["outer", "inner"] {
            let grid = sheet(Rect::new(-32., -32., 32., 32.), 32);
            let group = ModelNodeKind::MeshGroup(ModelMeshGroup::new(grid));
            let id = node(name)?;
            model.add_node_with_id(id.clone(), &parent, ModelNode::new(name, group))?;
            parent = id;
        }
        add_part(&mut model, "lock", &parent, Rect::new(-4., 0., 4., 6.))?;
        let keys = &[0., 0.5, 1.];
        for name in ["swing", "lift", "turn"] {
            add_param(&mut model, name, 1.)?;
        }
        let side = |i: usize| i as f64 - 1.;
        bend(&mut model, &deform("swing", "lock")?, keys, |i, _| {
            side(i) * dvec2(swing, 1.)
        })?;
        bend(&mut model, &deform("lift", "lock")?, keys, |i, _| {
            side(i) * dvec2(6., 3.)
        })?;
        bend(&mut model, &deform("turn", "inner")?, keys, |i, p| {
            side(i) * dvec2(0., p.x * p.x * 0.004)
        })?;
        bend(&mut model, &deform("turn", "outer")?, keys, |i, p| {
            side(i) * dvec2(p.y.sin(), 0.)
        })?;
        Ok(model)
    }

    #[test]
    fn nested_grids_preserve_combined_motion_in_every_preset() -> Result<()> {
        let (mut base, mut preset) = (nested(2.)?, nested(14.)?);
        let full = [base.clone(), preset.clone()];
        grids(&mut base, [&mut preset])?;
        for id in [node("outer")?, node("inner")?] {
            let small = mesh(&base, &id)?;
            assert!(small.verts.len() < mesh(&full[0], &id)?.verts.len() / 2);
            assert_eq!(base.node_mesh(&id), preset.node_mesh(&id));
            for t in &small.tris {
                let [a, b, c] = t.map(|i| small.verts[i]);
                assert!((b - a).perp_dot(c - a) < 0.);
            }
        }
        let (swing, lift, turn) = (param("swing")?, param("lift")?, param("turn")?);
        let lock = node("lock")?;
        for (before, after) in full.iter().zip([&base, &preset]) {
            for x in [-1., -0.375, 0., 0.6, 1.] {
                for y in [-1., 0., 1.] {
                    let pose = [(&swing, x), (&lift, y), (&turn, 0.75)];
                    assert_eq!(
                        geometry(before, &pose, [&lock])?,
                        geometry(after, &pose, [&lock])?
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn trimming_preserves_the_surface_between_isolated_samples() -> Result<()> {
        let model = nested(0.)?;
        let grid = mesh(&model, &node("inner")?)?;
        let mut coverage = Coverage::new(&grid.verts, &grid.tris);
        // A loop around the centre and a separate spring root.
        for r in [
            Rect::new(-8., -8., 8., -8.),
            Rect::new(-8., 8., 8., 8.),
            Rect::new(-8., -8., -8., 8.),
            Rect::new(8., -8., 8., 8.),
            Rect::new(24., 0., 24., 0.),
        ] {
            coverage.cover(r, Use::Sampled);
        }
        let tris = coverage.compact(&grid).unwrap();
        let after = Locator::new(&grid.verts, &tris, 1e-6);
        assert!(after.find(DVec2::ZERO).is_some());
        assert!(after.find(dvec2(24., 0.)).is_some());
        assert!(after.find(dvec2(-30., 0.)).is_none());
        let mut reached = vec![false; grid.verts.len()];
        reached[tris[0][0]] = true;
        loop {
            let mut changed = false;
            for tri in &tris {
                if tri.iter().any(|&i| reached[i]) {
                    for &i in tri {
                        changed |= !reached[i];
                        reached[i] = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        assert!(tris.iter().flatten().all(|&i| reached[i]));
        Ok(())
    }

    #[test]
    fn a_single_unbounded_preset_keeps_the_original_parent() -> Result<()> {
        let mut base = nested(2.)?;
        let mut preset = nested(14.)?;
        let id = node("inner")?;
        let full = base.node_mesh(&id).cloned();
        let key = deform("swing", "lock")?;
        preset.set_binding_interpolate(&key, InterpolateMode::Cubic)?;
        grids(&mut base, [&mut preset])?;
        assert_eq!(base.node_mesh(&id), full.as_ref());
        preset.set_binding_interpolate(&key, InterpolateMode::Linear)?;
        preset.unset_binding_key(&key, [2, 0])?;
        grids(&mut base, [&mut preset])?;
        assert_eq!(preset.node_mesh(&id), full.as_ref());
        Ok(())
    }
}
