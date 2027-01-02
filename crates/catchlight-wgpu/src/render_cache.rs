//! The renderer's derived copy of a model: [`RenderCache`].
//!
//! - A cache's slots name GPU state in the [`WgpuRenderer`] that prepared it;
//!   two caches sharing a renderer overwrite each other's slots. Every puppet
//!   of one model shares one cache, each with its own
//!   [`DeformSet`], which only that renderer accepts.
//! - A cache, puppet and model passed to `refresh` together must share
//!   identity and generation; a mismatch is a caller bug, `debug_assert!`ed.
//! - A rebuild keeps a GPU texture by Id when its payload `Arc` is
//!   pointer-equal (payloads are immutable), wherever its slot moved.
//! - UVs are remapped onto the texture's alpha crop in uploaded vertex data,
//!   not in the model.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use catchlight_core::components::{NodeIdx, NodeKind, PartData};
use catchlight_core::formats::clm::ClmMesh;
use catchlight_core::load_budget::{LoadBudget, LoadLimits};
use catchlight_core::{
    DenseSet, EncodedTexture, Model, ModelMesh, ModelNodeKind, ModelTexture, NodeId,
    PreppedTexture, Puppet, SortedMap, TexId, UvCrop, sort_by_rank,
};

use crate::collect::{Collector, DrawableContent, DrawableInfo, RenderList};
use crate::renderer::{DeformSet, MeshError, MeshSource, RendererResult, Upload, WgpuRenderer};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrepareOptions {
    /// Halve every texture this many times before upload (0 = full
    /// resolution).
    pub texture_halvings: u32,
    /// Upper bound on all textures decoded as RGBA8 at header size, kept or
    /// fresh, checked before any decode; a failing build leaves the previous
    /// build resident.
    pub max_decoded_texture_bytes: u64,
}

impl Default for PrepareOptions {
    fn default() -> Self {
        Self {
            texture_halvings: 0,
            max_decoded_texture_bytes: LoadLimits::default().decoded_texture_bytes,
        }
    }
}

/// Cumulative since prepare. `texture_uploads + textures_kept` is the resident
/// texture count summed over `rebuilds`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheStats {
    /// Includes the build [`RenderCache::prepare`] runs.
    pub rebuilds: u64,
    pub texture_uploads: u64,
    /// Same Id and pointer-equal payload `Arc` as the previous build.
    pub textures_kept: u64,
    pub mesh_uploads: u64,
    /// Same node, mesh contents, and UV crop as the previous build.
    pub meshes_kept: u64,
    /// Parts left undrawn because their mesh failed to upload.
    pub meshes_skipped: u64,
}

/// The textures that the parts at `places` among `nodes` are drawn with.
fn albedos<'a>(
    model: &'a Model,
    nodes: &[NodeId],
    places: impl Iterator<Item = u32>,
) -> HashSet<&'a str> {
    let albedo = |place: u32| {
        let node = model.node(nodes.get(place as usize)?)?;
        match &node.kind {
            ModelNodeKind::Part(part) => part.albedo().map(TexId::as_str),
            _ => None,
        }
    };
    places.filter_map(albedo).collect()
}

/// Uploads `texture`, decoded as `prepped` or else here.
fn upload(
    renderer: &WgpuRenderer,
    options: PrepareOptions,
    id: &TexId,
    texture: &ModelTexture,
    slot: u32,
    prepped: Option<PreppedTexture>,
) -> RendererResult<(UploadedTexture, Upload)> {
    let limit = renderer.max_texture_dimension();
    let fits =
        |prepped: &PreppedTexture| prepped.texture.width.max(prepped.texture.height) <= limit;
    let prepped = match prepped.filter(fits) {
        Some(prepped) => prepped,
        None => EncodedTexture::from(texture).prepare(options.texture_halvings, limit)?,
    };
    let upload = renderer.upload_texture(&prepped.texture)?;
    let uploaded = UploadedTexture {
        id: id.clone(),
        slot,
        payload: texture.data.clone(),
        uv_crop: prepped.uv_crop,
        source_size: prepped.source_size,
    };
    Ok((uploaded, upload))
}

