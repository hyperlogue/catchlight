//! [`EditorView`]: a model being edited, posed, with scratch on its puppet.

use std::ops::{Deref, DerefMut};

use catchlight_core::components::NodeIdx;
use catchlight_core::{
    BindingParams, BlendMode, Mat4, Model, NodeId, NodeKind, ParamId, ScratchTransform, TexId,
    Transform, Vec2, Vec3,
};
use catchlight_editor_core::{Recording, RecordingError};
use catchlight_player::{HitTester, Playback};

use crate::{MeshDraftError, PartMeshDraft};

/// Straight-alpha sRGB artwork, tightly packed (`4 * width` bytes per row).
#[derive(Clone, PartialEq, Eq)]
pub struct TextureImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for TextureImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextureImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// One model being edited, posed. No GPU, so it tests natively.
///
/// Pose, scratch, live inputs and the playing clip live on the puppet and the
/// playback, never in the model, so they survive [`Self::replace_model`].
#[derive(Debug, Default)]
pub struct EditorView {
    playback: Playback,
    /// Made on the first [`Self::parts_at`] and kept.
    hits: Option<HitTester>,
}

/// A view plays as any player does; what it adds is editing.
impl Deref for EditorView {
    type Target = Playback;

    fn deref(&self) -> &Playback {
        &self.playback
    }
}

impl DerefMut for EditorView {
    fn deref_mut(&mut self) -> &mut Playback {
        &mut self.playback
    }
}

impl EditorView {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub const fn playback(&self) -> &Playback {
        &self.playback
    }

    pub const fn playback_mut(&mut self) -> &mut Playback {
        &mut self.playback
    }

    /// Takes `model` as the one being edited, sharing its texture `Arc`s.
    pub fn replace_model(&mut self, model: &Model) {
        self.playback.update_model(|held| held.replace_from(model));
    }

    /// Writes a node's scratch deform, one offset per vertex.
    pub fn set_scratch_deform(&mut self, node: &NodeId, offsets: &[Vec2]) -> bool {
        let Some(idx) = self.node_idx(node) else {
            return false;
        };
        if !self.playback.puppet_mut().set_scratch_deform(idx, offsets) {
            return false;
        }
        self.combine_scratch_deforms();
        true
    }

    pub fn clear_scratch_deform(&mut self, node: &NodeId) -> bool {
        let Some(idx) = self.puppet().node_idx(node) else {
            return false;
        };
        if !self.playback.puppet_mut().clear_scratch_deform(idx) {
            return false;
        }
        self.combine_scratch_deforms();
        true
    }

    /// Every given field is absolute; an absent one keeps what the fold
    /// produced. `false` for a node the view lacks.
    pub fn set_scratch_transform(&mut self, node: &NodeId, scratch: ScratchTransform) -> bool {
        let Some(idx) = self.node_idx(node) else {
            return false;
        };
        self.playback
            .puppet_mut()
            .set_scratch_transform(idx, scratch)
    }

    pub fn clear_scratch_transform(&mut self, node: &NodeId) -> bool {
        let Some(idx) = self.puppet().node_idx(node) else {
            return false;
        };
        self.playback.puppet_mut().clear_scratch_transform(idx)
    }

    /// End every edit in progress, without the caller tracking which nodes.
    pub fn clear_all_scratch(&mut self) {
        self.playback.puppet_mut().clear_all_scratch();
        self.combine_scratch_deforms();
    }

    /// Sum every deform stack's active sources. A scratch deform only sets a dirty
    /// flag, and a still session's tick never folds, so every scratch-deform
    /// write must end with this or the drag never reaches [`Playback::bounds`] or the
    /// render cache.
    fn combine_scratch_deforms(&mut self) {
        self.playback.puppet_mut().combine_deforms();
    }

    /// Pick evaluated mesh triangles, front to back. Hidden ancestors and culled
    /// drawables do not hit.
    pub fn pick_node(&self, world: Vec2) -> Option<NodeId> {
        let hit = catchlight_editor_core::picking::pick_all(self.model(), self.puppet(), world)
            .into_iter()
            .next()?;
        self.puppet().node_id(NodeIdx(hit)).cloned()
    }

    /// The parts whose own alpha at `world`, through opacity and masks, is
    /// at least half, so a soft edge or a faint veil leaves what is drawn
    /// beneath: those of [`BlendMode::Normal`] front to back, then those
    /// that only shade, front to back. The first call decodes the alpha of
    /// every texture the pose draws; later ones only a texture whose bytes
    /// changed.
    pub fn parts_at(&mut self, world: Vec2) -> Vec<NodeId> {
        let (model, puppet) = self.playback.model_and_puppet();
        let hits = self.hits.get_or_insert_with(|| HitTester::new(128, 1));
        for texture in puppet.render_textures() {
            hits.prepare(model, texture.0 as usize);
        }
        let (paint, shade): (Vec<_>, Vec<_>) = hits
            .parts_at(model, puppet, world)
            .into_iter()
            .partition(|&idx| {
                matches!(
                    puppet.get(idx).map(|node| &node.kind),
                    Some(NodeKind::Part(part)) if part.blend_mode == BlendMode::Normal
                )
            });
        paint
            .into_iter()
            .chain(shade)
            .filter_map(|idx| puppet.node_id(idx).cloned())
            .collect()
    }

