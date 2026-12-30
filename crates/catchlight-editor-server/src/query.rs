//! The reads a replica can answer: [`CommandKind::ReplicaQuery`].
//!
//! `Editor::dispatch` routes its `ReplicaQuery` arms here too, so there is one
//! implementation. Anything outside [`COMMAND_KINDS`]'s `ReplicaQuery` set is
//! [`ErrorCode::BadRequest`], never a panic: a replica is fed by an untrusted
//! page.

mod geometry;
mod structure;

use catchlight_core::formats::clm::extension_hash;
use catchlight_core::{
    ExtensionValue, Model, ModelBinding, ModelError, ModelNode, ModelNodeKind, ModelWeld,
};
use catchlight_editor_protocol::*;

use crate::EditorError;
use crate::ops::{binding_key, image_dims};

/// The one conversion, so a listing and a get agree and the hash matches what
/// the structure feed carries.
pub fn extension_value_info(value: &ExtensionValue) -> ExtensionValueInfo {
    match value {
        ExtensionValue::Json(json) => ExtensionValueInfo::Json {
            value: json.clone(),
        },
        ExtensionValue::Bytes(data) => ExtensionValueInfo::Bytes {
            size: data.len() as u32,
            hash: extension_hash(data),
        },
        ExtensionValue::Maintained(raw) => ExtensionValueInfo::Maintained {
            version: raw.version,
            refs: raw.refs.iter().map(ExtensionRef::from).collect(),
            value: raw.payload.json().cloned(),
            size: raw.payload.bytes().map(|data| data.len() as u32),
            hash: raw.payload.bytes().map(|data| extension_hash(data)),
        },
    }
}

/// Any other command is [`ErrorCode::BadRequest`] naming the tag, never a panic.
pub fn replica_query(model: &Model, command: &Command) -> Result<ResponseBody, EditorError> {
    // No editor has done so where a replica is all there is.
    crate::lifecycle::register_official_extensions()?;
    let body = answer(model, command, true)?;
    check_reply_size(&body)?;
    Ok(body)
}

/// [`replica_query`] for a caller in the host's own process, which never
/// serialises the reply, so it skips the reply-size cap that would cost a
/// serialisation to check. The item-count caps still apply.
pub fn model_query(model: &Model, command: &Command) -> Result<ResponseBody, EditorError> {
    answer(model, command, false)
}

