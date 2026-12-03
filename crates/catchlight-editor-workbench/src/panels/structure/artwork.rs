//! The artwork tab: the model's textures and the parts that draw them
//! (`AssetsPanel` in `properties-panel.tsx`).

use std::sync::Arc;

use catchlight_editor_protocol::{
    Command, NodeId, NodeKind, ResponseBody, SessionId, TexId, TexInfo,
};
use catchlight_editor_view::TextureImage;

use super::{Empty, attached, flatten, root_of, tree_of};
use crate::panels::properties::node_info;
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

pub const NO_TEXTURES: Empty = Empty {
    title: "No textures",
    text: "Import PNG or TGA images to add part textures.",
};

pub const NO_MATCHING_ARTWORK: Empty = Empty {
    title: "No matching artwork",
    text: "Try a part name or clear the search to see all artwork.",
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtworkView {
    pub search: String,
    pub rows: Vec<ArtworkRow>,
    pub empty: Option<Empty>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtworkRow {
    pub texture: TexId,
    /// The first part drawing it, or its Id when none does.
    pub name: String,
    /// In pixels.
    pub width: u32,
    pub height: u32,
    /// "1024 × 512 px".
    pub size: String,
    /// The parts drawing it, by Id and name.
    pub owners: Vec<(NodeId, String)>,
    /// The owners' names, or the Id when none.
    pub tooltip: String,
    /// One of its owners is selected.
    pub pressed: bool,
}

/// The model's textures at the replica's revision.
pub fn textures_of(replica: &Replica) -> Vec<TexInfo> {
    match replica
        .query(&Command::TextureList {
            session: replica.session(),
        })
        .as_deref()
    {
        Ok(ResponseBody::Textures { textures }) => textures.clone(),
        _ => Vec::new(),
    }
}

impl Replica {
    pub fn artwork_panel(&self) -> ArtworkView {
        let search = self.panels.structure.artwork_search.clone();
        let textures = textures_of(self);
        let mut view = ArtworkView {
            search,
            rows: Vec::new(),
            empty: None,
        };
        if textures.is_empty() {
            view.empty = Some(NO_TEXTURES);
            return view;
        }
        let parts: Vec<(NodeId, String, Option<TexId>)> = tree_of(self)
            .and_then(|tree| {
                root_of(&tree).map(|root| {
                    flatten(root)
                        .into_iter()
                        .filter(|node| node.kind == NodeKind::Part)
                        .map(|node| {
                            let texture = node_info(self, &node.id).and_then(|info| info.texture);
                            (node.id.clone(), node.name.clone(), texture)
                        })
                        .collect()
                })
            })
            .unwrap_or_default();
        let needle = view.search.trim().to_lowercase();
        let selection = self.selection();
        for texture in textures {
            let owners: Vec<(NodeId, String)> = parts
                .iter()
                .filter(|(_, _, drawn)| drawn.as_ref() == Some(&texture.id))
                .map(|(id, name, _)| (id.clone(), name.clone()))
                .collect();
            let names: Vec<&str> = owners.iter().map(|(_, name)| name.as_str()).collect();
            let haystack = format!("{} {}", texture.id, names.join(" ")).to_lowercase();
            if !haystack.contains(&needle) {
                continue;
            }
            view.rows.push(ArtworkRow {
                name: owners
                    .first()
                    .map_or_else(|| texture.id.to_string(), |(_, name)| name.clone()),
                width: texture.width,
                height: texture.height,
                size: format!("{} × {} px", texture.width, texture.height),
                tooltip: if names.is_empty() {
                    texture.id.to_string()
                } else {
                    names.join(", ")
                },
                pressed: owners.iter().any(|(id, _)| Some(id) == selection),
                owners,
                texture: texture.id,
            });
        }
        if view.rows.is_empty() {
            view.empty = Some(NO_MATCHING_ARTWORK);
        }
        view
    }

    pub fn set_artwork_search(&mut self, text: impl Into<String>) {
        self.panels.structure.artwork_search = text.into();
        self.changed();
    }

    /// A texture's preview, at most 128 pixels a side, decoded once per
    /// texture content and kept. `None` for a texture the model lacks or
    /// that will not decode.
    pub fn texture_thumbnail(&self, texture: &TexId) -> Option<Arc<TextureImage>> {
        let sha = textures_of(self)
            .into_iter()
            .find(|info| &info.id == texture)?
            .sha256;
        let key = (texture.clone(), sha);
        let thumbnails = &self.panels.structure.thumbnails;
        if let Some(kept) = thumbnails.borrow().get(&key) {
            return kept.clone();
        }
        let image = self
            .scene()
            .lock()
            .view()
            .texture_thumbnail(texture)
            .map(Arc::new);
        thumbnails.borrow_mut().insert(key, image.clone());
        image
    }
}

impl Workbench {
    /// Selects the texture's owner that is selected already, or its first;
    /// nothing when no part draws it.
    pub fn select_artwork_owner(
        &mut self,
        session: SessionId,
        texture: &TexId,
    ) -> Result<(), Refusal> {
        let view = attached(self, session)?.artwork_panel();
        let selection = self.replica(session).and_then(|r| r.selection().cloned());
        let owner = view
            .rows
            .iter()
            .find(|row| &row.texture == texture)
            .and_then(|row| {
                row.owners
                    .iter()
                    .find(|(id, _)| Some(id) == selection.as_ref())
                    .or_else(|| row.owners.first())
                    .map(|(id, _)| id.clone())
            });
        self.select(session, owner)
    }
}