struct UploadedMesh {
    id: NodeId,
    node: NodeIdx,
    slot: u32,
    mesh: ModelMesh,
    uv_crop: Option<UvCrop>,
}

#[derive(Debug, Clone)]
struct UploadedTexture {
    id: TexId,
    slot: u32,
    payload: Arc<[u8]>,
    /// Kept because a reused texture is never decoded again.
    uv_crop: Option<UvCrop>,
    source_size: [u32; 2],
}

impl UploadedTexture {
    fn holds(&self, texture: &ModelTexture) -> bool {
        Arc::ptr_eq(&self.payload, &texture.data)
    }
}

/// Decoded and uploaded in full before any live model table is replaced.
pub struct Rebuild {
    resident: DenseSet,
    nodes: Vec<NodeId>,
    uploaded: Vec<UploadedTexture>,
    /// The slots kept textures had and now have.
    moved: Vec<(u32, u32)>,
    /// By slot.
    fresh: Vec<(u32, Upload)>,
}

pub struct RenderCache {
    identity: u64,
    generation: u64,
    options: PrepareOptions,
    /// Indexed by `NodeIdx.0`.
    node_ids: Vec<NodeId>,
    /// Indexed by `NodeIdx.0`; `None` when the node has no uploaded mesh.
    /// Slots are in model order, and inactive parts leave holes.
    mesh_of_node: Vec<Option<u32>>,
    /// Indexed by `TextureIdx.0`. A resident texture keeps its slot until the
    /// next model edit.
    texture_slots: Vec<Option<u32>>,
    users: SortedMap<DeformSet, Arc<[NodeIdx]>>,
    resident: DenseSet,
    /// In slot order.
    uploaded: Vec<UploadedTexture>,
    meshes: Vec<UploadedMesh>,
    stats: CacheStats,
    collector: Collector,
    /// Indexed by mesh slot.
    retained_scratch: Vec<bool>,
}

impl std::fmt::Debug for RenderCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderCache")
            .field("identity", &self.identity)
            .field("generation", &self.generation)
            .field("options", &self.options)
            .field("nodes", &self.node_ids.len())
            .field("meshes", &self.meshes.len())
            .field("textures", &self.texture_count())
            .finish_non_exhaustive()
    }
}

impl RenderCache {
    /// Holds nothing until it is first refreshed, which prepares it, or given
    /// textures.
    #[must_use]
    pub fn new(model: &Model, options: PrepareOptions) -> Self {
        Self {
            identity: model.identity(),
            generation: model.generation(),
            options,
            node_ids: Vec::new(),
            mesh_of_node: Vec::new(),
            users: SortedMap::new(),
            resident: DenseSet::default(),
            texture_slots: Vec::new(),
            uploaded: Vec::new(),
            meshes: Vec::new(),
            stats: CacheStats::default(),
            collector: Collector::default(),
            retained_scratch: Vec::new(),
        }
    }

    /// Which of [`Model::texture_ids`] a cache prepared for `puppet` loads, by
    /// their places.
    pub fn textures_for(model: &Model, puppet: &Puppet) -> impl Iterator<Item = usize> {
        let shown = puppet.render_nodes().iter().map(|node| node.0);
        let used = albedos(model, &model.nodes_in_order(), shown);
        let ids = model.texture_ids().iter().enumerate();
        ids.filter_map(move |(index, id)| used.contains(id.as_str()).then_some(index))
    }

    /// Puts texture `index` of `model` on the GPU for a cache that is not
    /// prepared yet, which then need not load it. `prepped` is what
    /// [`EncodedTexture::prepare`] made of it, without halving it, if that was
    /// done elsewhere; one that is too large for this GPU is prepared again.
    pub fn load_texture(
        &mut self,
        renderer: &mut WgpuRenderer,
        model: &Model,
        index: usize,
        prepped: Option<PreppedTexture>,
    ) -> RendererResult<()> {
        debug_assert_eq!(self.stats.rebuilds, 0, "the cache is prepared already");
        let Some(id) = model.texture_ids().get(index) else {
            return Ok(());
        };
        let Some(texture) = model.texture(id) else {
            return Ok(());
        };
        let slot = index as u32;
        let (texture, upload) = upload(renderer, self.options, id, texture, slot, prepped)?;
        renderer.install_textures([(slot, upload)]);
        self.uploaded.push(texture);
        self.stats.texture_uploads += 1;
        Ok(())
    }