fn answer(model: &Model, command: &Command, capped: bool) -> Result<ResponseBody, EditorError> {
    match command {
        Command::MeshGet { node, .. } => {
            let mesh = model.node_mesh(node).ok_or_else(|| {
                if model.node(node).is_some() {
                    EditorError::BadTarget("node has no mesh".into())
                } else {
                    EditorError::NoNode(node.clone())
                }
            })?;
            check_count("mesh_vertices", mesh.vertex_count(), MAX_QUERY_ITEMS)?;
            check_count("mesh_triangles", mesh.triangle_count(), MAX_QUERY_ITEMS)?;
            Ok(ResponseBody::MeshInfo {
                node: node.clone(),
                mesh: mesh_info(mesh),
            })
        }
        Command::ModelGet { node, detail, .. } => {
            let mut structure = model.to_clm_structure()?;
            if let Some(node) = node {
                if model.node(node).is_none() {
                    return Err(EditorError::NoNode(node.clone()));
                }
                structure::keep_subtree(&mut structure, node);
            }
            let mut value = serde_json::to_value(&structure)
                .map_err(|e| EditorError::BadTarget(e.to_string()))?;
            if !detail {
                structure::summarize(&mut value);
            }
            if capped {
                crate::limits::json_size(&value, "reply_bytes", MAX_QUERY_BYTES).map_err(
                    |e| match (e, detail) {
                        (EditorError::Limit { .. }, true) => EditorError::BadRequest(
                            "the structure with every mesh and offset is over the reply limit; \
                             ask for one node's subtree at a time"
                                .into(),
                        ),
                        (e, _) => e,
                    },
                )?;
            }
            let textures = model
                .texture_ids()
                .iter()
                .filter_map(|id| {
                    model.texture(id).map(|t| ModelTextureHeader {
                        id: id.clone(),
                        encoding: t.encoding.into(),
                        alpha: t.alpha.into(),
                    })
                })
                .collect();
            Ok(ResponseBody::ModelStructure {
                structure: value,
                textures,
                detail: *detail,
            })
        }
        Command::GeometryGet { .. } => geometry::sample(model, command),
        Command::BindingCellsGet { .. } => binding_cells(model, command),
        Command::Check { .. } => Ok(ResponseBody::Warnings {
            warnings: model.check().into_iter().map(|w| w.message).collect(),
        }),
        Command::NodeTree { .. } => {
            // Unreachable for a session, but `Fragment` says so on the wire.
            let root = model.root().ok_or(ModelError::Fragment)?;
            Ok(ResponseBody::Tree {
                root: build_tree(model, root),
            })
        }
        Command::NodeInfo { node, .. } => {
            let n = model
                .node(node)
                .ok_or_else(|| EditorError::NoNode(node.clone()))?;
            Ok(ResponseBody::NodeInfo {
                node: Box::new(node_info(node, n)),
            })
        }
        Command::Extensions { .. } => Ok(ResponseBody::Extensions {
            extensions: model
                .extensions()
                .iter()
                .map(|(key, value)| ExtensionInfo {
                    key: key.clone(),
                    value: extension_value_info(value),
                })
                .collect(),
        }),
        Command::ExtensionWarnings { .. } => Ok(crate::official::extension_warnings(model)),
        Command::SceneGet { .. } => crate::casts::read(model),
        Command::HumanoidGet { .. } => crate::official::humanoid_get(model),
        Command::ExpressionList { .. } => crate::official::expression_list(model),
        Command::ClipList { .. } => crate::official::clip_list(model),
        Command::TextureList { .. } => Ok(ResponseBody::Textures {
            textures: model
                .texture_ids()
                .iter()
                .filter_map(|tid| model.texture(tid).map(|t| texture_info(tid, t)))
                .collect(),
        }),
        Command::ParamList { .. } => Ok(ResponseBody::Params {
            params: param_infos(model),
        }),
        Command::BindingList { node, .. } => {
            // A gone node is `no_node`, not an empty list: a selection can
            // outlive its node, and "no bindings" would be a lie.
            if model.node(node).is_none() {
                return Err(EditorError::NoNode(node.clone()));
            }
            Ok(ResponseBody::Bindings {
                bindings: model
                    .bindings_of_node(node)
                    .map(|b| binding_info(model, b))
                    .collect::<Result<Vec<_>, _>>()?,
            })
        }
        Command::Slots { node, .. } => {
            let slots = model.slots(node).ok_or_else(|| match model.node(node) {
                Some(_) => EditorError::Edit(ModelError::NotAPart),
                None => EditorError::NoNode(node.clone()),
            })?;
            Ok(ResponseBody::Slots {
                slots: slots.iter().map(slot_info).collect(),
            })
        }
        Command::Welds { .. } => Ok(ResponseBody::Welds {
            welds: model.welds().iter().map(weld_info).collect(),
        }),
        other => Err(EditorError::BadRequest(format!(
            "{} is not a model-only query",
            other.tag()
        ))),
    }
}

/// `rev` is the replica's own revision; the model does not carry one.
pub fn replica_reply(model: &Model, rev: u64, request: Request) -> Reply {
    let answer = crate::limits::json_size(
        &request,
        "request_bytes",
        crate::limits::MAX_REQUEST_JSON_BYTES,
    )
    .and_then(|()| check_revision(&request.command, rev))
    .and_then(|()| replica_query(model, &request.command));
    match answer {
        Ok(body) => Reply::Ok {
            id: request.id,
            rev: Some(rev),
            body,
        },
        Err(e) => Reply::Err {
            id: request.id,
            code: e.code(),
            message: e.to_string(),
            op_index: None,
            limit: e.limit_info(),
        },
    }
}

/// Reply payload budget shared by server and synchronous browser replica reads.
pub const MAX_QUERY_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_QUERY_ITEMS: usize = 262_144;

pub fn check_revision(command: &Command, rev: u64) -> Result<(), EditorError> {
    let expected = match command {
        Command::MeshGet { if_rev, .. }
        | Command::ModelGet { if_rev, .. }
        | Command::GeometryGet { if_rev, .. }
        | Command::BindingCellsGet { if_rev, .. } => *if_rev,
        _ => None,
    };
    if expected.is_some_and(|wanted| wanted != rev) {
        Err(EditorError::RevisionConflict)
    } else {
        Ok(())
    }
}

