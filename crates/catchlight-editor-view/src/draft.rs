//! Setting up a mesh draft from a part. The draft owns its geometry, never a
//! reference into the model.

use catchlight_core::{Model, ModelNodeKind, NodeId, TexId, Vec2};
use catchlight_editor_core::{AlphaMask, MeshDraft, MeshError};
use thiserror::Error;

/// Why a mesh draft could not start; each message is what the editor shows.
#[derive(Debug, Error)]
pub enum MeshDraftError {
    #[error("The part no longer exists.")]
    PartGone,
    #[error("Select a textured part to edit its mesh.")]
    NotAPart,
    #[error("Import artwork before editing this mesh.")]
    NoArtwork,
    #[error("The artwork is unavailable.")]
    ArtworkGone,
    #[error("The artwork could not be decoded.")]
    ArtworkUndecodable,
    #[error(transparent)]
    Mesh(#[from] MeshError),
}

/// A draft of one part's mesh, masked by the albedo it draws.
#[derive(Debug)]
pub struct PartMeshDraft {
    pub draft: MeshDraft,
    pub texture: TexId,
}

impl PartMeshDraft {
    pub fn new(model: &Model, node: &NodeId) -> Result<Self, MeshDraftError> {
        let part = model.node(node).ok_or(MeshDraftError::PartGone)?;
        let ModelNodeKind::Part(part) = &part.kind else {
            return Err(MeshDraftError::NotAPart);
        };
        let texture = part.albedo().ok_or(MeshDraftError::NoArtwork)?;
        let image = model.texture(texture).ok_or(MeshDraftError::ArtworkGone)?;
        let alpha = AlphaMask::decode_as(&image.data, image.encoding)
            .ok_or(MeshDraftError::ArtworkUndecodable)?;
        Ok(Self {
            draft: MeshDraft::new(part.mesh(), alpha)?,
            texture: texture.clone(),
        })
    }

    /// Where the texture's top-left and bottom-right corners are in the
    /// part's local space, Y up. Signed: a flipped mapping puts the top-left
    /// corner right of or below the bottom-right one.
    #[must_use]
    pub fn texture_rect(&self) -> [Vec2; 2] {
        let uv = self.draft.uv_map();
        [
            Vec2::from_array(uv.local([0.0, 0.0])),
            Vec2::from_array(uv.local([1.0, 1.0])),
        ]
    }
}