    /// Evaluated part vertices in world coordinates, as the GPU draws them.
    pub fn node_vertices(&self, node: &NodeId) -> Option<Vec<Vec2>> {
        let idx = self.node_idx(node)?;
        let NodeKind::Part(part) = &self.puppet().get(idx)?.kind else {
            let mut vertices = Vec::new();
            let mut pending = self.puppet().tree().get_children(idx);
            while let Some(child) = pending.pop() {
                let Some(node) = self.puppet().get(child) else {
                    continue;
                };
                if !node.enabled {
                    continue;
                }
                if let NodeKind::Part(part) = &node.kind {
                    let transform = self.puppet().transforms().get(child);
                    for i in 0..part.mesh.vertices.len() {
                        vertices.push(catchlight_editor_core::picking::part_world_vertex(
                            part, &transform, i,
                        ));
                    }
                }
                pending.extend(self.puppet().tree().get_children(child));
            }
            return Some(vertices);
        };
        let transform = self.puppet().transforms().get(idx);
        Some(
            (0..part.mesh.vertices.len())
                .map(|i| catchlight_editor_core::picking::part_world_vertex(part, &transform, i))
                .collect(),
        )
    }

    /// Bounded artwork preview in straight-alpha sRGB.
    pub fn texture_thumbnail(&self, texture: &TexId) -> Option<TextureImage> {
        self.texture_image(texture, 128)
    }

    /// Halved until neither side exceeds `limit`; `0` keeps the full size.
    pub fn texture_image(&self, texture: &TexId, limit: u32) -> Option<TextureImage> {
        let encoded =
            catchlight_core::texture::EncodedTexture::from(self.model().texture(texture)?);
        let mut decoded = encoded.decode().ok()?;
        while limit > 0 && decoded.width.max(decoded.height) > limit {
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

    /// Editing pauses motion responses in this view and stops the playing
    /// clip. Live inputs stay.
    pub fn set_editing(&mut self, editing: bool) {
        self.playback.set_held(editing);
    }

    pub fn mesh_draft(&self, node: &NodeId) -> Result<PartMeshDraft, MeshDraftError> {
        PartMeshDraft::new(self.model(), node)
    }

    /// The two-param bindings of `node` or `param` that `param` is one axis
    /// of, as `(x, y)`, each pair once.
    pub fn recording_pairs(&self, node: &NodeId, param: &ParamId) -> Vec<(ParamId, ParamId)> {
        recording_pairs(self.model(), node, param)
    }

    pub fn recording(
        &mut self,
        node: &NodeId,
        params: BindingParams,
        position: [f32; 2],
    ) -> Result<Recording, RecordingError> {
        self.tick(0.0);
        Recording::capture(self.model(), self.puppet(), node, params, position)
    }

    /// A gesture captures this once, keeping the posed contribution while it
    /// edits the base.
    pub fn node_local_transform(&self, node: &NodeId) -> Option<Transform> {
        Some(self.puppet().get(self.node_idx(node)?)?.transform)
    }

    /// A world-space direction expressed in the node's frame. Collapsed
    /// transforms refuse a drag rather than producing NaNs.
    pub fn node_delta_from_world(&self, node: &NodeId, delta: Vec2) -> Option<Vec2> {
        let transform = self.puppet().transforms().get(self.node_idx(node)?);
        let local = transform.inverse().transform_vector3(delta.extend(0.0));
        local.is_finite().then(|| local.truncate())
    }

    /// The node's evaluated world transform after the last tick. A
    /// never-ticked puppet reports the identity.
    pub fn node_world_transform(&self, node: &NodeId) -> Option<Mat4> {
        let idx = self.node_idx(node)?;
        Some(self.puppet().transforms().get(idx))
    }

    /// The node's **authored** local translation moved by a world-space delta.
    /// The delta maps through the parent's inverse world transform as a
    /// direction; Z is untouched. Starting from the authored value makes
    /// preview and commit agree. A collapsed parent scale leaves the node where
    /// it is rather than at NaN.
    pub fn translation_after_world_delta(&self, node: &NodeId, delta: Vec2) -> Option<Vec3> {
        self.node_idx(node)?;
        let authored = Vec3::from_array(self.model().node(node)?.properties.transform.translation);
        let parent = self
            .model()
            .node(node)
            .and_then(|n| n.parent())
            .and_then(|p| self.puppet().node_idx(p))
            .map_or(Mat4::IDENTITY, |idx| self.puppet().transforms().get(idx));
        let local = parent.inverse().transform_vector3(delta.extend(0.0));
        if !local.is_finite() {
            return Some(authored);
        }
        Some(Vec3::new(
            authored.x + local.x,
            authored.y + local.y,
            authored.z,
        ))
    }

    fn node_idx(&self, node: &NodeId) -> Option<NodeIdx> {
        self.puppet()
            .node_idx(node)
            .filter(|&idx| self.puppet().is_visible(idx))
    }
}

/// [`EditorView::recording_pairs`] of `model`, for a caller holding the model
/// apart from a view.
pub fn recording_pairs(model: &Model, node: &NodeId, param: &ParamId) -> Vec<(ParamId, ParamId)> {
    let mut pairs = Vec::new();
    for b in model
        .bindings_of_node(node)
        .chain(model.bindings_of_param(param))
    {
        if b.params().contains(param)
            && let Some(y) = b.params().y()
        {
            let pair = (b.params().x().clone(), y.clone());
            if !pairs.contains(&pair) {
                pairs.push(pair);
            }
        }
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_texture_image_prints_its_size_not_its_pixels() {
        let image = TextureImage {
            width: 512,
            height: 512,
            rgba: vec![0xAB; 512 * 512 * 4],
        };
        assert!(format!("{image:?}").len() < 100, "{image:?}");
    }
}