const fn check_count(
    resource: &'static str,
    requested: usize,
    maximum: usize,
) -> Result<(), EditorError> {
    if requested > maximum {
        Err(EditorError::Limit {
            resource,
            requested: requested as u64,
            limit: maximum as u64,
        })
    } else {
        Ok(())
    }
}

fn check_reply_size(body: &ResponseBody) -> Result<(), EditorError> {
    crate::limits::json_size(body, "reply_bytes", MAX_QUERY_BYTES)
}

fn page(range: Option<IndexRange>, len: usize) -> Result<IndexRange, EditorError> {
    let range = range.unwrap_or(IndexRange {
        start: 0,
        count: len as u32,
    });
    let end = u64::from(range.start) + u64::from(range.count);
    if end > len as u64 {
        return Err(EditorError::BadRequest(
            "range exceeds authored array".into(),
        ));
    }
    check_count("range_items", range.count as usize, MAX_QUERY_ITEMS)?;
    Ok(range)
}

fn binding_cells(model: &Model, command: &Command) -> Result<ResponseBody, EditorError> {
    let Command::BindingCellsGet {
        node,
        params,
        target,
        cells,
        include_derived,
        vertices,
        ..
    } = command
    else {
        unreachable!()
    };
    let key = binding_key(params.clone(), node.clone(), *target)?;
    let binding = model.binding(&key).ok_or(ModelError::UnknownBinding)?;
    crate::edit::validate_cells(model, &key, cells.iter().copied(), cells.len())?;
    let (width, height) = model.binding_grid(&key)?;
    let vertex_count = if *target == BindingTarget::Deform {
        Some(
            model
                .node_mesh(node)
                .ok_or(ModelError::NotMeshed)?
                .vertex_count() as u32,
        )
    } else {
        None
    };
    if vertex_count.is_none() && vertices.is_some() {
        return Err(EditorError::BadRequest(
            "vertices only applies to deform cells".into(),
        ));
    }
    let range = vertex_count
        .map(|n| page(*vertices, n as usize))
        .transpose()?;
    // Bound the combined page before allocating per-cell arrays.
    if let Some(range) = range {
        check_count(
            "cell_vertices",
            cells.len().saturating_mul(range.count as usize),
            MAX_QUERY_ITEMS,
        )?;
    }
    let scalars: std::collections::HashMap<_, _> = binding
        .values()
        .scalar_cells()
        .unwrap_or_default()
        .iter()
        .map(|entry| ([entry.x, entry.y], entry.value))
        .collect();
    let deforms: std::collections::HashMap<_, _> = binding
        .values()
        .deform_cells()
        .unwrap_or_default()
        .iter()
        .map(|entry| ([entry.x, entry.y], entry.value.as_slice()))
        .collect();
    // A derived hole fills the grid over this vertex page, so bound cumulative
    // fill work as well as returned vertices.
    if *include_derived
        && !deforms.is_empty()
        && let Some(range) = range
    {
        let holes = cells
            .iter()
            .filter(|cell| !deforms.contains_key(*cell))
            .count();
        let work = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(range.count as usize)
            .saturating_mul(holes);
        check_count("derived_cell_vertices", work, MAX_QUERY_ITEMS)?;
    }
    let offsets = |flat: &[f32]| -> BindingCellValue {
        let range = range.unwrap_or(IndexRange { start: 0, count: 0 });
        BindingCellValue::Offsets(
            flat.as_chunks::<2>()
                .0
                .iter()
                .skip(range.start as usize)
                .take(range.count as usize)
                .copied()
                .collect(),
        )
    };
    let mut result = Vec::with_capacity(cells.len());
    for &cell in cells {
        let value = scalars
            .get(&cell)
            .copied()
            .map(BindingCellValue::Scalar)
            .or_else(|| deforms.get(&cell).map(|flat| offsets(flat)));
        let derived = if *include_derived {
            Some(if let Some(authored) = &value {
                authored.clone()
            } else if let Some(range) = range {
                let start = range.start as usize;
                let flat =
                    model.deform_value_at_range(&key, cell, start..start + range.count as usize)?;
                BindingCellValue::Offsets(flat.as_chunks::<2>().0.to_vec())
            } else {
                BindingCellValue::Scalar(model.scalar_value_at(&key, cell)?)
            })
        } else {
            None
        };
        if let Some(derived) = &derived {
            let finite = match derived {
                BindingCellValue::Scalar(value) => value.is_finite(),
                BindingCellValue::Offsets(values) => {
                    values.iter().flatten().all(|value| value.is_finite())
                }
            };
            if !finite {
                return Err(EditorError::BadTarget(
                    "nonfinite derived binding value".into(),
                ));
            }
        }
        result.push(BindingCellRead {
            cell,
            authored: value.is_some(),
            value,
            derived,
        });
    }
    Ok(ResponseBody::BindingCells {
        node: node.clone(),
        params: params.clone(),
        target: *target,
        width,
        height,
        interpolate: binding.interpolate_mode().into(),
        vertex_count,
        vertices: range,
        cells: result,
    })
}

