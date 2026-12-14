use catchlight_core::formats::clm::{self, ClmMesh, ClmTexture, ClmTextureRef};
use catchlight_core::{
    BindingKey, BindingTarget, Model, ModelNodeKind, ModelTexture, MotionResponse, NodeId, ParamId,
};
use serde::{Deserialize, Serialize};

use super::{Result, encode, invalid};
use crate::BlobHash;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    X,
    Y,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Property {
    Opacity(NodeId),
    Translation(NodeId),
    Texture(NodeId),
    Mesh(NodeId),
    MotionResponse(NodeId),
    ParamRange(ParamId),
    /// One component of each vertex at a single authored binding key.
    Deform {
        node: NodeId,
        params: Vec<ParamId>,
        cell: [u32; 2],
        axis: Axis,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sample {
    Numbers(Vec<f32>),
    Texture(ClmTexture),
    Mesh(ClmMesh),
    MotionResponse(MotionResponse),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub property: Property,
    pub samples: Vec<Sample>,
}

fn deform(node: &NodeId, params: &[ParamId]) -> Result<BindingKey> {
    match params {
        [x] => Ok(BindingKey::new(
            x.clone(),
            node.clone(),
            BindingTarget::Deform,
        )),
        [x, y] => Ok(BindingKey::pair(
            x.clone(),
            y.clone(),
            node.clone(),
            BindingTarget::Deform,
        )),
        _ => Err(invalid("expected one or two binding parameters")),
    }
}

fn offsets<'a>(model: &'a Model, key: &BindingKey, cell: [u32; 2]) -> Result<&'a [f32]> {
    let values = model
        .binding(key)
        .and_then(|b| b.values().deform_cells())
        .and_then(|cells| cells.iter().find(|c| [c.x, c.y] == cell))
        .ok_or_else(|| invalid(format!("missing deform key {key:?} at {cell:?}")))?;
    Ok(&values.value)
}

pub(super) fn digest(value: &impl Serialize) -> Result<String> {
    Ok(BlobHash::of(&encode(value)?).to_string())
}

