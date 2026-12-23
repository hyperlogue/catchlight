//! Model building shared by standalone commands and batch edits.

use std::collections::{HashMap, HashSet};

use catchlight_core::components::BlendMode as CoreBlendMode;
use catchlight_core::formats::clm::{
    self as clm, ClmIndices, ClmMesh, TextureEncoding as CoreTextureEncoding,
};
use catchlight_core::id::Name;
use catchlight_core::{
    BindingKey, BindingTarget as CoreBindingTarget, Model, ModelComposite, ModelMeshGroup,
    ModelNodeKind, ModelPart, ModelWeld, ReadOptions,
};
use catchlight_editor_core::{
    AlphaMask, ContourKnobs, GridKnobs, MeshError, UvMap, contour_automesh, grid_automesh,
};
use catchlight_editor_protocol::*;

use crate::EditorError;

pub fn binding_key(
    params: BindingParams,
    node: NodeId,
    target: impl Into<BindingTarget>,
) -> Result<BindingKey, EditorError> {
    let target = CoreBindingTarget::from(target.into());
    Ok(match params.param_y {
        Some(y) => BindingKey::pair(params.param, y, node, target),
        None => BindingKey::new(params.param, node, target),
    })
}

pub fn build_mesh(
    verts: Vec<[f32; 2]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<[u32; 3]>,
    origin: [f32; 2],
) -> Result<ClmMesh, EditorError> {
    let vcount = verts.len();
    if (!uvs.is_empty() && uvs.len() != vcount)
        || indices
            .iter()
            .any(|tri| tri.iter().any(|&i| i as usize >= vcount))
    {
        return Err(EditorError::BadTarget("malformed mesh".into()));
    }
    let flat: Vec<u32> = indices.concat();
    let indices = if u16::try_from(flat.iter().max().copied().unwrap_or(0)).is_ok() {
        ClmIndices::U16(flat.iter().map(|&i| i as u16).collect())
    } else {
        ClmIndices::U32(flat)
    };
    Ok(ClmMesh {
        verts: verts.concat(),
        uvs: uvs.concat(),
        indices,
        origin,
    })
}

/// The UV mapping is fitted from the mesh being replaced when there is one:
/// cropped imported textures are not centred, and a wrong guess moves the art
/// rather than failing.
pub fn automesh(model: &Model, node: &NodeId, mode: AutoMesh) -> Result<ClmMesh, EditorError> {
    let Some(ModelNodeKind::Part(part)) = model.node(node).map(|n| &n.kind) else {
        return match model.node(node) {
            Some(_) => Err(EditorError::NotAPart(node.clone())),
            None => Err(EditorError::NoNode(node.clone())),
        };
    };
    let albedo = part
        .albedo()
        .ok_or_else(|| EditorError::NoAlbedo(node.clone()))?;
    let texture = model
        .texture(albedo)
        .ok_or_else(|| EditorError::NoTexture(albedo.clone()))?;
    let alpha = AlphaMask::decode_as(&texture.data, texture.encoding)
        .ok_or_else(|| EditorError::Image(format!("texture {albedo} does not decode")))?;

    let mesh = part.mesh();
    let uv_map = UvMap::fit(&mesh.verts, &mesh.uvs)
        .unwrap_or_else(|| UvMap::from_texture_size(alpha.width() as f32, alpha.height() as f32));
    let origin = mesh.origin;

    let working = match mode {
        AutoMesh::Contour {
            threshold,
            simplify,
            margin,
            spacing,
            rings,
            min_distance,
            mirror_x,
        } => {
            let d = ContourKnobs::default();
            let knobs = ContourKnobs {
                threshold: threshold.unwrap_or(d.threshold),
                simplify: simplify.unwrap_or(d.simplify),
                margin: margin.unwrap_or(d.margin),
                spacing: spacing.unwrap_or(d.spacing),
                rings: rings.unwrap_or(d.rings),
                min_distance: min_distance.unwrap_or(d.min_distance),
                // `or`, not `unwrap_or`: the editor's own answer here is
                // "no mirror line", so an absent knob stays absent.
                mirror_x: mirror_x.or(d.mirror_x),
            };
            contour_automesh(&alpha, &knobs, &uv_map, origin)?
        }
        AutoMesh::Grid {
            threshold,
            cols,
            rows,
            axes_x,
            axes_y,
            margin,
        } => {
            let d = GridKnobs::default();
            let knobs = GridKnobs {
                threshold: threshold.unwrap_or(d.threshold),
                cols: cols.unwrap_or(d.cols),
                rows: rows.unwrap_or(d.rows),
                axes_x: axes_x.unwrap_or(d.axes_x),
                axes_y: axes_y.unwrap_or(d.axes_y),
                // Absent stays absent: the default margin is one texel,
                // which no fraction of the box names.
                margin: margin.or(d.margin),
            };
            grid_automesh(&alpha, &knobs, &uv_map, origin)?
        }
    };
    // A trace that found no contour at all leaves nothing to triangulate, and
    // an empty mesh would silently blank the part.
    if working.vertex_count() < 3 {
        return Err(MeshError::NothingToMesh.into());
    }
    Ok(working.to_mesh(&uv_map, Some(&alpha))?)
}