    pub fn prepare(
        renderer: &mut WgpuRenderer,
        model: &Model,
        options: PrepareOptions,
    ) -> RendererResult<Self> {
        Self::prepare_for(renderer, model, options, &Puppet::new(model))
    }

    pub fn prepare_for(
        renderer: &mut WgpuRenderer,
        model: &Model,
        options: PrepareOptions,
        puppet: &Puppet,
    ) -> RendererResult<Self> {
        Self::prepare_many(renderer, model, options, SortedMap::new(), puppet)
    }

    pub(crate) fn prepare_many(
        renderer: &mut WgpuRenderer,
        model: &Model,
        options: PrepareOptions,
        users: SortedMap<DeformSet, Arc<[NodeIdx]>>,
        puppet: &Puppet,
    ) -> RendererResult<Self> {
        let mut cache = Self {
            users,
            ..Self::new(model, options)
        };
        let initial = cache.stage(
            renderer,
            model,
            cache
                .users
                .values()
                .flat_map(|v| v.iter())
                .chain(puppet.render_nodes().iter())
                .map(|node| node.0)
                .collect(),
        )?;
        if let Some(initial) = initial {
            cache.install(renderer, model, initial);
        }
        Ok(cache)
    }

    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    #[must_use]
    pub const fn model_identity(&self) -> u64 {
        self.identity
    }

    #[must_use]
    pub const fn texture_count(&self) -> usize {
        self.uploaded.len()
    }

    #[must_use]
    pub const fn stats(&self) -> CacheStats {
        self.stats
    }

    #[must_use]
    pub const fn mesh_count(&self) -> usize {
        self.meshes.len()
    }

    /// The mesh slot a [`RenderList`]'s `mesh_id` carries for `node`'s part.
    #[must_use]
    pub fn mesh_slot_of_node(&self, node: u32) -> Option<u32> {
        *self.mesh_of_node.get(node as usize)?
    }

    /// Stages deforms in the renderer's first set, rebuilding if `model` moved.
    /// Recording a draw uploads the latest offsets for the meshes it uses.
    /// For several puppets of one model, use
    /// [`Self::refresh_puppet`].
    pub fn refresh(
        &mut self,
        renderer: &mut WgpuRenderer,
        model: &Model,
        puppet: &Puppet,
    ) -> RendererResult<()> {
        let set = renderer.first_deform_set();
        self.refresh_deforms(renderer, model, puppet, set)
    }

    /// Take `set` from
    /// [`WgpuRenderer::acquire_deform_set`](crate::WgpuRenderer::acquire_deform_set)
    /// and hand it back when the puppet goes.
    pub fn refresh_puppet(
        &mut self,
        renderer: &mut WgpuRenderer,
        model: &Model,
        puppet: &Puppet,
        set: DeformSet,
        render_list: &mut RenderList,
    ) -> RendererResult<()> {
        self.refresh_deforms(renderer, model, puppet, set)?;
        self.collect_into(puppet, render_list);
        render_list.deform_set = Some(set);
        Ok(())
    }

    /// Drop one user's GPU requirements without evicting other instances.
    pub fn release_puppet(
        &mut self,
        renderer: &mut WgpuRenderer,
        model: &Model,
        set: DeformSet,
    ) -> RendererResult<()> {
        let mut next = self.users.clone();
        next.remove(&set);
        self.install_users(renderer, model, next)?;
        renderer.release_deform_set(set)
    }

    fn install_users(
        &mut self,
        renderer: &mut WgpuRenderer,
        model: &Model,
        next: SortedMap<DeformSet, Arc<[NodeIdx]>>,
    ) -> RendererResult<()> {
        let nodes = next.values().flat_map(|v| v.iter());
        let resident = nodes.map(|node| node.0).collect();
        let staged = self.stage(renderer, model, resident)?;
        self.commit_users(renderer, model, next, staged);
        Ok(())
    }

