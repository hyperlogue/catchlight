//! CPU picking against the deformed puppet.
//!
//! Uses the puppet's own transforms, never a copy, so a click hits what the
//! last frame drew.

use catchlight_core::Vec2;
use catchlight_core::{MeshIndices, Model, NodeKind, PartData, Puppet};

/// Front-most first: higher cumulative z order renders in front; ties go to
/// the later-drawn node.
pub fn pick_all(model: &Model, puppet: &Puppet, world: Vec2) -> Vec<u32> {
    let transforms = puppet.transforms();
    let mut hits: Vec<(f32, usize, u32)> = Vec::new();
    let mut visit = 0usize;
    // (id, parent cumulative z); children pushed in reverse for draw order.
    let mut stack = vec![(puppet.root(), 0.0f32)];
    while let Some((id, parent_z)) = stack.pop() {
        let Some(node) = puppet.get(id) else { continue };
        if !node.enabled {
            continue;
        }
        let z = parent_z + node.z_order;
        visit += 1;
        match &node.kind {
            NodeKind::Composite(c) if c.blend_mode.hides_at(c.opacity) => continue,
            NodeKind::Part(p) => {
                let missing = p
                    .albedo_texture
                    .is_none_or(|t| t.0 as usize >= model.texture_ids().len());
                if !p.blend_mode.hides_at(p.opacity)
                    && !missing
                    && part_contains(p, &transforms.get(id), world)
                {
                    hits.push((z, visit, id.0));
                }
            }
            _ => {}
        }
        let children = puppet.tree().get_children(id);
        for c in children.into_iter().rev() {
            stack.push((c, z));
        }
    }
    // total_cmp, not partial_cmp: a NaN z_order (a degenerate ZOrder binding, a
    // non-finite response output) makes the partial_cmp form non-transitive,
    // which sort_by can detect and panic on.
    hits.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    hits.into_iter().map(|(_, _, id)| id).collect()
}

/// Matches the GPU: `v - origin + deform`, then the node matrix.
#[must_use]
pub fn part_world_vertex(p: &PartData, m: &catchlight_core::Mat4, i: usize) -> Vec2 {
    let v = p.mesh.vertices[i] - p.mesh.origin
        + p.deform_stack
            .combined()
            .get(i)
            .copied()
            .unwrap_or(Vec2::ZERO);
    m.transform_point3(catchlight_core::Vec3::new(v.x, v.y, 0.0))
        .truncate()
}

fn part_contains(p: &PartData, m: &catchlight_core::Mat4, world: Vec2) -> bool {
    let n = p.mesh.vertices.len();
    let tri_hit = |a: usize, b: usize, c: usize| -> bool {
        if a >= n || b >= n || c >= n {
            return false;
        }
        point_in_triangle(
            world,
            part_world_vertex(p, m, a),
            part_world_vertex(p, m, b),
            part_world_vertex(p, m, c),
        )
    };
    match &p.mesh.indices {
        MeshIndices::U16(ix) => ix
            .as_chunks::<3>()
            .0
            .iter()
            .any(|t| tri_hit(t[0] as usize, t[1] as usize, t[2] as usize)),
        MeshIndices::U32(ix) => ix
            .as_chunks::<3>()
            .0
            .iter()
            .any(|t| tri_hit(t[0] as usize, t[1] as usize, t[2] as usize)),
    }
}

