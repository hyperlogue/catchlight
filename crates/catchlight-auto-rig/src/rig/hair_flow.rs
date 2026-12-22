//! Trace rows through painted hair after the spring fit. The fit chooses
//! its roots from mesh vertices, so changing the fill earlier can move them.
mod gaps;
mod reduce;

use std::collections::HashSet;

use catchlight_core::formats::clm::{ClmFile, ClmNodeKind};
use catchlight_core::{Model, ModelError, ModelNodeKind, NodeId, ParamId, SlotId};
use glam::{DVec2, Vec2, dvec2};

use super::layers::{HairPiece, Layer, Stack};
use super::parts::{HAIR_FILL, PartMesh};
use crate::error::Result;
use crate::grid::Grid;
use crate::ops::color::luma;
use crate::ops::cv::{self, Border};
use crate::ops::filter::Edge;
use crate::ops::mesh::Locator;
use crate::ops::sample;
use crate::rigmeasure::Geometry;

struct Flow {
    paint: crate::grid::Mask,
    texels: DVec2,
    field: Grid<[f32; 3]>,
    span: DVec2,
}

impl Flow {
    fn new(layer: &Layer) -> Self {
        // Accumulate the structure tensor at a quarter of the mesh spacing.
        // Opposite gradients on either side of an ink line must reinforce.
        let [_, _, w, h] = layer.place;
        let scale = 4. * HAIR_FILL as f64 / w.max(h);
        let n = |d: f64| (d * scale).ceil() as usize + 1;
        let mut bins = Grid::new(n(h), n(w), [0_f32; 3]);
        let image = &layer.image;
        let density = layer.texels_per_unit();
        let weight = (scale * scale / (density.x * density.y)) as f32;
        let light = |x: usize, y: usize| {
            let [r, g, b, _] = image[(y, x)];
            luma([r, g, b].map(f32::from))
        };
        for y in 1..image.h().saturating_sub(1) {
            for x in 1..image.w().saturating_sub(1) {
                if [(y, x), (y, x - 1), (y, x + 1), (y - 1, x), (y + 1, x)]
                    .iter()
                    .any(|&p| layer.alpha[p] < 0.8)
                {
                    continue;
                }
                let dx = (light(x + 1, y) - light(x - 1, y)) * density.x as f32;
                let dy = (light(x, y + 1) - light(x, y - 1)) * density.y as f32;
                let p = (dvec2(x as f64, y as f64) + 0.5) / density * scale;
                let (r, c) = (p.y as usize, p.x as usize);
                if r < bins.h() && c < bins.w() {
                    let bin = &mut bins[(r, c)];
                    bin[0] += weight * (dy * dy - dx * dx);
                    bin[1] -= weight * 2. * dx * dy;
                    bin[2] += weight * (dx * dx + dy * dy);
                }
            }
        }
        Self {
            paint: layer.alpha.map(|&a| a > super::parts::COVER as f32),
            texels: layer.size(),
            field: cv::gaussian_blur(&bins, 2.5, Border::Zero),
            span: dvec2(w, h) * scale,
        }
    }

    fn at(&self, uv: DVec2) -> Option<(DVec2, f64)> {
        let p = uv * self.span - 0.5;
        let [x, y, energy] = sample::at_rgb(&self.field, p.y, p.x, Edge::Constant);
        let coherence = x.hypot(y) / (energy + 1.);
        if coherence < 0.36 {
            return None;
        }
        // The tensor encodes twice the angle. Texture Y and model Y
        // point in opposite directions.
        Some((DVec2::from_angle(-0.5 * y.atan2(x)), coherence))
    }
}

#[derive(Default)]
pub struct HairFlow(Vec<(NodeId, Flow)>);