/// A missing node reads as an empty group so a reply keeps its shape.
pub fn build_tree(model: &Model, id: &NodeId) -> TreeNode {
    let (name, kind, z_order, enabled, children) = match model.node(id) {
        Some(n) => (
            n.properties.name.to_string(),
            NodeKind::of(&n.kind),
            n.properties.z_order,
            n.properties.enabled,
            n.children(),
        ),
        None => (String::new(), NodeKind::Group, 0.0, true, &[][..]),
    };
    TreeNode {
        id: id.clone(),
        name,
        kind,
        z_order,
        enabled,
        children: children.iter().map(|c| build_tree(model, c)).collect(),
    }
}

/// A field the node's kind does not carry stays `None`, matching what
/// `apply_patch` keeps, so the reply round-trips through `node_set`.
fn node_info(id: &NodeId, node: &ModelNode) -> NodeInfo {
    // Undrawn kinds report no colour rather than a default a patch would then
    // write back.
    let (opacity, blend_mode, tint, screen_tint, mask_threshold) = match &node.kind {
        ModelNodeKind::Part(p) => (
            Some(p.opacity),
            Some(p.blend_mode.into()),
            Some(p.tint),
            Some(p.screen_tint),
            Some(p.mask_threshold),
        ),
        ModelNodeKind::Composite(c) => (
            Some(c.opacity),
            Some(c.blend_mode.into()),
            Some(c.tint),
            Some(c.screen_tint),
            Some(c.mask_threshold),
        ),
        _ => (None, None, None, None, None),
    };
    let mg_translate_children = match &node.kind {
        ModelNodeKind::MeshGroup(mg) => Some(mg.translate_children),
        _ => None,
    };
    // An empty mesh reads as 0; a kind that cannot hold one reads as absent.
    let (vertex_count, triangle_count) = match node.mesh() {
        Some(mesh) => (
            Some(mesh.vertex_count() as u32),
            Some(mesh.triangle_count() as u32),
        ),
        None => (None, None),
    };
    NodeInfo {
        masks: match &node.kind {
            ModelNodeKind::Part(p) => p.masks(),
            ModelNodeKind::Composite(c) => c.masks(),
            _ => &[],
        }
        .iter()
        .map(|mask| MaskInfo {
            source: mask.source().clone(),
            mode: mask.mode().into(),
        })
        .collect(),
        id: id.clone(),
        kind: NodeKind::of(&node.kind),
        parent: node.parent().cloned(),
        name: node.properties.name.to_string(),
        translate: node.properties.transform.translation,
        rotate: node.properties.transform.rotation,
        scale: node.properties.transform.scale,
        z_order: node.properties.z_order,
        enabled: node.properties.enabled,
        lock_to_root: node.properties.lock_to_root,
        opacity,
        blend_mode,
        tint,
        screen_tint,
        mask_threshold,
        texture: match &node.kind {
            ModelNodeKind::Part(p) => p.albedo().cloned(),
            _ => None,
        },
        vertex_count,
        triangle_count,
        propagate_meshgroup: match &node.kind {
            ModelNodeKind::Composite(c) => Some(c.propagate_meshgroup),
            _ => None,
        },
        mg_translate_children,
        motion_response: match &node.kind {
            ModelNodeKind::MotionResponse(r) => Some(r.clone()),
            _ => None,
        },
    }
}