    pub(crate) fn commit_users(
        &mut self,
        renderer: &mut WgpuRenderer,
        model: &Model,
        next: SortedMap<DeformSet, Arc<[NodeIdx]>>,
        staged: Option<Rebuild>,
    ) {
        if let Some(staged) = staged {
            self.install(renderer, model, staged);
        }
        self.users = next;
    }

    fn refresh_deforms(
        &mut self,
        renderer: &mut WgpuRenderer,
        model: &Model,
        puppet: &Puppet,
        set: DeformSet,
    ) -> RendererResult<()> {
        debug_assert_eq!(
            self.identity,
            model.identity(),
            "refreshed a cache prepared from a different model; \
             a cache is derived from the model it was prepared from",
        );
        debug_assert_eq!(
            puppet.model_identity(),
            model.identity(),
            "refreshed a cache with a puppet built from a different model; \
             tick the puppet against the model you refresh with",
        );
        debug_assert_eq!(
            puppet.baked_generation(),
            model.generation(),
            "refreshed a cache with a puppet baked against a different model state; \
             tick the puppet against the model you refresh with",
        );
        let changed = self.generation != model.generation();
        if changed
            || !self
                .users
                .get(&set)
                .is_some_and(|r| Arc::ptr_eq(r, puppet.render_nodes()))
        {
            let mut next = if changed {
                SortedMap::new()
            } else {
                self.users.clone()
            };
            next.insert(set, Arc::clone(puppet.render_nodes()));
            self.install_users(renderer, model, next)?;
        }
        debug_assert!(
            self.agrees_with(puppet),
            "the cache and the puppet disagree on the order of the nodes",
        );

        let active = puppet.iter_deform_nodes().filter_map(|(idx, node)| {
            let NodeKind::Part(part) = &node.kind else {
                return None;
            };
            let deform = &part.deform;
            if !deform.moves() {
                return None;
            }
            let slot = self.mesh_slot_of_node(idx.0)?;
            let (min, max) = deform.span();
            let reach = min.abs().max(max.abs()).max_element();
            Some((slot, deform.generation(), deform.offsets(), reach))
        });
        renderer.stage_deforms(set, active)
    }

    pub(crate) fn node_of(&self, drawable: &DrawableInfo) -> Option<&NodeId> {
        match drawable.content {
            DrawableContent::Part { mesh_id, .. } => {
                let at = self.meshes.binary_search_by_key(&mesh_id, |m| m.slot);
                Some(&self.meshes[at.ok()?].id)
            }
            DrawableContent::Composite { node_id } => self.node_ids.get(node_id as usize),
        }
    }

    /// `None` for an unmapped part, or for an index past the textures this
    /// cache holds.
    pub(crate) fn texture_slot(&self, part: &PartData) -> Option<u32> {
        *self.texture_slots.get(part.albedo_texture?.0 as usize)?
    }

    pub fn collect_into(&mut self, puppet: &Puppet, render_list: &mut RenderList) {
        let mut collector = std::mem::take(&mut self.collector);
        collector.collect_into(self, puppet, render_list);
        self.collector = collector;
    }

    /// Apply after collection; the next collection restores the full list.
    pub fn retain_part_colors(
        &mut self,
        render_list: &mut RenderList,
        mut keep: impl FnMut(&NodeId) -> bool,
    ) {
        let retained = &mut self.retained_scratch;
        retained.clear();
        for mesh in &self.meshes {
            let slot = mesh.slot as usize;
            if retained.len() <= slot {
                retained.resize(slot + 1, false);
            }
            retained[slot] = keep(&mesh.id);
        }
        let retained = &*retained;
        let retain = |drawable: &DrawableInfo| match drawable.content {
            DrawableContent::Part { mesh_id, .. } => {
                retained.get(mesh_id as usize).copied().unwrap_or(false)
            }
            DrawableContent::Composite { .. } => true,
        };
        render_list.root_drawables.retain(retain);
        for children in render_list.composite_children.values_mut() {
            children.retain(retain);
        }
    }