impl HairFlow {
    pub fn new(stack: &Stack, file: &ClmFile) -> Self {
        let mut fields = Vec::new();
        for layer in &stack.layers {
            if layer.tag == "hair-shadow" || HairPiece::of(layer).is_none() {
                continue;
            }
            for n in &file.doc.nodes {
                if n.name == layer.name && matches!(n.kind, ClmNodeKind::Part(_)) {
                    fields.push((n.id.clone(), layer));
                }
            }
        }
        Self(crate::ops::par::map(&fields, |(id, layer)| {
            (id.clone(), Flow::new(layer))
        }))
    }

    pub fn fit<'a>(
        self,
        base: &'a mut Model,
        presets: impl IntoIterator<Item = &'a mut Model>,
    ) -> Result<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        let mut models: Vec<_> = std::iter::once(base).chain(presets).collect();
        self.align(&mut models)?;
        reduce::apply(self, &mut models)
    }

    fn align(&self, models: &mut [&mut Model]) -> Result<()> {
        let ids = || self.0.iter().map(|(id, _)| id);
        let poses = turns(models[0], ids())?;
        let mut trial = models[0].clone();
        let mut edits = Vec::new();
        for (id, flow) in &self.0 {
            let Some(original) = models[0].node_mesh(id) else {
                continue;
            };
            if models
                .iter()
                .skip(1)
                .any(|m| m.node_mesh(id) != Some(original))
            {
                continue;
            }
            let mesh = crate::rigmeasure::mesh(models[0], id)?;
            if mesh.uvs.len() != mesh.verts.len() || original.origin != [0.; 2] {
                continue;
            }
            let mut pinned = vec![false; mesh.verts.len()];
            for m in models.iter() {
                for (_, i) in slots(m, id) {
                    pinned[i as usize] = true;
                }
            }
            // A lock can tuck behind the head or the ear on a turn.
            // Keep the whole face where the projection nearly collapses.
            for &t in &mesh.tris {
                let area = |points: &[DVec2]| {
                    let [a, b, c] = t.map(|j| points[j]);
                    (b - a).perp_dot(c - a)
                };
                let base = area(&mesh.verts);
                if poses.iter().any(|g| area(&g[id]) / base < 0.35) {
                    for i in t {
                        pinned[i] = true;
                    }
                }
            }
            let next = flow.relax(&mesh, pinned);
            let locator = Locator::new(&mesh.verts, &mesh.tris, 0.);
            let mut moves = Vec::new();
            for (i, &p) in next.iter().enumerate() {
                if p.distance_squared(mesh.verts[i]) < 1e-8 {
                    continue;
                }
                if let Some((face, weights)) = locator.find(p) {
                    moves.push(Slide {
                        i,
                        tri: mesh.tris[face],
                        weights,
                    });
                }
            }
            if !moves.is_empty() {
                apply(&mut trial, id, &mesh, &moves)?;
                edits.push((id, mesh, moves));
            }
        }
        if edits.is_empty() {
            return Ok(());
        }
        let moved = turns(&trial, ids())?;
        for (id, mesh, mut changes) in edits {
            // The enclosing warp may bend across a moved vertex. Compare
            // the same painted location on both meshes, in canvas pixels.
            changes.retain(|s| {
                poses.iter().zip(&moved).all(|(old, new)| {
                    let expected = s.interpolate(|i| old[id][i]);
                    expected.distance(new[id][s.i]) <= 0.32
                })
            });
            if !changes.is_empty() {
                for m in models.iter_mut() {
                    apply(m, id, &mesh, &changes)?;
                }
            }
        }
        Ok(())
    }
}

fn turns<'a>(
    model: &Model,
    ids: impl Iterator<Item = &'a NodeId> + Clone,
) -> Result<Vec<Geometry>> {
    let mut poses = Vec::new();
    let yaw = ParamId::new("head_yaw").map_err(ModelError::from)?;
    let pitch = ParamId::new("head_pitch").map_err(ModelError::from)?;
    if let (Some(y), Some(p)) = (model.param(&yaw), model.param(&pitch)) {
        for a in [y.min, y.default, y.max] {
            for b in [p.min, p.default, p.max] {
                poses.push(crate::rigmeasure::geometry(
                    model,
                    &[(&yaw, f64::from(a)), (&pitch, f64::from(b))],
                    ids.clone(),
                )?);
            }
        }
    }
    Ok(poses)
}