fn mesh_info(mesh: &catchlight_core::formats::clm::ClmMesh) -> MeshInfo {
    MeshInfo {
        verts: mesh
            .verts
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| [v[0], v[1]])
            .collect(),
        uvs: mesh
            .uvs
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| [v[0], v[1]])
            .collect(),
        indices: match &mesh.indices {
            catchlight_core::formats::clm::ClmIndices::U16(v) => v
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| [u32::from(t[0]), u32::from(t[1]), u32::from(t[2])])
                .collect(),
            catchlight_core::formats::clm::ClmIndices::U32(v) => v
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| [t[0], t[1], t[2]])
                .collect(),
        },
        origin: mesh.origin,
    }
}

/// Unset cells stay `None`: the model derives them at puppet build, and
/// spelling them out would hand a client values the author never wrote.
fn binding_info(model: &Model, binding: &ModelBinding) -> Result<BindingInfo, EditorError> {
    let key = binding.key();
    let (width, height) = model.binding_grid(key)?;
    let (w, h) = (width as usize, height as usize);
    let mut keys = vec![vec![None; w]; h];
    let mut authored = vec![vec![false; w]; h];
    // A cell outside the grid is unaddressable after key positions shrank.
    let mut set = |x: u32, y: u32, value: Option<f32>| {
        let (x, y) = (x as usize, y as usize);
        if x < w && y < h {
            keys[y][x] = value;
            authored[y][x] = true;
        }
    };
    match binding.values().scalar_cells() {
        Some(cells) => {
            for c in cells {
                set(c.x, c.y, Some(c.value));
            }
        }
        None => {
            for c in binding.values().deform_cells().unwrap_or(&[]) {
                set(c.x, c.y, None);
            }
        }
    }
    Ok(BindingInfo {
        key_positions: binding.key_positions().to_vec(),
        identity: match key.target {
            catchlight_core::BindingTarget::Scalar(t) => BindingIdentity::Scalar {
                scalar: t.identity(),
            },
            catchlight_core::BindingTarget::Deform => BindingIdentity::Deform {
                offset: [0.0; 2],
                vertex_count: model
                    .node_mesh(&key.node)
                    .map_or(0, catchlight_core::formats::clm::ClmMesh::vertex_count)
                    as u32,
            },
        },
        target: key.target.into(),
        param: key.params.x().clone(),
        param_y: key.params.y().cloned(),
        interpolate: binding.interpolate_mode().into(),
        width,
        height,
        keys,
        authored,
    })
}

pub fn param_infos(model: &Model) -> Vec<ParamInfo> {
    let mut out = Vec::with_capacity(model.param_ids().len());
    for pid in model.param_ids() {
        let Some(p) = model.param(pid) else { continue };
        out.push(ParamInfo {
            id: pid.clone(),
            name: p.name.to_string(),
            min: p.min,
            max: p.max,
            default: p.default,
            initial_positions: model.initial_positions(pid),
            bindings: model.bindings_of_param(pid).count() as u32,
            driven_by: model.response_owner(pid).cloned(),
        });
    }
    out
}

fn slot_info(slot: &catchlight_core::Slot) -> SlotInfo {
    SlotInfo {
        id: slot.id().clone(),
        vertex: slot.vertex(),
    }
}

fn weld_info(weld: &ModelWeld) -> WeldInfo {
    WeldInfo {
        a: weld.a().clone(),
        b: weld.b().clone(),
        pairs: weld
            .pairs()
            .iter()
            .map(|pair| SlotPair {
                a: pair.a.clone(),
                b: pair.b.clone(),
                weight: pair.weight,
            })
            .collect(),
    }
}

pub fn texture_info(id: &TexId, texture: &catchlight_core::ModelTexture) -> TexInfo {
    let (width, height) = image_dims(&texture.data, texture.encoding).unwrap_or((0, 0));
    TexInfo {
        id: id.clone(),
        encoding: texture.encoding.into(),
        alpha: texture.alpha.into(),
        sha256: super::lifecycle::sha256(&texture.data),
        width,
        height,
    }
}
