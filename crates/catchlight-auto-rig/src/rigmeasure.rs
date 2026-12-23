use std::collections::BTreeMap;

use catchlight_core::formats::clm::ClmIndices;
use catchlight_core::geometry::{EvaluatedGeometry, EvaluatedMesh};
use catchlight_core::{Model, ModelNodeKind, NodeId, ParamId, Puppet};
use glam::{DVec2, Vec2};

use crate::error::{Result, RigError};
use crate::grid::Grid;
use crate::ops::pil;
use crate::rig::parts::PartMesh;

pub type Geometry = BTreeMap<NodeId, Vec<DVec2>>;

fn finite(mesh: &EvaluatedMesh<'_>) -> Result<Vec<DVec2>> {
    let world: Vec<DVec2> = mesh
        .vertices()
        .map(|vertex| vertex.world.truncate().as_dvec2())
        .collect();
    if world.iter().all(|p| p.is_finite()) {
        Ok(world)
    } else {
        Err(RigError::Rig(format!("{} moves out of range", mesh.node())))
    }
}

pub fn geometry<'a>(
    model: &Model,
    pose: &[(&ParamId, f64)],
    nodes: impl IntoIterator<Item = &'a NodeId>,
) -> Result<Geometry> {
    let mut puppet = Puppet::new(model);
    puppet.set_motion_responses_enabled(false);
    for &(param, value) in pose {
        puppet.set_param_value(param, value as f32);
    }
    puppet.tick(model, 0.0);
    let evaluated = EvaluatedGeometry::new(model, &puppet)?;
    let mut out = Geometry::new();
    for node in nodes {
        let world = finite(&evaluated.mesh(node)?)?;
        if world.is_empty() {
            return Err(RigError::Rig(format!("{node} has no mesh")));
        }
        out.insert(node.clone(), world);
    }
    Ok(out)
}

pub fn mesh(model: &Model, node: &NodeId) -> Result<PartMesh> {
    let mesh = model.node_mesh(node);
    let mesh = mesh.ok_or_else(|| RigError::Rig(format!("{node} has no mesh")))?;
    let points = |flat: &[f32]| {
        let pairs = flat.as_chunks::<2>().0.iter();
        pairs.map(|&pair| Vec2::from(pair).as_dvec2()).collect()
    };
    let indices: Vec<usize> = match &mesh.indices {
        ClmIndices::U16(indices) => indices.iter().copied().map(usize::from).collect(),
        ClmIndices::U32(indices) => indices.iter().map(|&i| i as usize).collect(),
    };
    Ok(PartMesh {
        verts: points(&mesh.verts),
        uvs: points(&mesh.uvs),
        tris: indices.as_chunks().0.to_vec(),
    })
}

pub fn textured(model: &Model, part: &NodeId) -> Result<(PartMesh, Grid<u8>)> {
    let albedo = match model.node(part).map(|node| &node.kind) {
        Some(ModelNodeKind::Part(part)) => part.albedo(),
        _ => None,
    };
    let texture = albedo.and_then(|albedo| model.texture(albedo));
    let mesh = mesh(model, part)?;
    match texture {
        Some(texture) if mesh.uvs.len() == mesh.verts.len() => {
            Ok((mesh, pil::decode_rgba(&texture.data)?.alpha()))
        }
        _ => Err(RigError::Rig(format!("{part} has no texture"))),
    }
}
