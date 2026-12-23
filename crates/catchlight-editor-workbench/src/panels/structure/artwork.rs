//! The artwork tab: the model's textures and the parts that draw them
//! (`AssetsPanel` in `properties-panel.tsx`).

use std::sync::Arc;

use catchlight_core::ModelTexture;
use catchlight_editor_protocol::{
    Command, NodeId, NodeKind, ResponseBody, SessionId, TexId, TexInfo,
};
use catchlight_editor_view::TextureImage;

use super::{editable, flatten, root_of, tree_of};
use crate::modes::Mode;
use crate::panels::official::EmptyState;
use crate::panels::properties::node_info;
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

pub const NO_TEXTURES: EmptyState = EmptyState {
    icon: "part",
    title: "No textures",
    text: "Import PNG, TGA or WebP images to add part textures.",
};

pub const NO_MATCHING_ARTWORK: EmptyState = EmptyState {
    icon: "search",
    title: "No matching artwork",
    text: "Try a part name or clear the search to see all artwork.",
};

// `AssetsPanel`'s search field.
pub const ARTWORK_SEARCH_LABEL: &str = "Search textures";
pub const ARTWORK_SEARCH_PLACEHOLDER: &str = "Find artwork…";
/// Drawn in a row's thumbnail box until its preview is decoded.
pub const THUMBNAIL_PLACEHOLDER_ICON: &str = "part";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtworkView {
    pub search: String,
    pub rows: Vec<ArtworkRow>,
    pub empty: Option<EmptyState>,
    /// Mesh mode holds the panel: it shows but takes nothing.
    pub inert: bool,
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
            inert: self.mode() == Mode::Mesh,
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

    /// A texture's preview, at most 128 pixels a side.
    /// `None` until it is decoded: the first ask queues one decode on a
    /// job, the next pump starts it, and the replica redraws when it
    /// lands. Also `None` for a texture the model lacks or that will not
    /// decode.
    pub fn texture_thumbnail(&self, texture: &TexId) -> Option<Arc<TextureImage>> {
        let sha = textures_of(self)
            .into_iter()
            .find(|info| &info.id == texture)?
            .sha256;
        let mut thumbnails = self.panels.structure.thumbnails.borrow_mut();
        match thumbnails
            .entry((texture.clone(), sha))
            .or_insert(Thumbnail::Asked)
        {
            Thumbnail::Done(image) => image.clone(),
            Thumbnail::Asked | Thumbnail::Decoding => None,
        }
    }

    /// Whether a thumbnail waits for the pump to start its decode.
    pub(crate) fn thumbnails_asked(&self) -> bool {
        self.panels
            .structure
            .thumbnails
            .borrow()
            .values()
            .any(|thumbnail| *thumbnail == Thumbnail::Asked)
    }

    /// The asked thumbnails with their encoded art, marked as decoding.
    fn take_asked_thumbnails(&self) -> Vec<((TexId, String), ModelTexture)> {
        let mut thumbnails = self.panels.structure.thumbnails.borrow_mut();
        let mut asked = Vec::new();
        for (key, thumbnail) in thumbnails.iter_mut() {
            if *thumbnail != Thumbnail::Asked {
                continue;
            }
            *thumbnail = Thumbnail::Decoding;
            if let Some(texture) = self.model().texture(&key.0) {
                asked.push((key.clone(), texture.clone()));
            }
        }
        asked
    }
}

/// The longest side of a thumbnail, in pixels, as
/// `EditorView::texture_thumbnail` bounds it.
pub const THUMBNAIL_SIZE: u32 = 128;

/// One texture's preview as it comes to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Thumbnail {
    Asked,
    Decoding,
    /// `None` when it would not decode.
    Done(Option<Arc<TextureImage>>),
}

/// Decodes `texture` as `EditorView::texture_image` does: halved until it
/// fits, then unpremultiplied to straight alpha. That takes a view, which a
/// job thread has none of.
fn decode_thumbnail(texture: &ModelTexture) -> Option<TextureImage> {
    let encoded = catchlight_core::texture::EncodedTexture::from(texture);
    let mut decoded = encoded.decode().ok()?;
    while decoded.width.max(decoded.height) > THUMBNAIL_SIZE {
        decoded = decoded.halved();
    }
    let mut rgba = decoded.rgba.to_vec();
    catchlight_core::texture::unpremultiply_linear_from_srgb_inplace(&mut rgba);
    Some(TextureImage {
        width: decoded.width,
        height: decoded.height,
        rgba,
    })
}

impl Workbench {
    /// Starts one job decoding every thumbnail asked for since the last
    /// pump, per session.
    pub(crate) fn start_thumbnails(&mut self) {
        let sessions: Vec<SessionId> = self.tabs().iter().map(|tab| tab.session).collect();
        for session in sessions {
            let Some(replica) = self.replica(session) else {
                continue;
            };
            let asked = replica.take_asked_thumbnails();
            if asked.is_empty() {
                continue;
            }
            self.spawn_job(
                crate::JobKind::Thumbnails,
                "Previewing artwork",
                Some(session),
                move |_| {
                    asked
                        .into_iter()
                        .map(|(key, texture)| (key, decode_thumbnail(&texture).map(Arc::new)))
                        .collect::<Vec<_>>()
                },
                move |workbench, decoded| {
                    let Some(replica) = workbench.replica(session) else {
                        return;
                    };
                    let mut thumbnails = replica.panels.structure.thumbnails.borrow_mut();
                    for (key, image) in decoded {
                        thumbnails.insert(key, Thumbnail::Done(image));
                    }
                    drop(thumbnails);
                    replica.changed();
                },
            );
        }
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
        let view = editable(self, session)?.artwork_panel();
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