impl Property {
    pub fn capture(&self, model: &Model) -> Result<Sample> {
        let kind = |id: &NodeId| model.node(id).map(|n| &n.kind);
        let missing = || invalid(format!("missing or incompatible target {self:?}"));
        Ok(match self {
            Self::Opacity(id) => {
                let opacity = match kind(id) {
                    Some(ModelNodeKind::Part(p)) => p.opacity,
                    Some(ModelNodeKind::Composite(c)) => c.opacity,
                    _ => return Err(missing()),
                };
                Sample::Numbers(vec![opacity])
            }
            Self::Translation(id) => Sample::Numbers(
                model
                    .node(id)
                    .ok_or_else(missing)?
                    .properties
                    .transform
                    .translation[..2]
                    .to_vec(),
            ),
            Self::Mesh(id) => Sample::Mesh(model.node_mesh(id).ok_or_else(missing)?.clone()),
            Self::Texture(id) => {
                let Some(ModelNodeKind::Part(part)) = kind(id) else {
                    return Err(missing());
                };
                let tex = part.albedo().ok_or_else(missing)?;
                let t = model.texture(tex).ok_or_else(missing)?;
                Sample::Texture(ClmTexture {
                    id: tex.clone(),
                    encoding: t.encoding,
                    alpha: t.alpha,
                    data: t.data.to_vec(),
                })
            }
            Self::MotionResponse(id) => {
                let Some(ModelNodeKind::MotionResponse(r)) = kind(id) else {
                    return Err(missing());
                };
                Sample::MotionResponse(r.clone())
            }
            Self::ParamRange(id) => {
                let p = model.param(id).ok_or_else(missing)?;
                Sample::Numbers(vec![p.min, p.max])
            }
            Self::Deform {
                node,
                params,
                cell,
                axis,
            } => {
                let values = offsets(model, &deform(node, params)?, *cell)?;
                Sample::Numbers(
                    values
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|v| v[*axis as usize])
                        .collect(),
                )
            }
        })
    }

    pub(super) fn validate(&self, sample: &Sample) -> Result<()> {
        let ok = match (self, sample) {
            (Self::Mesh(_), Sample::Mesh(m)) => m
                .verts
                .iter()
                .chain(&m.uvs)
                .chain(&m.origin)
                .all(|v| v.is_finite()),
            (Self::Texture(_), Sample::Texture(t)) => !t.data.is_empty(),
            (Self::MotionResponse(_), Sample::MotionResponse(r)) => {
                r.period_s.is_finite()
                    && r.damping_ratio.is_finite()
                    && r.inputs.iter().all(|i| i.gain.is_finite())
            }
            (_, Sample::Numbers(v)) if v.iter().all(|x| x.is_finite()) => match self {
                Self::Opacity(_) => v.len() == 1 && (0.0..=1.0).contains(&v[0]),
                Self::ParamRange(_) => {
                    v.len() == 2 && catchlight_core::param_range_is_valid(v[0], v[1])
                }
                Self::Translation(_) => v.len() == 2,
                Self::Deform { node, params, .. } => {
                    deform(node, params)?;
                    !v.is_empty()
                }
                _ => false,
            },
            _ => false,
        };
        if ok {
            Ok(())
        } else {
            Err(invalid(format!("invalid sample for {self:?}")))
        }
    }

    // A key index only identifies the same edit while the axes and vertex
    // correspondence still match. Include rest positions to catch reordering.
    pub(super) fn structure(&self, model: &Model) -> Result<Option<String>> {
        match self {
            Self::Deform { node, params, .. } => {
                let key = deform(node, params)?;
                let binding = model
                    .binding(&key)
                    .ok_or_else(|| invalid("missing binding"))?;
                digest(&(
                    model.node_mesh(node),
                    binding.key_positions(),
                    binding.interpolate_mode(),
                ))
                .map(Some)
            }
            Self::Texture(node) => {
                digest(&model.node_mesh(node).map(|m| (&m.indices, &m.uvs))).map(Some)
            }
            _ => Ok(None),
        }
    }

    pub(super) fn write(&self, model: &mut Model, sample: &Sample) -> Result<()> {
        self.validate(sample)?;
        match (self, sample) {
            (Self::Opacity(id), Sample::Numbers(v)) => {
                model
                    .update_node_kind(id, |kind| match kind {
                        ModelNodeKind::Part(p) => p.opacity = v[0],
                        ModelNodeKind::Composite(c) => c.opacity = v[0],
                        _ => {}
                    })
                    .map_err(invalid)?;
            }
            (Self::Translation(id), Sample::Numbers(v)) => {
                model
                    .update_node(id, |props| {
                        props.transform.translation[..2].copy_from_slice(v);
                    })
                    .map_err(invalid)?;
            }
            (Self::ParamRange(id), Sample::Numbers(v)) => {
                model.set_param_range(id, v[0], v[1]).map_err(invalid)?;
            }
            (Self::MotionResponse(id), Sample::MotionResponse(r)) => {
                model.set_motion_response(id, r.clone()).map_err(invalid)?;
            }
            (
                Self::Deform {
                    node,
                    params,
                    cell,
                    axis,
                },
                Sample::Numbers(v),
            ) => {
                let key = deform(node, params)?;
                let mut current = offsets(model, &key, *cell)?.to_vec();
                if current.len() / 2 != v.len() {
                    return Err(invalid("deform sample has the wrong vertex count"));
                }
                for (pair, x) in current.as_chunks_mut::<2>().0.iter_mut().zip(v) {
                    pair[*axis as usize] = *x;
                }
                model
                    .set_deform_vertices(&key, *cell, current)
                    .map_err(invalid)?;
            }
            (Self::Mesh(id), Sample::Mesh(mesh)) => {
                let old = model.node_mesh(id).ok_or_else(|| invalid("missing mesh"))?;
                let slots = model.slots(id).unwrap_or_default().to_vec();
                if (old.indices != mesh.indices || old.vertex_count() != mesh.vertex_count())
                    && (slots.iter().any(|s| s.vertex().is_some())
                        || model
                            .bindings_of_node(id)
                            .any(|b| b.target() == BindingTarget::Deform))
                {
                    return Err(invalid("mesh change needs a mapping for bound vertices"));
                }
                model.set_node_mesh(id, mesh.clone()).map_err(invalid)?;
                for slot in slots {
                    if let Some(vertex) = slot.vertex() {
                        model.slot_fill(id, slot.id(), vertex).map_err(invalid)?;
                    }
                }
            }
            (Self::Texture(id), Sample::Texture(texture)) => replace_texture(model, id, texture)?,
            _ => return Err(invalid("incompatible sample")),
        }
        Ok(())
    }
}

// Albedos can be shared. Keep the source slot in the texture manifest when
// replacing its last use so a reset also restores byte-identical file order.
fn replace_texture(model: &mut Model, part: &NodeId, t: &ClmTexture) -> Result<()> {
    let dropped = model.texture_dropped_by_repointing(part, Some(&t.id));
    let position = dropped.and_then(|id| model.texture_ids().iter().position(|i| *i == id));
    let extensions = model.extensions().clone();
    if let Some(existing) = model.texture(&t.id) {
        if existing.data.as_ref() != t.data
            || existing.encoding != t.encoding
            || existing.alpha != t.alpha
        {
            return Err(invalid(format!(
                "texture {} already has different content",
                t.id
            )));
        }
        model
            .set_part_albedo(part, Some(t.id.clone()))
            .map_err(invalid)?;
    } else {
        let texture = ModelTexture {
            encoding: t.encoding,
            alpha: t.alpha,
            data: t.data.clone().into(),
        };
        model
            .add_texture_with_id(t.id.clone(), part, texture)
            .map_err(invalid)?;
        if let Some(at) = position
            && at + 1 < model.texture_ids().len()
        {
            let mut order = model.texture_ids().to_vec();
            order[at..].rotate_right(1);
            let textures = order
                .into_iter()
                .map(|id| {
                    let texture = model
                        .texture(&id)
                        .ok_or_else(|| invalid("missing texture"))?;
                    Ok(ClmTextureRef {
                        id,
                        encoding: texture.encoding,
                        alpha: texture.alpha,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let doc = model.to_clm_structure().map_err(invalid)?;
            let bytes = clm::encode_structure(&doc, &textures).map_err(invalid)?;
            let current = model.clone();
            model.replace_structure(
                &bytes,
                |id| current.texture(id).cloned(),
                |key| current.extensions().get(key)?.bytes().cloned(),
                None,
            )?;
        }
    }
    if &extensions != model.extensions() {
        return Err(invalid("replacement would remove an extension reference"));
    }
    Ok(())
}
