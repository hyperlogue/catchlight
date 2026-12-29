//! Ordered composition of independent model tables on a shared device.
mod cache;
mod disk;
mod filter;

use super::blend::reads_behind;
use super::paint::Painter;
use super::table::{Appearance, PAGE, PAGE_BYTES, PartRecord};
use super::targets::CompositeTexture;
use super::{
    DeformSet, FrameTargets, RenderStats, RenderTarget, RendererError, RendererResult, WgpuRenderer,
};
use crate::{DrawableInfo, MaskSourceData, PrepareOptions, RenderCache, RenderList};
use catchlight_core::{BlendMode, Model, NodeId, NodeIdx, Puppet};
use glam::{Mat4, Vec2};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

#[derive(Debug)]
pub struct SceneInstance<'a> {
    pub model: &'a Model,
    pub puppet: &'a Puppet,
    /// For each drawable root, the index of its ordered contribution.
    pub routes: &'a HashMap<NodeId, usize>,
}
#[derive(Debug, Clone, Copy)]
pub struct SceneItem {
    pub plane: usize,
    pub sigma: f32,
    pub offset: Vec2,
    /// Magnification relative to the shared view, about its optical center.
    pub scale: f32,
    pub blend_mode: BlendMode,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SceneStats {
    /// Filtered runs sampled from an existing image instead of redrawn.
    pub blur_cache_hits: u32,
    pub filters: u32,
    pub isolations: u32,
    pub contributions: u32,
    pub max_reduction: u32,
    /// New colour textures for scene isolation, filtering and cropping this frame.
    pub intermediates_created: u32,
    pub models: usize,
}

/// Scene-wide defocus filter. Independent of the authored camera and depth planes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlurMode {
    #[default]
    Gaussian,
    /// Uniform circular aperture of radius 2σ, matching the Gaussian's
    /// variance on each axis. Large disks use a lower-resolution plane.
    Disk,
}

#[derive(Clone, Copy, Debug)]
pub struct BlurTier {
    pub reduction: u32,
    pub sigma: f32,
    pub size: (u32, u32),
}
impl BlurTier {
    pub fn choose((w, h): (u32, u32), sigma: f32, limit: u32, budget: u64) -> RendererResult<Self> {
        Self::for_mode((w, h), sigma, limit, budget, BlurMode::Gaussian)
    }

    fn for_mode(
        (w, h): (u32, u32),
        sigma: f32,
        limit: u32,
        budget: u64,
        mode: BlurMode,
    ) -> RendererResult<Self> {
        if sigma < 0. || !sigma.is_finite() || w == 0 || h == 0 || w.max(h) > limit {
            return Err(RendererError::Scene(
                "invalid blur or output dimensions".into(),
            ));
        }
        let mut k = 1;
        loop {
            let s = sigma / k as f32;
            let pad = (3. * s).ceil() as u32;
            let padded = |v: u32| v.div_ceil(k).saturating_add(pad.saturating_mul(2));
            let size = (padded(w), padded(h));
            // Bound quadratic disk sampling on large focus pulls. The existing
            // projection and crop preserve the radius in output pixels.
            if (mode == BlurMode::Gaussian || s <= disk::MAX_SIGMA as f32)
                && Self::fits(size, limit, budget)
            {
                return Ok(Self {
                    reduction: k,
                    sigma: s,
                    size,
                });
            }
            if k >= w.max(h) {
                return Err(RendererError::Scene(
                    "blur exceeds device or scratch budget".into(),
                ));
            }
            k *= 2;
        }
    }

    fn fits((w, h): (u32, u32), limit: u32, budget: u64) -> bool {
        w.max(h) <= limit && u64::from(w) * u64::from(h) <= budget / 16
    }

    // During a focus pull the required border can change every frame.
    // Round each side up by less than 1/64 of the short axis, without
    // changing the sampling grid, kernel, quality tier or memory limit.
    fn pooled_size(self, (w, h): (u32, u32), limit: u32, budget: u64) -> (u32, u32) {
        let step = w.min(h).div_ceil(self.reduction).div_ceil(64);
        let pad = (self.size.0 - w.div_ceil(self.reduction)) / 2;
        let extra = 2 * (pad.next_multiple_of(step) - pad);
        let rounded = (self.size.0 + extra, self.size.1 + extra);
        if Self::fits(rounded, limit, budget) {
            rounded
        } else {
            self.size
        }
    }
}