pub const fn emptied_reply(node: NodeId, emptied: Vec<SlotId>) -> ResponseBody {
    ResponseBody::Emptied {
        node,
        slots: emptied,
    }
}

pub fn build_weld(a: NodeId, b: NodeId, pairs: Vec<SlotPair>) -> ModelWeld {
    ModelWeld::new(
        a,
        b,
        pairs
            .into_iter()
            .map(|p| catchlight_core::SlotPair {
                a: p.a,
                b: p.b,
                weight: p.weight,
            })
            .collect(),
    )
}

pub fn pairs_the_same_parts(one: &ModelWeld, other: &ModelWeld) -> bool {
    (one.a() == other.a() && one.b() == other.b()) || (one.a() == other.b() && one.b() == other.a())
}

pub fn joins(weld: &ModelWeld, a: &NodeId, b: &NodeId) -> bool {
    (weld.a() == a && weld.b() == b) || (weld.a() == b && weld.b() == a)
}

pub fn default_name(kind: NodeKindArg) -> String {
    match kind {
        NodeKindArg::MotionResponse => "MotionResponse",
        NodeKindArg::Group => "Group",
        NodeKindArg::Part => "Part",
        NodeKindArg::Composite => "Composite",
        NodeKindArg::MeshGroup => "MeshGroup",
    }
    .to_string()
}

pub fn make_kind(kind: NodeKindArg) -> ModelNodeKind {
    match kind {
        NodeKindArg::MotionResponse => ModelNodeKind::MotionResponse(Default::default()),
        NodeKindArg::Group => ModelNodeKind::Group,
        NodeKindArg::Part => ModelNodeKind::Part(ModelPart::new(ClmMesh::default())),
        NodeKindArg::Composite => ModelNodeKind::Composite(ModelComposite::new()),
        NodeKindArg::MeshGroup => ModelNodeKind::MeshGroup(ModelMeshGroup::new(ClmMesh::default())),
    }
}

pub fn apply_patch(model: &mut Model, id: &NodeId, patch: &NodePatch) -> Result<(), EditorError> {
    model.update_node(id, |n| {
        if let Some(name) = &patch.name {
            n.name = Name::truncated(name);
        }
        if let Some(t) = patch.translate {
            n.transform.translation = t;
        }
        if let Some(r) = patch.rotate {
            n.transform.rotation = r;
        }
        if let Some(sc) = patch.scale {
            n.transform.scale = sc;
        }
        if let Some(z) = patch.z_order {
            n.z_order = z;
        }
        if let Some(en) = patch.enabled {
            n.enabled = en;
        }
        if let Some(v) = patch.lock_to_root {
            n.lock_to_root = v;
        }
    })?;
    if patch.opacity.is_none()
        && patch.blend_mode.is_none()
        && patch.tint.is_none()
        && patch.screen_tint.is_none()
        && patch.mask_threshold.is_none()
        && patch.propagate_meshgroup.is_none()
        && patch.mg_translate_children.is_none()
    {
        return Ok(());
    }
    model.update_node_kind(id, |kind| {
        if let Some(op) = patch.opacity {
            set_opacity(kind, op);
        }
        if let Some(mode) = patch.blend_mode.map(CoreBlendMode::from) {
            match kind {
                ModelNodeKind::Part(p) => p.blend_mode = mode,
                ModelNodeKind::Composite(c) => c.blend_mode = mode,
                _ => {}
            }
        }
        if let Some(t) = patch.tint {
            match kind {
                ModelNodeKind::Part(p) => p.tint = t,
                ModelNodeKind::Composite(c) => c.tint = t,
                _ => {}
            }
        }
        if let Some(t) = patch.screen_tint {
            match kind {
                ModelNodeKind::Part(p) => p.screen_tint = t,
                ModelNodeKind::Composite(c) => c.screen_tint = t,
                _ => {}
            }
        }
        if let Some(th) = patch.mask_threshold {
            match kind {
                ModelNodeKind::Part(p) => p.mask_threshold = th,
                ModelNodeKind::Composite(c) => c.mask_threshold = th,
                _ => {}
            }
        }
        if let Some(v) = patch.propagate_meshgroup
            && let ModelNodeKind::Composite(c) = kind
        {
            c.propagate_meshgroup = v;
        }
        if let Some(v) = patch.mg_translate_children
            && let ModelNodeKind::MeshGroup(mg) = kind
        {
            mg.translate_children = v;
        }
    })?;
    Ok(())
}