    /// Walks every node; for debug assertions only.
    fn agrees_with(&self, puppet: &Puppet) -> bool {
        self.node_ids.len() == puppet.len()
            && self
                .node_ids
                .iter()
                .enumerate()
                .all(|(slot, id)| puppet.node_id(NodeIdx(slot as u32)) == Some(id))
    }

    /// Whole-cache: `Model::generation` cannot tell a transform from a tree
    /// change.
    pub(crate) fn stage(
        &self,
        renderer: &WgpuRenderer,
        model: &Model,
        resident: DenseSet,
    ) -> RendererResult<Option<Rebuild>> {
        if self.stats.rebuilds > 0
            && self.generation == model.generation()
            && self.resident == resident
        {
            return Ok(None);
        }
        let _span = tracing::trace_span!("render_cache::rebuild").entered();

        let nodes = model.nodes_in_order();
        let textures = albedos(model, &nodes, resident.iter());
        let wanted: Vec<_> = model
            .texture_ids()
            .iter()
            .enumerate()
            .filter(|(_, id)| textures.contains(id.as_str()))
            .filter_map(|(slot, id)| Some((id, model.texture(id)?, slot as u32)))
            .collect();
        debug_assert_eq!(
            wanted.len(),
            textures.len(),
            "a model's texture order named a texture it does not hold",
        );

        // Matched by Id, never by slot: deleting a texture shifts later slots.
        let previous = place_of_id(self.uploaded.iter().map(|up| up.id.as_str()));
        let mut uploaded = Vec::with_capacity(wanted.len());
        let mut moved = Vec::new();
        let mut fresh = Vec::new();
        // One total over kept and fresh textures, so a model cannot pass the
        // limit one edit at a time.
        let mut limits = LoadLimits::default();
        limits.decoded_texture_bytes = self.options.max_decoded_texture_bytes;
        let mut budget = LoadBudget::new(limits);
        for &(id, texture, slot) in &wanted {
            let previous = previous.get(id.as_str()).map(|at| &self.uploaded[*at]);
            if let Some(up) = previous.filter(|up| up.holds(texture)) {
                let [width, height] = up.source_size;
                budget.check_texture_dimensions(width, height)?;
                moved.push((up.slot, slot));
                uploaded.push(UploadedTexture { slot, ..up.clone() });
            } else {
                EncodedTexture::from(texture).charge(&mut budget)?;
                fresh.push((id, texture, slot));
            }
        }

        // Each is uploaded as soon as it is decoded, so that not all of them
        // are in memory at once. Nothing is released yet: a failed rebuild
        // leaves the previous build resident.
        let options = self.options;
        let upload = |&(id, texture, slot): &(&TexId, &ModelTexture, u32)| {
            upload(renderer, options, id, texture, slot, None)
        };
        let build = || renderer.pipelines().build_for_model(model);
        #[cfg(not(target_arch = "wasm32"))]
        let ((), fresh): (_, RendererResult<Vec<_>>) = {
            use rayon::prelude::*;
            rayon::join(build, || fresh.par_iter().map(upload).collect())
        };
        // A browser builds them on its own time, so ask before decoding.
        #[cfg(target_arch = "wasm32")]
        let fresh: RendererResult<Vec<_>> = {
            build();
            fresh.iter().map(upload).collect()
        };

        let mut uploads = Vec::new();
        for (texture, upload) in fresh? {
            uploads.push((texture.slot, upload));
            uploaded.push(texture);
        }
        sort_by_rank(&mut uploaded, |texture| texture.slot.into());
        Ok(Some(Rebuild {
            resident,
            nodes,
            uploaded,
            moved,
            fresh: uploads,
        }))
    }