fn point_in_triangle(p: Vec2, a: Vec2, b: Vec2, c: Vec2) -> bool {
    // A zero-area triangle makes all three cross products 0 for every p, so
    // without this guard a collapsed triangle "contains" the whole plane and
    // swallows every click.
    if cross(b - a, c - a).abs() <= f32::EPSILON {
        return false;
    }
    let d1 = cross(p - a, b - a);
    let d2 = cross(p - b, c - b);
    let d3 = cross(p - c, a - c);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

#[must_use]
pub fn world_bounds(puppet: &Puppet, roots: &[u32]) -> Option<(Vec2, Vec2)> {
    let transforms = puppet.transforms();
    let mut min = Vec2::splat(f32::INFINITY);
    let mut max = Vec2::splat(f32::NEG_INFINITY);
    let mut any = false;
    for &root in roots {
        let mut stack = vec![catchlight_core::NodeIdx(root)];
        while let Some(id) = stack.pop() {
            if let Some(node) = puppet.get(id)
                && let NodeKind::Part(p) = &node.kind
            {
                let m = transforms.get(id);
                for i in 0..p.mesh.vertices.len() {
                    let w = part_world_vertex(p, &m, i);
                    min = min.min(w);
                    max = max.max(w);
                    any = true;
                }
            }
            stack.extend(puppet.tree().get_children(id));
        }
    }
    any.then_some((min, max))
}

#[cfg(test)]
mod tests {
    use super::*;
    use catchlight_core::formats::clm::{ClmIndices, ClmMesh, TextureAlpha, TextureEncoding};
    use catchlight_core::{
        BindingKey, BindingTarget, Mesh, ModelComposite, ModelNode, ModelNodeKind, ModelParam,
        ModelPart, ModelTexture, Name, NodeId, ParamId, ScalarTarget, SeededHex, TexId,
    };

    /// The texture is never decoded here (a part is culled by whether its
    /// albedo slot resolves), so its bytes are a placeholder.
    struct Fixture {
        model: Model,
        hex: SeededHex,
        tex: Option<TexId>,
        root: NodeId,
    }

    impl Fixture {
        fn new() -> Self {
            let model = Model::new();
            let hex = SeededHex::new(7);
            let root = model.root().expect("a fresh model has one root").clone();
            Self {
                model,
                hex,
                tex: None,
                root,
            }
        }

        fn part(&mut self, parent: &NodeId, origin: Vec2, z_order: f32) -> NodeId {
            let mesh = Mesh::new(
                vec![
                    Vec2::new(-1.0, -1.0) + origin,
                    Vec2::new(1.0, -1.0) + origin,
                    Vec2::new(0.0, 1.0) + origin,
                ],
                vec![Vec2::ZERO; 3],
                MeshIndices::U16(vec![0, 1, 2]),
                origin,
            );
            let clm = ClmMesh {
                verts: mesh.vertices.iter().flat_map(|v| [v.x, v.y]).collect(),
                uvs: mesh.uvs.iter().flat_map(|v| [v.x, v.y]).collect(),
                indices: ClmIndices::U16(vec![0, 1, 2]),
                origin: [origin.x, origin.y],
            };
            let mut node = ModelNode::new("part", ModelNodeKind::Part(ModelPart::new(clm)));
            node.properties.z_order = z_order;
            let id = self
                .model
                .add_node(parent, node, &mut self.hex)
                .expect("add part");
            match &self.tex {
                Some(tex) => self
                    .model
                    .set_part_albedo(&id, Some(tex.clone()))
                    .expect("albedo"),
                None => {
                    let tex = self
                        .model
                        .add_texture(
                            &id,
                            ModelTexture {
                                encoding: TextureEncoding::Png,
                                alpha: TextureAlpha::Straight,
                                data: [][..].into(),
                            },
                            &mut self.hex,
                        )
                        .expect("add texture");
                    self.tex = Some(tex);
                }
            }
            id
        }

        fn composite(&mut self, opacity: f32) -> NodeId {
            let mut composite = ModelComposite::new();
            composite.opacity = opacity;
            let node = ModelNode::new("composite", ModelNodeKind::Composite(composite));
            self.model
                .add_node(&self.root.clone(), node, &mut self.hex)
                .expect("add composite")
        }

        fn puppet(&self) -> Puppet {
            let mut puppet = Puppet::new(&self.model);
            puppet.compute_transforms();
            puppet
        }
    }

    fn slot(puppet: &Puppet, id: &NodeId) -> u32 {
        puppet.node_idx(id).expect("node is in the arena").0
    }

    #[test]
    fn opacity_zero_composite_does_not_hit_children() {
        let mut fixture = Fixture::new();
        let comp = fixture.composite(0.0);
        fixture.part(&comp, Vec2::ZERO, 0.0);
        let puppet = fixture.puppet();
        assert!(
            pick_all(&fixture.model, &puppet, Vec2::ZERO).is_empty(),
            "culled composite children must not steal clicks"
        );
    }

    #[test]
    fn pick_uses_origin_shifted_vertices() {
        let mut fixture = Fixture::new();
        let origin = Vec2::new(10.0, 0.0);
        let root = fixture.root.clone();
        fixture.part(&root, origin, 0.0);
        let puppet = fixture.puppet();
        assert_eq!(
            pick_all(&fixture.model, &puppet, Vec2::ZERO).len(),
            1,
            "GPU draws v - origin; a click at local 0 must hit"
        );
        assert!(
            pick_all(&fixture.model, &puppet, origin).is_empty(),
            "unshifted verts would hit here and miss the pixels"
        );
    }

    #[test]
    fn pick_prefers_higher_z_and_later_equal_z_nodes() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        let behind = fixture.part(&root, Vec2::ZERO, -1.0);
        let first_front = fixture.part(&root, Vec2::ZERO, 2.0);
        let last_front = fixture.part(&root, Vec2::ZERO, 2.0);
        let puppet = fixture.puppet();

        assert_eq!(
            pick_all(&fixture.model, &puppet, Vec2::ZERO),
            vec![
                slot(&puppet, &last_front),
                slot(&puppet, &first_front),
                slot(&puppet, &behind),
            ],
            "front-most first; equal z resolves to the later-drawn node",
        );
    }

    #[test]
    fn a_part_the_pose_fades_out_does_not_hit_until_the_pose_shows_it() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        let behind = fixture.part(&root, Vec2::ZERO, 0.0);
        let front = fixture.part(&root, Vec2::ZERO, 1.0);
        let fade = ParamId::new("fade").expect("id");
        fixture
            .model
            .add_param_with_id(
                fade.clone(),
                ModelParam::new(Name::truncated("Fade"), 0.0, 1.0, 0.0),
            )
            .expect("param");
        let opacity = BindingKey::new(
            fade.clone(),
            front.clone(),
            BindingTarget::Scalar(ScalarTarget::Opacity),
        );
        // A fade-out often leaves a residue like this rather than zero.
        fixture
            .model
            .set_binding_key(&opacity, [0, 0], 3.6e-8)
            .expect("key");
        fixture
            .model
            .set_binding_key(&opacity, [1, 0], 1.0)
            .expect("key");
        let mut puppet = fixture.puppet();
        puppet.tick(&fixture.model, 0.0);
        let front_opacity = puppet.opacity(puppet.node_idx(&front).expect("front"));
        assert!(
            front_opacity.is_some_and(|o| o > 0.0 && o < 1e-6),
            "{front_opacity:?}"
        );
        assert_eq!(
            pick_all(&fixture.model, &puppet, Vec2::ZERO),
            vec![slot(&puppet, &behind)],
            "the faded part in front is skipped"
        );

        puppet.set_param_value(&fade, 1.0);
        puppet.tick(&fixture.model, 0.0);
        assert_eq!(
            pick_all(&fixture.model, &puppet, Vec2::ZERO),
            vec![slot(&puppet, &front), slot(&puppet, &behind)],
            "shown again, it is front-most"
        );
    }
}
