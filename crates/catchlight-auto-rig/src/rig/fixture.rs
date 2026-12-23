use catchlight_core::formats::clm::{ClmIndices, ClmMesh, TextureAlpha, TextureEncoding};
use catchlight_core::{
    BindingKey, BindingTarget, Model, ModelError, ModelMeshGroup, ModelNode, ModelNodeKind,
    ModelParam, ModelPart, ModelTexture, MotionResponse, Name, NodeId, ParamId, ResponseInput,
    ResponseSource, TexId,
};
use glam::{DVec2, dvec2};

use super::layers::Rect;
use super::material::{Track, bind};
use crate::error::{Result, RigError};
use crate::grid::Rgba8;
use crate::ops::pil::encode_png;
use crate::rigmeasure::{geometry, mesh, textured};

pub fn node(id: &str) -> Result<NodeId> {
    Ok(NodeId::new(id).map_err(ModelError::from)?)
}

pub fn param(id: &str) -> Result<ParamId> {
    Ok(ParamId::new(id).map_err(ModelError::from)?)
}

pub fn deform(output: &str, target: &str) -> Result<BindingKey> {
    let (output, target) = (param(output)?, node(target)?);
    Ok(BindingKey::new(output, target, BindingTarget::Deform))
}

pub(super) fn sheet(area: Rect, cells: usize) -> ClmMesh {
    let side = cells + 1;
    let (mut verts, mut uvs, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for row in 0..side {
        for column in 0..side {
            let uv = dvec2(column as f64, row as f64) / cells as f64;
            let at = dvec2(area.x0 + uv.x * area.w(), area.y1 - uv.y * area.h());
            verts.extend(at.as_vec2().to_array());
            uvs.extend(uv.as_vec2().to_array());
        }
    }
    for row in 0..cells {
        for column in 0..cells {
            let at = (row * side + column) as u16;
            let below = at + side as u16;
            indices.extend([at, at + 1, below, at + 1, below + 1, below]);
        }
    }
    ClmMesh {
        verts,
        uvs,
        indices: ClmIndices::U16(indices),
        origin: [0.0; 2],
    }
}

pub fn add_param(model: &mut Model, id: &str, limit: f32) -> Result<()> {
    let row = ModelParam::new(Name::truncated(id), -limit, limit, 0.0);
    Ok(model.add_param_with_id(param(id)?, row)?)
}

pub fn add_part(model: &mut Model, id: &str, parent: &NodeId, area: Rect) -> Result<()> {
    let part = ModelNodeKind::Part(ModelPart::new(sheet(area, 6)));
    model.add_node_with_id(node(id)?, parent, ModelNode::new(id, part))?;
    let texture = ModelTexture {
        encoding: TextureEncoding::Png,
        alpha: TextureAlpha::Straight,
        data: encode_png(&Rgba8::new(24, 24, [90, 60, 40, 255]))?.into(),
    };
    let albedo = TexId::new(format!("tex-{id}")).map_err(ModelError::from)?;
    Ok(model.add_texture_with_id(albedo, &node(id)?, texture)?)
}

pub fn bend(
    model: &mut Model,
    key: &BindingKey,
    positions: &[f32],
    offset: impl Fn(usize, DVec2) -> DVec2,
) -> Result<()> {
    let points = mesh(model, &key.node)?.verts;
    model.add_binding_with_positions(key, vec![positions.to_vec()])?;
    for x in 0..positions.len() {
        let offsets = points.iter().map(|&p| offset(x, p).as_vec2().to_array());
        model.set_deform_vertices(key, [x as u32, 0], offsets.flatten().collect())?;
    }
    Ok(())
}

pub fn respond(model: &mut Model, parent: &str, output: &str, gain: f32) -> Result<NodeId> {
    let id = node(&format!("motion/{output}"))?;
    let source = ResponseSource::PoseParam {
        param: param("head_yaw")?,
    };
    let response = MotionResponse {
        inputs: vec![ResponseInput { source, gain }],
        period_s: 0.4,
        damping_ratio: 0.5,
        output_param: Some(param(output)?),
    };
    let response = ModelNode::new(output, ModelNodeKind::MotionResponse(response));
    model.add_node_with_id(id.clone(), &node(parent)?, response)?;
    Ok(id)
}

pub fn head() -> Result<Model> {
    let mut model = Model::new();
    let root = model.roots()[0].clone();
    for id in ["head_yaw", "head_pitch", "head_roll"] {
        add_param(&mut model, id, 30.0)?;
    }
    add_param(&mut model, "body_pitch", 10.0)?;
    add_param(&mut model, "hair_root_z", 1.0)?;
    add_part(
        &mut model,
        "face",
        &root,
        Rect::new(-50.0, -60.0, 50.0, 60.0),
    )?;
    Ok(model)
}

pub fn hair(squash: f64, gain: f32) -> Result<Model> {
    let mut model = head()?;
    let root = model.roots()[0].clone();
    let area = Rect::new(-60.0, 0.0, 60.0, 100.0);
    let group = ModelNodeKind::MeshGroup(ModelMeshGroup::new(sheet(area, 6)));
    let id = node("mg-hair")?;
    model.add_node_with_id(id.clone(), &root, ModelNode::new("hair", group))?;
    add_part(&mut model, "fringe", &id, area)?;
    for output in ["front_hair_lift", "front_hair_strand"] {
        add_param(&mut model, output, 1.0)?;
        respond(&mut model, "mg-hair", output, gain)?;
    }
    let sides = |x: usize| x as f64 - 1.0;
    let lift = deform("front_hair_lift", "mg-hair")?;
    bend(&mut model, &lift, &[0.0, 0.5, 1.0], |x, p| {
        dvec2(0.0, sides(x) * 0.02 * (100.0 - p.y))
    })?;
    let strand = deform("front_hair_strand", "mg-hair")?;
    bend(&mut model, &strand, &[0.0, 0.5, 1.0], |x, p| {
        dvec2(0.0, sides(x) * squash * (100.0 - p.y))
    })?;
    Ok(model)
}

/// Points on the parts whose ids start with a stem, each on the front one
/// that is painted there.
#[derive(Debug)]
pub struct Points(Vec<(NodeId, Track)>);

impl Points {
    pub fn on(model: &Model, stem: &str, points: &[DVec2]) -> Result<Self> {
        let order = |id: &NodeId| model.node(id).map_or(0.0, |node| node.properties.z_order);
        let own = |id: &NodeId| id.as_str().starts_with(stem) && textured(model, id).is_ok();
        let mut parts = model.nodes_in_order();
        parts.retain(own);
        parts.sort_by(|a, b| order(b).total_cmp(&order(a)));
        let rest = geometry(model, &[], &parts)?;
        let found = points.iter().map(|&p| {
            let painted = |id: &NodeId| {
                let (mesh, alpha) = textured(model, id).ok()?;
                let track = bind(&rest[id], &mesh.tris, &[p]);
                let texel =
                    track.evaluate(&mesh.uvs)[0]? * dvec2(alpha.w() as f64, alpha.h() as f64);
                let at = (
                    (texel.y as usize).min(alpha.h() - 1),
                    (texel.x as usize).min(alpha.w() - 1),
                );
                (alpha[at] > 127).then_some((id.clone(), track))
            };
            let found = parts.iter().find_map(painted);
            found.ok_or_else(|| RigError::Rig(format!("no {stem} is painted at {p}")))
        });
        Ok(Self(found.collect::<Result<_>>()?))
    }

    /// Where `pose` takes them.
    pub fn posed(&self, model: &Model, pose: &[(&ParamId, f64)]) -> Result<Vec<DVec2>> {
        let posed = geometry(model, pose, self.0.iter().map(|(id, _)| id))?;
        let at = |(id, track): &(NodeId, Track)| track.evaluate(&posed[id])[0];
        Ok(self.0.iter().filter_map(at).collect())
    }
}