    fn install(&mut self, renderer: &mut WgpuRenderer, model: &Model, staged: Rebuild) {
        let Rebuild {
            resident,
            nodes,
            uploaded,
            moved,
            fresh,
        } = staged;
        if self.stats.rebuilds == 0 {
            // Another cache may have used this renderer before.
            renderer.clear_meshes();
        }
        let same_model = self.generation == model.generation();
        self.stats.rebuilds += 1;
        self.stats.texture_uploads += fresh.len() as u64;
        self.stats.textures_kept += moved.len() as u64;
        renderer.retain_textures(&moved);
        renderer.install_textures(fresh);

        self.uploaded = uploaded;
        let places = place_of_id(self.uploaded.iter().map(|up| up.id.as_str()));
        let texture_of_id = |id: &TexId| Some(&self.uploaded[*places.get(id.as_str())?]);
        self.texture_slots = model
            .texture_ids()
            .iter()
            .map(|id| texture_of_id(id).map(|t| t.slot))
            .collect();
        self.resident = resident;
        self.node_ids = nodes;
        self.mesh_of_node = vec![None; self.node_ids.len()];
        let previous = place_of_id(self.meshes.iter().map(|up| up.id.as_str()));
        let mut meshes = Vec::new();
        let mut moved_or_new = Vec::new();
        let mut next_slot = 0;
        for (index, id) in self.node_ids.iter().enumerate() {
            let Some(ModelNodeKind::Part(part)) = model.node(id).map(|node| &node.kind) else {
                continue;
            };
            let authored = part.mesh();
            if authored.verts.is_empty() {
                continue;
            }
            let slot = next_slot;
            next_slot += 1;
            let node = NodeIdx(index as u32);
            if !self.resident.contains(node.0) {
                continue;
            }
            let uv_crop = part.albedo().and_then(|tex| texture_of_id(tex)?.uv_crop);
            // Serialized structure pushes have fresh storage for unchanged meshes.
            let kept = previous.get(id.as_str()).map(|at| &self.meshes[*at]);
            let kept = kept.filter(|up| {
                up.uv_crop == uv_crop
                    && (std::ptr::eq::<ClmMesh>(&*up.mesh, authored) || *up.mesh == *authored)
            });
            if kept.is_some() {
                self.stats.meshes_kept += 1;
            } else {
                self.stats.mesh_uploads += 1;
                if authored.uvs.is_empty() {
                    tracing::warn!(
                        node = %id,
                        "part mesh has no uvs; substituting (0,0) for every vertex",
                    );
                }
            }
            moved_or_new.push(kept.is_none_or(|up| up.slot != slot));
            self.mesh_of_node[index] = Some(slot);
            meshes.push(UploadedMesh {
                id: id.clone(),
                node,
                slot,
                mesh: part.shared_mesh(),
                uv_crop,
            });
        }

        let sources: Vec<_> = meshes
            .iter()
            .zip(moved_or_new)
            .map(|(up, fresh)| MeshSource {
                slot: up.slot,
                mesh: &up.mesh,
                uv_crop: up.uv_crop,
                fresh,
            })
            .collect();
        // One bad mesh must not blank every other part.
        for error in renderer.set_meshes(&sources, same_model) {
            let (MeshError::VertexUvMismatch { mesh_id, .. }
            | MeshError::IndexOutOfBounds { mesh_id, .. }) = error;
            self.stats.mesh_uploads -= 1;
            self.stats.meshes_skipped += 1;
            if let Ok(refused) = meshes.binary_search_by_key(&mesh_id, |up| up.slot) {
                let refused = meshes.remove(refused);
                self.mesh_of_node[refused.node.0 as usize] = None;
                tracing::warn!(node = %refused.id, "skipping mesh that failed upload: {error}");
            }
        }
        self.meshes = meshes;

        self.generation = model.generation();
    }
}

fn place_of_id<'a>(ids: impl Iterator<Item = &'a str>) -> HashMap<&'a str, usize> {
    ids.zip(0..).collect()
}

/// Allocates; a caller drawing every frame wants [`RenderCache::collect_into`].
#[must_use]
pub fn collect(cache: &RenderCache, puppet: &Puppet) -> RenderList {
    let mut render_list = RenderList::default();
    Collector::default().collect_into(cache, puppet, &mut render_list);
    render_list
}
