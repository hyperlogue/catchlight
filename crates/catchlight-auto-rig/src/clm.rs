use std::collections::BTreeSet;

use catchlight_core::formats::clm::{
    ClmFile, ClmIndices, ClmMask, ClmMesh, ClmMeshGroup, ClmNode, ClmNodeKind, ClmPart,
    ClmStructure, ClmTexture, ClmTransform, TextureAlpha, TextureEncoding,
};
use catchlight_core::{BlendMode, MaskMode, ModelError, NodeId, TexId};
use glam::DVec2;

use crate::error::Result;
use crate::layers::Blend;
use crate::rig::parts::PartMesh;

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub mesh: PartMesh,
    pub albedo: usize,
    pub opacity: f64,
    pub blend: Blend,
    pub masks: Vec<(usize, MaskMode)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NodeKind {
    Group,
    Part(Part),
    MeshGroup(PartMesh),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub kind: NodeKind,
    pub parent: Option<usize>,
    pub name: String,
    pub z_order: f64,
    pub id: Option<String>,
}

fn slug(name: &str) -> String {
    let words = name.split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    words.join("-")
}

pub fn node_ids(nodes: &[Node]) -> Result<Vec<NodeId>> {
    let mut used = BTreeSet::new();
    let mut out = Vec::with_capacity(nodes.len());
    for (i, node) in nodes.iter().enumerate() {
        let base = node.id.clone().unwrap_or_else(|| slug(&node.name));
        let base = if base.is_empty() {
            format!("node-{i}")
        } else {
            base
        };
        let mut key = base.clone();
        let mut count = 1;
        while used.contains(&key) {
            count += 1;
            key = format!("{base}-{count}");
        }
        out.push(NodeId::new(&key).map_err(ModelError::from)?);
        used.insert(key);
    }
    Ok(out)
}

pub fn node_rows(nodes: &[Node], ids: &[NodeId]) -> Result<Vec<ClmNode>> {
    let row = |(node, id): (&Node, &NodeId)| {
        Ok(ClmNode {
            id: id.clone(),
            parent: node.parent.map(|parent| ids[parent].clone()),
            name: node.name.clone(),
            enabled: true,
            z_order: node.z_order as f32,
            transform: ClmTransform::default(),
            lock_to_root: false,
            kind: kind(&node.kind, ids)?,
        })
    };
    nodes.iter().zip(ids).map(row).collect()
}

fn kind(kind: &NodeKind, ids: &[NodeId]) -> Result<ClmNodeKind> {
    Ok(match kind {
        NodeKind::Group => ClmNodeKind::Group,
        NodeKind::MeshGroup(shape) => ClmNodeKind::MeshGroup(ClmMeshGroup {
            mesh: mesh(shape),
            translate_children: true,
        }),
        NodeKind::Part(part) => {
            let mask = |&(source, mode): &(usize, MaskMode)| ClmMask {
                source: ids[source].clone(),
                mode,
            };
            ClmNodeKind::Part(ClmPart {
                mesh: mesh(&part.mesh),
                albedo: Some(texture_id(part.albedo)?),
                opacity: part.opacity as f32,
                blend_mode: match part.blend {
                    Blend::Normal => BlendMode::Normal,
                    Blend::Multiply => BlendMode::Multiply,
                    Blend::ColorBurn => BlendMode::ColorBurn,
                    Blend::Add => BlendMode::Add,
                },
                tint: [1.0; 3],
                screen_tint: [0.0; 3],
                masks: part.masks.iter().map(mask).collect(),
                mask_threshold: 0.5,
                slots: Vec::new(),
            })
        }
    })
}

pub fn mesh(mesh: &PartMesh) -> ClmMesh {
    let flat = |points: &[DVec2]| points.iter().flat_map(|p| p.as_vec2().to_array()).collect();
    let indices = mesh.tris.as_flattened().iter();
    ClmMesh {
        verts: flat(&mesh.verts),
        uvs: flat(&mesh.uvs),
        indices: if mesh.verts.len() < 65536 {
            ClmIndices::U16(indices.map(|&i| i as u16).collect())
        } else {
            ClmIndices::U32(indices.map(|&i| i as u32).collect())
        },
        origin: [0.0; 2],
    }
}

pub fn texture_id(index: usize) -> Result<TexId> {
    Ok(TexId::new(format!("tex-{index}")).map_err(ModelError::from)?)
}

pub fn file(doc: ClmStructure, textures: Vec<Vec<u8>>) -> Result<ClmFile> {
    let texture = |(index, data)| {
        Ok(ClmTexture {
            id: texture_id(index)?,
            encoding: TextureEncoding::Png,
            alpha: TextureAlpha::Straight,
            data,
        })
    };
    let textures = textures.into_iter().enumerate().map(texture);
    Ok(ClmFile {
        doc,
        textures: textures.collect::<Result<_>>()?,
        extensions: Vec::new(),
        unknown_sections: Vec::new(),
        migration_warnings: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(name: &str, id: Option<&str>) -> Node {
        Node {
            kind: NodeKind::Group,
            parent: None,
            name: name.to_owned(),
            z_order: 0.0,
            id: id.map(str::to_owned),
        }
    }

    #[test]
    fn ids_come_from_names_and_stay_unique() {
        let nodes = [
            group("front hair", None),
            group("front--hair!", None),
            group("front hair", Some("mg-hair")),
            group("", Some("mg-hair")),
            group("\u{9aea}", None),
            group("eye_l (2)", None),
        ];
        let ids = node_ids(&nodes).unwrap();
        let ids: Vec<&str> = ids.iter().map(NodeId::as_str).collect();
        assert_eq!(
            ids,
            [
                "front-hair",
                "front-hair-2",
                "mg-hair",
                "mg-hair-2",
                "node-4",
                "eye_l-2"
            ]
        );
        assert!(node_ids(&[group("", Some("not an id"))]).is_err());
    }
}