struct Slide {
    i: usize,
    tri: [usize; 3],
    weights: [f64; 3],
}

impl Slide {
    fn interpolate(&self, read: impl Fn(usize) -> DVec2) -> DVec2 {
        let [a, b, c] = self.tri.map(read);
        let [u, v, w] = self.weights;
        a * u + b * v + c * w
    }
}

fn apply(model: &mut Model, id: &NodeId, mesh: &PartMesh, changes: &[Slide]) -> Result<()> {
    let mut next = mesh.clone();
    for s in changes {
        next.verts[s.i] = s.interpolate(|i| mesh.verts[i]);
        next.uvs[s.i] = s.interpolate(|i| mesh.uvs[i]);
    }
    // Replacing the mesh clears its part slots. Every preset keeps the
    // same indices and all referenced vertices are immobile.
    let anchors = slots(model, id);
    model.set_node_mesh_with(id, crate::clm::mesh(&next), |_, _, offsets| {
        let mut updated = offsets.to_vec();
        let pairs = offsets.as_chunks::<2>().0;
        for s in changes {
            let d = s.interpolate(|i| Vec2::from(pairs[i]).as_dvec2());
            updated[2 * s.i..2 * s.i + 2].copy_from_slice(&d.as_vec2().to_array());
        }
        updated
    })?;
    for (slot, i) in anchors {
        model.slot_fill(id, &slot, i)?;
    }
    Ok(())
}

fn slots(model: &Model, id: &NodeId) -> Vec<(SlotId, u32)> {
    let Some(ModelNodeKind::Part(p)) = model.node(id).map(|n| &n.kind) else {
        return Vec::new();
    };
    p.slots()
        .iter()
        .filter_map(|s| Some((s.id().clone(), s.vertex()?)))
        .collect()
}