struct Table {
    renderer: WgpuRenderer,
    cache: RenderCache,
    users: Vec<(DeformSet, Arc<[NodeIdx]>)>,
    used: bool,
}
impl Table {
    fn new(
        base: &WgpuRenderer,
        instances: &[&SceneInstance<'_>],
        options: PrepareOptions,
    ) -> RendererResult<Self> {
        let mut renderer = WgpuRenderer::from_pipelines(
            base.device.clone(),
            base.queue.clone(),
            base.shared.clone(),
        );
        let users: Vec<_> = instances
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let set = if i == 0 {
                    renderer.first_deform_set()
                } else {
                    renderer.acquire_deform_set()
                };
                (set, p.puppet.render_nodes().clone())
            })
            .collect();
        let cache = RenderCache::prepare_many(
            &mut renderer,
            instances[0].model,
            options,
            users.iter().cloned().collect(),
            instances[0].puppet,
        )?;
        Ok(Self {
            renderer,
            cache,
            users,
            used: false,
        })
    }
}

pub struct SceneRenderer {
    base: WgpuRenderer,
    tables: HashMap<u64, Table>,
    output: Scratch,
    padded: BTreeMap<Pool, Scratch>,
    exact_borders: bool,
    filters: filter::Filters,
    blurred: Vec<Option<cache::Entry>>,
    /// Byte limit for retained filtered planes. Zero disables reuse.
    pub blur_cache_budget: u64,
    pub blur_mode: BlurMode,
    pub scratch_budget: u64,
    pub force_isolation: bool,
    options: PrepareOptions,
}
impl std::fmt::Debug for SceneRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SceneRenderer")
            .field("models", &self.tables.len())
            .finish_non_exhaustive()
    }
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Pool {
    Reduction(u32),
    Exact((u32, u32)),
}

#[derive(Default)]
struct Scratch {
    used: bool,
    size: (u32, u32),
    targets: FrameTargets,
    plane: Option<CompositeTexture>,
    isolated: Option<CompositeTexture>,
    intermediate: Option<CompositeTexture>,
}
fn buffer(
    base: &WgpuRenderer,
    slot: &mut Option<CompositeTexture>,
    stats: &mut SceneStats,
    size: (u32, u32),
) -> CompositeTexture {
    if let Some(t) = slot
        && t.size() == size
    {
        return t.clone();
    }
    stats.intermediates_created += 1;
    let t = CompositeTexture::new(&base.shared, &base.device, size);
    *slot = Some(t.clone());
    t
}
struct Piece {
    model: u64,
    list: RenderList,
    item: SceneItem,
    tier: BlurTier,
    crop: Option<cache::Crop>,
}
impl Piece {
    fn same_run(a: &Self, b: &Self) -> bool {
        a.item.plane == b.item.plane
            && a.item.sigma == b.item.sigma
            && a.item.blend_mode == BlendMode::Normal
            && b.item.blend_mode == BlendMode::Normal
    }

    fn project(&mut self, frame: crate::Framing, size: (u32, u32), tier: BlurTier) {
        let scale = Vec2::new(
            size.0 as f32 / tier.size.0 as f32,
            size.1 as f32 / tier.size.1 as f32,
        ) / tier.reduction as f32
            * self.item.scale;
        let m = Mat4::from_translation(frame.center.extend(0.))
            * Mat4::from_scale(scale.extend(1.))
            * Mat4::from_translation((self.item.offset - frame.center).extend(0.));
        for draw in self
            .list
            .root_drawables
            .iter_mut()
            .chain(self.list.composite_children.values_mut().flatten())
        {
            let masks = match draw {
                DrawableInfo::Part {
                    transform,
                    mask_sources,
                    ..
                } => {
                    *transform = m * *transform;
                    mask_sources
                }
                DrawableInfo::Composite { mask_sources, .. } => mask_sources,
            };
            for mask in masks {
                if let MaskSourceData::Part { transform, .. } = mask {
                    *transform = m * *transform;
                }
            }
        }
        for source in self.list.composite_mask_sources.values_mut() {
            for p in &mut source.parts {
                p.transform = m * p.transform;
            }
        }
    }
}