const fn set_opacity(kind: &mut ModelNodeKind, op: f32) {
    match kind {
        ModelNodeKind::Part(p) => p.opacity = op,
        ModelNodeKind::Composite(c) => c.opacity = op,
        _ => {}
    }
}

pub fn clm_file_from_json(
    structure: &[u8],
    textures: &[ImportTexture],
    images: Vec<(String, Vec<u8>)>,
    extensions: Vec<(String, Vec<u8>)>,
) -> Result<clm::ClmFile, EditorError> {
    let json = std::str::from_utf8(structure).map_err(|e| {
        EditorError::BadRequest(format!("the structure attachment is not UTF-8: {e}"))
    })?;
    let not_json = |e: serde_json::Error| {
        EditorError::BadRequest(format!("the attachment is not a .clm structure: {e}"))
    };
    // As `model_get` answers, so a structure read can be put back as it is.
    let value = match serde_json::from_str(json).map_err(not_json)? {
        serde_json::Value::Object(mut reply)
            if reply.get("result").and_then(serde_json::Value::as_str)
                == Some("model_structure") =>
        {
            reply.remove("structure").unwrap_or_default()
        }
        value => value,
    };
    let doc: clm::ClmStructure = serde_json::from_value(value).map_err(|e| {
        if json.contains("\"triangles\"") {
            return EditorError::BadRequest(
                "the structure's meshes are only counted: get it with `structure get --detail`"
                    .into(),
            );
        }
        EditorError::BadRequest(format!("the attachment is not a .clm structure: {e}"))
    })?;

    let mut attached: HashMap<String, Vec<u8>> = images.into_iter().collect();
    let mut table = Vec::with_capacity(textures.len());
    for want in textures {
        let data = attached.remove(want.texture.as_str()).ok_or_else(|| {
            EditorError::BadRequest(format!(
                "texture {:?} was declared but no attachment texture:{} arrived",
                want.texture.as_str(),
                want.texture
            ))
        })?;
        table.push(clm::ClmTexture {
            id: want.texture.clone(),
            encoding: want.encoding.into(),
            alpha: want.alpha.into(),
            data,
        });
    }
    // Leftover attachments named undeclared textures; dropping them silently
    // would import a model missing an image.
    if let Some(stray) = attached.keys().min() {
        return Err(EditorError::BadRequest(format!(
            "attachment texture:{stray} names no texture this import declared"
        )));
    }

    let mut blobs = extensions
        .into_iter()
        .map(|(key, data)| {
            let key = ExtensionKey::new(&key)
                .map_err(|e| EditorError::BadRequest(format!("attachment extension:{key}: {e}")))?;
            Ok(clm::ClmExtensionBlob { key, data })
        })
        .collect::<Result<Vec<_>, EditorError>>()?;
    blobs.sort_by(|a, b| a.key.cmp(&b.key));

    Ok(clm::ClmFile {
        doc,
        textures: table,
        // A marker without its payload, or a payload without its marker, is
        // refused by key when the file is read.
        extensions: blobs,
        unknown_sections: Vec::new(),
        migration_warnings: Vec::new(),
    })
}

/// Re-parents every root (a complete model's root or a fragment's unparented
/// nodes) under `parent`; the wire's `parent` wins over what a fragment names.
pub fn fragment_under(mut file: clm::ClmFile, parent: &NodeId) -> Result<Model, EditorError> {
    let carried: HashSet<&NodeId> = file.doc.nodes.iter().map(|n| &n.id).collect();
    let roots: Vec<usize> = file
        .doc
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.parent.as_ref().is_none_or(|p| !carried.contains(p)))
        .map(|(at, _)| at)
        .collect();
    for at in roots {
        file.doc.nodes[at].parent = Some(parent.clone());
    }
    Ok(Model::from_clm_file_with(&file, ReadOptions::fragment())?)
}

pub fn encoding_from_path(path: &str) -> CoreTextureEncoding {
    let path = path.to_ascii_lowercase();
    if path.ends_with(".tga") {
        CoreTextureEncoding::Tga
    } else if path.ends_with(".webp") {
        CoreTextureEncoding::Webp
    } else {
        CoreTextureEncoding::Png
    }
}

pub fn image_dims(bytes: &[u8], encoding: CoreTextureEncoding) -> Result<(u32, u32), EditorError> {
    catchlight_editor_core::image_dims_as(bytes, encoding)
        .map_err(|e| EditorError::Image(e.to_string()))
}