impl Flow {
    fn relax(&self, mesh: &PartMesh, mut pinned: Vec<bool>) -> Vec<DVec2> {
        let pts = &mesh.verts;
        let mut neighbours = vec![Vec::new(); pts.len()];
        // Limit travel both in canvas pixels and to less than half
        // the narrowest incident altitude. Even if only some slides
        // survive the pose check, no triangle can invert at rest.
        let mut radius = vec![4.6_f64; pts.len()];
        let mut border = HashSet::new();
        for &[a, b, c] in &mesh.tris {
            let altitude = (pts[b] - pts[a]).perp_dot(pts[c] - pts[a]).abs()
                / pts[a]
                    .distance(pts[b])
                    .max(pts[a].distance(pts[c]))
                    .max(pts[b].distance(pts[c]));
            for (i, j) in [(a, b), (b, c), (c, a)] {
                neighbours[i].push(j);
                radius[i] = radius[i].min(0.35 * altitude);
                if !border.remove(&(j, i)) {
                    border.insert((i, j));
                }
            }
        }
        for (i, j) in border {
            pinned[i] = true;
            pinned[j] = true;
        }
        let directions: Vec<_> = mesh.uvs.iter().map(|&uv| self.at(uv)).collect();
        let mut claimed = pinned;
        // A stroke gives an axis but no root-to-tip sign. Start at
        // its most coherent sample and trace both ways.
        let mut order: Vec<_> = directions
            .iter()
            .enumerate()
            .filter_map(|(i, d)| d.map(|(axis, strength)| (i, axis, strength)))
            .collect();
        order.sort_by(|a, b| b.2.total_cmp(&a.2));
        let mut links = Vec::new();
        for (i, axis, _) in order {
            if claimed[i] {
                continue;
            }
            claimed[i] = true;
            for mut d in [axis, -axis] {
                let mut current = i;
                let mut target = pts[i];
                loop {
                    let candidate = |&j: &usize| {
                        if claimed[j] {
                            return None;
                        }
                        let (mut v, _) = directions[j]?;
                        if v.dot(d) < 0. {
                            v = -v;
                        }
                        if d.dot(v) < 0.75 {
                            return None;
                        }
                        let tangent = (d + v).normalize();
                        let edge = pts[j] - pts[current];
                        if edge.dot(tangent) < 0.68 * edge.length() {
                            return None;
                        }
                        let to = pts[j] - target;
                        let offset = to - tangent * to.dot(tangent);
                        let score = offset.length() + 0.20 * edge.length();
                        Some((
                            score,
                            j,
                            v,
                            tangent,
                            pts[j] - offset.clamp_length_max(radius[j]),
                        ))
                    };
                    let best = neighbours[current]
                        .iter()
                        .filter_map(candidate)
                        .min_by(|a, b| a.0.total_cmp(&b.0));
                    let Some((_, j, v, tangent, q)) = best else {
                        break;
                    };
                    links.push((current, j, tangent));
                    claimed[j] = true;
                    target = q;
                    current = j;
                    d = v;
                }
            }
        }
        // Share the transverse error down the chain. A one-sided
        // projection would accumulate drift towards the tip.
        let mut positions = pts.clone();
        for _ in 0..5 {
            for &(i, j, axis) in &links {
                let edge = positions[j] - positions[i];
                let normal = edge - axis * edge.dot(axis);
                for (k, shift) in [(i, 0.5 * normal), (j, -0.5 * normal)] {
                    let delta = positions[k] + shift - pts[k];
                    positions[k] = pts[k] + delta.clamp_length_max(radius[k]);
                }
            }
        }
        positions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::fixture::{add_part, bend, deform, head, node, param};
    use crate::rig::layers::Rect;
    use crate::rigmeasure::{geometry, mesh};

    #[test]
    fn a_painted_line_supplies_a_tangent_in_model_space() {
        let layer = |image| Layer::new("fringe", [30., 4., 120., 120.], image);
        let stripes = Rgba8::from_fn(120, 240, |y, x| {
            let colour = (128. + 100. * ((x as f64 - y as f64) * 0.29).sin()) as u8;
            [colour, colour, colour, 255]
        });
        let sample = |image| Flow::new(&layer(image)).at(DVec2::splat(0.5));
        let (dir, confidence) = sample(stripes.clone()).unwrap();
        // Twice as many texels across as down. Model Y points up.
        assert!(dir.dot(dvec2(1., -2.).normalize()).abs() > 0.999 && confidence > 0.9);
        assert_eq!(sample(stripes.map(|&[r, g, b, _]| [r, g, b, 0])), None);
        assert_eq!(sample(Rgba8::new(120, 240, [100, 90, 80, 255])), None);
    }

    fn diagonal() -> Flow {
        Flow {
            paint: Grid::new(60, 60, true),
            texels: DVec2::splat(60.),
            field: Grid::new(16, 16, [0.91, -0.6, 1.09]),
            span: DVec2::splat(16.),
        }
    }

    #[test]
    fn a_lock_that_turns_edge_on_keeps_its_original_mesh() -> Result<()> {
        let mut model = head()?;
        let root = model.roots()[0].clone();
        let id = node("fringe")?;
        add_part(&mut model, "fringe", &root, Rect::new(0., 0., 60., 60.))?;
        let yaw = deform("head_yaw", "fringe")?;
        bend(&mut model, &yaw, &[0., 0.5, 1.], |i, p| {
            if i == 0 {
                dvec2(-0.9 * p.x, 0.)
            } else {
                DVec2::ZERO
            }
        })?;
        let original = mesh(&model, &id)?;
        HairFlow(vec![(id.clone(), diagonal())]).fit(&mut model, [])?;
        assert_eq!(mesh(&model, &id)?, original);
        Ok(())
    }

    fn shearing_lock() -> Result<(Model, Model, NodeId, SlotId)> {
        let mut model = head()?;
        let root = model.roots()[0].clone();
        let id = node("fringe")?;
        add_part(&mut model, "fringe", &root, Rect::new(0., 0., 60., 60.))?;
        let mut preset = model.clone();
        let slot = SlotId::new("spring").unwrap();
        preset.slot_add(&id, slot.clone())?;
        preset.slot_fill(&id, &slot, 24)?;
        let yaw = deform("head_yaw", "fringe")?;
        for (m, k) in [(&mut model, 0.1), (&mut preset, 0.2)] {
            bend(m, &yaw, &[0., 0.5, 1.], |i, p| {
                dvec2((i as f64 - 1.) * k * p.y, 0.)
            })?;
        }
        Ok((model, preset, id, slot))
    }

    #[test]
    fn a_shearing_lock_keeps_the_same_root_and_offsets_across_presets() -> Result<()> {
        let (mut model, mut preset, id, slot) = shearing_lock()?;
        let before = mesh(&model, &id)?;
        HairFlow(vec![(id.clone(), diagonal())]).fit(&mut model, [&mut preset])?;
        let after = mesh(&model, &id)?;
        assert_eq!(after, mesh(&preset, &id)?);
        assert!(after.verts.len() * 2 < before.verts.len());
        let anchors = slots(&preset, &id);
        assert_eq!(anchors.len(), 1);
        assert_eq!(anchors[0].0, slot);
        let pin = anchors[0].1 as usize;
        assert_eq!(after.verts[pin], before.verts[24]);
        assert_eq!(after.uvs[pin], before.uvs[24]);
        for (m, k) in [(&model, 0.1), (&preset, 0.2)] {
            let posed = geometry(m, &[(&param("head_yaw")?, 30.)], [&id])?;
            for (&p, &q) in after.verts.iter().zip(&posed[&id]) {
                assert!(q.distance(p + dvec2(k * p.y, 0.)) < 1e-4);
            }
        }
        Ok(())
    }

    #[test]
    fn rows_follow_strokes_with_a_shared_outline_and_spring_roots() -> Result<()> {
        let (mut model, mut preset, id, slot) = shearing_lock()?;
        let axis = dvec2(1., 0.3).normalize();
        let flow = diagonal();
        let before = mesh(&model, &id)?;
        HairFlow(vec![(id.clone(), flow)]).align(&mut [&mut model, &mut preset])?;
        let after = mesh(&model, &id)?;
        assert_eq!(after, mesh(&preset, &id)?);
        assert_eq!(before.tris, after.tris);
        assert_eq!(slots(&preset, &id), vec![(slot, 24)]);
        for (i, &p) in after.verts.iter().enumerate() {
            if i == 24 || matches!(i % 7, 0 | 6) || matches!(i / 7, 0 | 6) {
                assert_eq!(p, before.verts[i]);
            }
            assert!(p.distance(dvec2(after.uvs[i].x, 1. - after.uvs[i].y) * 60.) < 1e-5);
        }
        let row = |points: &[DVec2]| {
            points[8..13]
                .windows(2)
                .map(|w| (w[1] - w[0]).normalize().perp_dot(axis).abs())
                .sum::<f64>()
        };
        assert!(row(&after.verts) < 0.8 * row(&before.verts));
        for (m, k) in [(&model, 0.1), (&preset, 0.2)] {
            let posed = geometry(m, &[(&param("head_yaw")?, 30.)], [&id])?;
            for (&p, &q) in after.verts.iter().zip(&posed[&id]) {
                assert!(q.distance(p + dvec2(k * p.y, 0.)) < 1e-4);
            }
        }
        Ok(())
    }
}