impl SceneRenderer {
    #[must_use]
    pub fn new(base: &WgpuRenderer, options: PrepareOptions) -> Self {
        Self {
            base: WgpuRenderer::from_pipelines(
                base.device.clone(),
                base.queue.clone(),
                base.shared.clone(),
            ),
            tables: HashMap::new(),
            output: Scratch::default(),
            padded: BTreeMap::new(),
            // WebGL2 can change edge samples when a textured mesh is drawn
            // into an oversized viewport, even for a subpixel kernel.
            exact_borders: cfg!(target_arch = "wasm32")
                && base.device.adapter_info().backend == wgpu::Backend::Gl,
            filters: filter::Filters::default(),
            blurred: Vec::new(),
            blur_cache_budget: 64 * 1024 * 1024,
            blur_mode: BlurMode::default(),
            scratch_budget: 256 * 1024 * 1024,
            force_isolation: false,
            options,
        }
    }
    /// Cumulative uploads and current resident texture count for one model.
    pub fn cache_stats(&self, model: &Model) -> Option<(crate::CacheStats, usize)> {
        let cache = &self.tables.get(&model.identity())?.cache;
        Some((cache.stats(), cache.texture_count()))
    }

    /// Prepare every changed model before publishing any of its table changes.
    pub fn prepare(&mut self, instances: &[SceneInstance<'_>]) -> RendererResult<()> {
        let mut groups: HashMap<u64, Vec<&SceneInstance<'_>>> = HashMap::new();
        for p in instances {
            let group = groups.entry(p.model.identity()).or_default();
            if p.model.identity() != p.puppet.model_identity()
                || p.model.generation() != p.puppet.baked_generation()
                || group
                    .first()
                    .is_some_and(|a| a.model.generation() != p.model.generation())
            {
                return Err(RendererError::Scene("stale scene instance".into()));
            }
            group.push(p);
        }
        let mut new_tables = Vec::new();
        let mut changes = Vec::new();
        for (&id, actors) in &groups {
            let Some(table) = self.tables.get(&id) else {
                new_tables.push((id, Table::new(&self.base, actors, self.options)?));
                continue;
            };
            let model = actors[0].model;
            if table.cache.generation() == model.generation()
                && table.users.len() == actors.len()
                && table
                    .users
                    .iter()
                    .zip(actors)
                    .all(|((_, active), a)| Arc::ptr_eq(active, a.puppet.render_nodes()))
            {
                continue;
            }
            let resident = actors
                .iter()
                .flat_map(|a| a.puppet.render_nodes().iter().copied())
                .collect();
            let staged = table.cache.stage(&table.renderer, model, resident)?;
            changes.push((id, actors, staged));
        }
        // Dense mesh and texture slots only identify artwork in this table layout.
        if !changes.is_empty() || !new_tables.is_empty() || self.tables.len() != groups.len() {
            self.blurred.clear();
        }
        for (id, actors, staged) in changes {
            let table = self
                .tables
                .get_mut(&id)
                .ok_or_else(|| RendererError::Scene("missing model table".into()))?;
            for (set, _) in table.users.drain(actors.len().min(table.users.len())..) {
                table.renderer.release_deform_set(set)?;
            }
            for (i, actor) in actors.iter().enumerate() {
                let nodes = actor.puppet.render_nodes().clone();
                if let Some((_, prior)) = table.users.get_mut(i) {
                    *prior = nodes;
                } else {
                    table
                        .users
                        .push((table.renderer.acquire_deform_set(), nodes));
                }
            }
            table.cache.commit_users(
                &mut table.renderer,
                actors[0].model,
                table.users.iter().cloned().collect(),
                staged,
            )?;
        }
        self.tables.retain(|id, _| groups.contains_key(id));
        self.tables.extend(new_tables);
        Ok(())
    }
    fn collect(
        &mut self,
        instances: &[SceneInstance<'_>],
        pieces: &mut [Piece],
    ) -> RendererResult<()> {
        self.prepare(instances)?;
        let mut next = HashMap::<u64, usize>::new();
        for p in instances {
            let id = p.model.identity();
            let table = self
                .tables
                .get_mut(&id)
                .ok_or_else(|| RendererError::Scene("missing model table".into()))?;
            let count = next.entry(id).or_default();
            let (set, _) = &table.users[*count];
            *count += 1;
            let mut list = RenderList::default();
            table
                .cache
                .refresh_puppet(&mut table.renderer, p.model, p.puppet, *set, &mut list)?;
            for draw in std::mem::take(&mut list.root_drawables) {
                let Some(&slot) = table.cache.node_of(&draw).and_then(|n| p.routes.get(n)) else {
                    continue;
                };
                let piece = pieces
                    .get_mut(slot)
                    .ok_or_else(|| RendererError::Scene("missing contribution".into()))?;
                piece.model = id;
                piece.list.deform_set = Some(*set);
                piece.list.root_drawables.push(draw);
            }
            for piece in pieces
                .iter_mut()
                .filter(|q| q.model == id && q.list.deform_set == Some(*set))
            {
                // Each Composite belongs to exactly one contribution. Its stencil
                // sources may also be used by siblings elsewhere on the plane.
                let mut pending: Vec<_> = piece.list.root_drawables.iter().collect();
                let mut children = BTreeMap::new();
                while let Some(d) = pending.pop() {
                    let masks = match d {
                        DrawableInfo::Composite {
                            node_id,
                            mask_sources,
                            ..
                        } => {
                            let nested = list.composite_children(*node_id);
                            pending.extend(nested);
                            children.insert(*node_id, nested.to_vec());
                            mask_sources
                        }
                        DrawableInfo::Part { mask_sources, .. } => mask_sources,
                    };
                    for mask in masks {
                        if let MaskSourceData::Composite { node_id, .. } = mask
                            && let Some(s) = list.composite_mask_source(*node_id)
                        {
                            piece
                                .list
                                .composite_mask_sources
                                .entry(*node_id)
                                .or_insert_with(|| s.clone());
                        }
                    }
                }
                piece.list.composite_children = children;
            }
        }
        Ok(())
    }

    const fn pool(&self, tier: BlurTier) -> Pool {
        if self.exact_borders {
            Pool::Exact(tier.size)
        } else {
            Pool::Reduction(tier.reduction)
        }
    }

    // Equal reduction factors share a texel grid. Extending every border to
    // the widest kernel keeps the projection centred and avoids reallocating
    // colour, stencil and snapshot textures between passes of one submit.
    // Returns the first page of the filters' kernels.
    fn prepare_passes(&mut self, pieces: &[Piece], size: (u32, u32), limit: u32) -> usize {
        // Keep the widest border for this viewport. Zoom can alternate
        // between neighboring kernel sizes and cached/uncached frames.
        if self.output.size != size {
            self.output.size = size;
            self.padded.clear();
        }
        for scratch in self.padded.values_mut() {
            scratch.used = false;
            if !BlurTier::fits(scratch.size, limit, self.scratch_budget) {
                scratch.size = (0, 0);
            }
        }
        // The plain blit and every crop, then the kernel of each filter pass.
        let mut blits = 1;
        let mut kernels = 0;
        for run in pieces.chunk_by(Piece::same_run) {
            let tier = run[0].tier;
            if run[0].item.sigma == 0. {
                continue;
            }
            blits += usize::from(run[0].crop.is_some());
            kernels += filter::passes(self.blur_mode, tier);
            let pool = self.pool(tier);
            let scratch = self.padded.entry(pool).or_default();
            let extent = match pool {
                Pool::Exact(extent) => extent,
                Pool::Reduction(_) => tier.pooled_size(size, limit, self.scratch_budget),
            };
            scratch.used = true;
            scratch.size = scratch.size.max(extent);
        }
        self.padded.retain(|_, s| s.used);
        let WgpuRenderer {
            device,
            queue,
            shared,
            tables,
            ..
        } = &mut self.base;
        let blit_pages = blits.div_ceil(PAGE);
        tables.restart();
        tables.reserve(device, queue, shared, (blit_pages + kernels) * PAGE);
        blit_pages
    }

    pub fn render(
        &mut self,
        instances: &[SceneInstance<'_>],
        items: &[SceneItem],
        frame: crate::Framing,
        target: RenderTarget<'_>,
        clear: wgpu::Color,
    ) -> RendererResult<SceneStats> {
        let vp = target.viewport();
        let size = (vp.width, vp.height);
        if !frame.center.is_finite()
            || !frame.height.is_finite()
            || frame.height <= 0.
            || size != target.size()
        {
            return Err(RendererError::Scene(
                "invalid scene framing or partial target".into(),
            ));
        }
        let limit = self.base.max_texture_dimension();
        let mut pieces = Vec::with_capacity(items.len());
        for &item in items {
            if !item.offset.is_finite()
                || !item.scale.is_finite()
                || item.scale <= 0.
                || !item.sigma.is_finite()
                || item.sigma < 0.
            {
                return Err(RendererError::Scene("invalid plane optics".into()));
            }
            if reads_behind(item.blend_mode)
                && target
                    .copy_source(self.base.shared.surface_format)
                    .is_none()
            {
                return Err(RendererError::Scene(
                    "overlay requires copyable target".into(),
                ));
            }
            let tier = if item.sigma > 0. {
                BlurTier::for_mode(size, item.sigma, limit, self.scratch_budget, self.blur_mode)?
            } else {
                BlurTier {
                    size,
                    reduction: 1,
                    sigma: 0.,
                }
            };
            pieces.push(Piece {
                item,
                tier,
                crop: None,
                model: 0,
                list: RenderList::default(),
            });
        }
        self.collect(instances, &mut pieces)?;
        pieces.retain(|p| !p.list.root_drawables.is_empty());
        let mut stats = SceneStats {
            models: self.tables.len(),
            max_reduction: 1,
            ..Default::default()
        };
        self.prepare_cache(&mut pieces, frame, size, limit, &mut stats);
        let mut kernel_page = self.prepare_passes(&pieces, size, limit);
        let mut encoder =
            self.base
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("Scene"),
                });
        let camera = crate::create_orthographic_camera_at(
            frame.height,
            vp.width as f32 / vp.height as f32,
            frame.center,
        );
        for table in self.tables.values_mut() {
            table.renderer.update_camera(camera);
            table.used = false;
        }
        const PLAIN: u32 = 0;
        let mut next_blit = PLAIN;
        let mut blit = |base: &mut WgpuRenderer, record| {
            base.tables.page(0)[next_blit as usize] = record;
            next_blit += 1;
            next_blit - 1
        };
        blit(
            &mut self.base,
            PartRecord::blit(Vec2::ZERO, Vec2::ONE, Appearance::PLAIN),
        );
        let mut clear = Some(clear);
        for run in pieces.chunk_by_mut(Piece::same_run) {
            let item = run[0].item;
            let mut tier = run[0].tier;
            stats.max_reduction = stats.max_reduction.max(tier.reduction);
            let crop = run[0].crop.take();
            let record = crop
                .as_ref()
                .map_or(PLAIN, |crop| blit(&mut self.base, crop.record()));
            if let Some(cached) = &crop
                && cached.hit
            {
                let blend = item.blend_mode;
                self.output.blit(
                    &self.base,
                    &mut encoder,
                    (target, clear.take()),
                    (&cached.image, record, blend),
                );
                stats.blur_cache_hits += 1;
                continue;
            }
            let (scratch, filtered) = if item.sigma > 0. {
                let pool = self.pool(tier);
                let padded = self.padded.entry(pool).or_default();
                tier.size = padded.size;
                (padded, Some(&mut self.output.plane))
            } else {
                (&mut self.output, None)
            };
            let separate = item.blend_mode != BlendMode::Normal;
            let group = (separate || filtered.is_some())
                .then(|| buffer(&self.base, &mut scratch.plane, &mut stats, tier.size));
            let mut transparent = Some(wgpu::Color::TRANSPARENT);
            let (dest, clear_dest) = match &group {
                Some(plane) => (RenderTarget::copyable(&plane.view), &mut transparent),
                None => (target, &mut clear),
            };
            for p in run {
                p.project(frame, size, tier);
                let isolate = !separate
                    && (self.force_isolation
                        || p.list
                            .root_drawables
                            .iter()
                            .any(|d| d.blend_mode() != BlendMode::Normal));
                let source = isolate
                    .then(|| buffer(&self.base, &mut scratch.isolated, &mut stats, tier.size));
                let table = self
                    .tables
                    .get_mut(&p.model)
                    .ok_or_else(|| RendererError::Scene("missing resource table".into()))?;
                let (view, clear_view) = match &source {
                    Some(own) => (
                        RenderTarget::copyable(&own.view),
                        Some(wgpu::Color::TRANSPARENT),
                    ),
                    None => (dest, clear_dest.take()),
                };
                table.renderer.record_frame(
                    !table.used,
                    &[&p.list],
                    &mut encoder,
                    view,
                    &mut scratch.targets,
                    clear_view,
                );
                table.used = true;
                stats.contributions += 1;
                if let Some(own) = source {
                    stats.isolations += 1;
                    scratch.blit(
                        &self.base,
                        &mut encoder,
                        (dest, clear_dest.take()),
                        (&own, PLAIN, BlendMode::Normal),
                    );
                }
            }
            if let Some(mut source) = group {
                if let Some(filtered) = filtered {
                    let out = match crop {
                        Some(cached) => cached.image,
                        None => buffer(&self.base, filtered, &mut stats, size),
                    };
                    let filter = self.filters.get(&self.base, self.blur_mode);
                    let passes = filter::passes(self.blur_mode, tier);
                    let between = (passes == 2).then(|| {
                        buffer(&self.base, &mut scratch.intermediate, &mut stats, tier.size)
                    });
                    let images: Vec<_> = std::iter::once(&source)
                        .chain(&between)
                        .chain([&out])
                        .collect();
                    filter.apply(&mut self.base, &mut encoder, &images, tier, kernel_page);
                    kernel_page += passes;
                    source = out;
                    stats.filters += 1;
                }
                self.output.blit(
                    &self.base,
                    &mut encoder,
                    (target, clear.take()),
                    (&source, record, item.blend_mode),
                );
            }
        }
        if let Some(clear) = clear {
            self.output.clear(&self.base, &mut encoder, target, clear);
        }
        self.base.tables.upload(&self.base.queue);
        self.base.queue.submit([encoder.finish()]);
        if self.exact_borders {
            // Distinct radii may need many sizes. Only retain as many as
            // fit the same scratch budget used for selecting a tier.
            let mut available = self.scratch_budget / 16;
            self.padded.retain(|_, scratch| {
                let (w, h) = scratch.size;
                let cost = u64::from(w) * u64::from(h);
                if cost > available {
                    return false;
                }
                available -= cost;
                true
            });
        }
        Ok(stats)
    }
}

impl Scratch {
    fn blit(
        &mut self,
        base: &WgpuRenderer,
        encoder: &mut wgpu::CommandEncoder,
        (target, clear): (RenderTarget<'_>, Option<wgpu::Color>),
        (source, record, blend): (&CompositeTexture, u32, BlendMode),
    ) {
        let mut canvas = self
            .targets
            .canvas(&base.shared, &base.device, target, clear);
        Painter::new(
            base,
            encoder,
            &mut self.targets,
            &mut RenderStats::default(),
        )
        .blit(&mut canvas, source, record, blend);
    }

    fn clear(
        &mut self,
        base: &WgpuRenderer,
        encoder: &mut wgpu::CommandEncoder,
        target: RenderTarget<'_>,
        color: wgpu::Color,
    ) {
        let mut canvas = self
            .targets
            .canvas(&base.shared, &base.device, target, Some(color));
        base.begin_pass(encoder, &mut RenderStats::default(), &mut canvas);
    }
}
