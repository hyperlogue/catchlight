//! Ordered composition of independent model tables on a shared device.
use super::*;
use crate::{DrawableInfo, MaskSourceData, PrepareOptions, RenderCache, RenderList};
use catchlight_core::{Model, NodeId, NodeIdx, Puppet};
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
    pub blend_mode: BlendMode,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SceneStats {
    pub filters: u32,
    pub isolations: u32,
    pub contributions: u32,
    pub max_reduction: u32,
    /// New colour textures for scene isolation, filtering and cropping this frame.
    pub intermediates_created: u32,
    pub models: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct BlurTier {
    pub reduction: u32,
    pub sigma: f32,
    pub size: (u32, u32),
}
impl BlurTier {
    pub fn choose((w, h): (u32, u32), sigma: f32, limit: u32, budget: u64) -> RendererResult<Self> {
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
            if Self::fits(size, limit, budget) {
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
    filter: Option<Filter>,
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
    size: (u32, u32),
    targets: FrameTargets,
    plane: Option<CompositeTexture>,
    isolated: Option<CompositeTexture>,
    horizontal: Option<CompositeTexture>,
}
fn buffer(
    base: &WgpuRenderer,
    slot: &mut Option<CompositeTexture>,
    stats: &mut SceneStats,
    size: (u32, u32),
) -> CompositeTexture {
    if let Some(t) = slot
        && (t.texture.width(), t.texture.height()) == size
    {
        return t.clone();
    }
    stats.intermediates_created += 1;
    let t = CompositeTexture::new(&base.shared, &base.device, size.0, size.1);
    *slot = Some(t.clone());
    t
}
struct Piece {
    model: u64,
    list: RenderList,
    item: SceneItem,
    tier: BlurTier,
}
impl Piece {
    fn project(&mut self, frame: crate::Framing, size: (u32, u32), tier: BlurTier) {
        let scale = Vec2::new(
            size.0 as f32 / tier.size.0 as f32,
            size.1 as f32 / tier.size.1 as f32,
        ) / tier.reduction as f32;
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
            filter: None,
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
    fn prepare_passes(&mut self, pieces: &[Piece], size: (u32, u32), limit: u32) {
        for scratch in self.padded.values_mut() {
            scratch.size = (0, 0);
        }
        // One common blit plus at most two kernels per filtered contribution.
        let mut uniforms = 1;
        for piece in pieces.iter().filter(|p| p.item.sigma > 0.) {
            uniforms += 2;
            let tier = piece.tier;
            let pool = self.pool(tier);
            let scratch = self.padded.entry(pool).or_default();
            let extent = match pool {
                Pool::Exact(extent) => extent,
                Pool::Reduction(_) => tier.pooled_size(size, limit, self.scratch_budget),
            };
            scratch.size = scratch.size.max(extent);
        }
        self.padded.retain(|_, s| s.size != (0, 0));
        self.base.begin_frame_uniforms(uniforms, false);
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
            if !item.offset.is_finite() || !item.sigma.is_finite() || item.sigma < 0. {
                return Err(RendererError::Scene("invalid plane optics".into()));
            }
            if is_dst_in_shader(item.blend_mode)
                && target
                    .copy_source(self.base.shared.surface_format)
                    .is_none()
            {
                return Err(RendererError::Scene(
                    "overlay requires copyable target".into(),
                ));
            }
            let tier = if item.sigma > 0. {
                BlurTier::choose(size, item.sigma, limit, self.scratch_budget)?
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
                model: 0,
                list: RenderList::default(),
            });
        }
        self.collect(instances, &mut pieces)?;
        pieces.retain(|p| !p.list.root_drawables.is_empty());
        self.prepare_passes(&pieces, size, limit);
        let mut stats = SceneStats {
            models: self.tables.len(),
            max_reduction: 1,
            ..Default::default()
        };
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
        self.base
            .explicit_clear_pass(&mut encoder, target.view(), clear, "Scene output");
        let uniform = self
            .base
            .write_part_uniform(1., glam::Vec3::ONE, glam::Vec3::ZERO, 0.5);
        for run in pieces.chunk_by_mut(|a, b| {
            a.item.plane == b.item.plane
                && a.item.sigma == b.item.sigma
                && a.item.blend_mode == BlendMode::Normal
                && b.item.blend_mode == BlendMode::Normal
        }) {
            let item = run[0].item;
            let mut tier = run[0].tier;
            let scratch = if item.sigma > 0. {
                let pool = self.pool(tier);
                let padded = self.padded.entry(pool).or_default();
                tier.size = padded.size;
                padded
            } else {
                &mut self.output
            };
            stats.max_reduction = stats.max_reduction.max(tier.reduction);
            let separate = item.blend_mode != BlendMode::Normal;
            let group = (separate || item.sigma > 0.)
                .then(|| buffer(&self.base, &mut scratch.plane, &mut stats, tier.size));
            let dest = group
                .as_ref()
                .map_or(target, |s| RenderTarget::copyable(&s.view));
            if let Some(b) = &group {
                self.base.explicit_clear_pass(
                    &mut encoder,
                    &b.view,
                    wgpu::Color::TRANSPARENT,
                    "Scene plane",
                );
            }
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
                let view = source
                    .as_ref()
                    .map_or(dest, |s| RenderTarget::copyable(&s.view));
                table.renderer.record_frame(
                    (!table.used).then_some(0),
                    &[&p.list],
                    &mut encoder,
                    view,
                    &mut scratch.targets,
                    isolate.then_some(wgpu::Color::TRANSPARENT),
                );
                table.used = true;
                stats.contributions += 1;
                if let Some(src) = source {
                    stats.isolations += 1;
                    scratch.blit(
                        &mut self.base,
                        &mut encoder,
                        dest,
                        &src,
                        BlendMode::Normal,
                        uniform,
                    );
                }
            }
            if let Some(mut source) = group {
                if item.sigma > 0. {
                    let filter = self.filter.get_or_insert_with(|| Filter::new(&self.base));
                    let tmp = buffer(&self.base, &mut scratch.horizontal, &mut stats, tier.size);
                    let out = buffer(&self.base, &mut self.output.plane, &mut stats, size);
                    let scale = Vec2::new(
                        size.0 as f32 / tier.size.0 as f32,
                        size.1 as f32 / tier.size.1 as f32,
                    ) / tier.reduction as f32;
                    // A linear sample at the weighted midpoint of two adjacent
                    // texels gives both Gaussian taps. Upsampling the final
                    // crop moves the sample grid off texel centres.
                    let vertical_taps = if tier.reduction == 1 { 2. } else { 1. };
                    filter.pass(
                        &mut self.base,
                        &mut encoder,
                        &source,
                        &tmp,
                        [1., 0., tier.sigma, 2., 1., 1., 0., 0.],
                    );
                    filter.pass(
                        &mut self.base,
                        &mut encoder,
                        &tmp,
                        &out,
                        [0., 1., tier.sigma, vertical_taps, scale.x, scale.y, 0., 0.],
                    );
                    source = out;
                    stats.filters += 1;
                }
                self.output.blit(
                    &mut self.base,
                    &mut encoder,
                    target,
                    &source,
                    item.blend_mode,
                    uniform,
                );
            }
        }
        self.base.flush_part_uniform_writes();
        self.base.frame_sizing_closed = false;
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
        base: &mut WgpuRenderer,
        encoder: &mut wgpu::CommandEncoder,
        target: RenderTarget<'_>,
        source: &CompositeTexture,
        mode: BlendMode,
        uniform: u32,
    ) {
        let viewport = target.viewport();
        let FrameScratch {
            target_mask,
            slot_mask,
            composites,
            snapshots,
        } = self
            .targets
            .prepare(&base.shared, &base.device, target.size(), target.size());
        let target = Dest {
            view: target.view(),
            texture: target.copy_source(base.shared.surface_format),
            viewport,
            partial: false,
            mask: target_mask,
        };
        let blit = Blit {
            source,
            part_uniform_offset: uniform,
            scissor: None,
        };
        if let Some(shader) = ShaderBlend::of(mode) {
            snapshots.reset();
            let mut ctx = PassCtx {
                encoder,
                list: &RenderList::default(),
                slot_mask,
                composites,
                snapshots: Some(snapshots),
                target,
                labels: &ROOT_PASSES,
            };
            base.blit_composite_dst_in_shader(&mut ctx, blit, shader);
        } else {
            base.blit_composite(encoder, blit, target, mode);
        }
    }
}

struct Filter(wgpu::RenderPipeline);

impl Filter {
    fn new(base: &WgpuRenderer) -> Self {
        let device = &base.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Gaussian plane filter"),
            source: wgpu::ShaderSource::Wgsl(
                r"
struct Vertex { @builtin(position) position:vec4f, @location(0) uv:vec2f }
@vertex fn vs(@builtin(vertex_index) id:u32)->Vertex{
    let uv=vec2f(f32((id<<1u)&2u),f32(id&2u));
    return Vertex(vec4f(uv*vec2f(2.,-2.)+vec2f(-1.,1.),0.,1.),uv);
}
struct Kernel { axis:vec2f, sigma:f32, taps:f32, crop:vec2f, pad:vec2f }
@group(0) @binding(0) var source:texture_2d<f32>;
@group(0) @binding(1) var linear_sampler:sampler;
@group(0) @binding(2) var<uniform> kernel:Kernel;
@fragment fn fs(in:Vertex)->@location(0) vec4f{
    let uv=(in.uv-vec2f(0.5))*kernel.crop+vec2f(0.5);
    let unit=kernel.axis/vec2f(textureDimensions(source));
    var total=textureSampleLevel(source,linear_sampler,uv,0.);
    var weight=1.;
    let radius=i32(ceil(3.*kernel.sigma));
    let taps=i32(kernel.taps);
    for(var i=1;i<=radius;i+=taps){
        let a=f32(i)/kernel.sigma;
        let b=f32(i+1)/kernel.sigma;
        let w0=exp(-0.5*a*a);
        let w1=select(0.,exp(-0.5*b*b),taps==2 && i<radius);
        let w=w0+w1;
        let shift=(f32(i)+w1/max(w,1e-20))*unit;
        total+=w*(textureSampleLevel(source,linear_sampler,uv-shift,0.)+
                  textureSampleLevel(source,linear_sampler,uv+shift,0.));
        weight+=2.*w;
    }
    return total/weight;
}
"
                .into(),
            ),
        });
        Self(
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Gaussian blur"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    targets: &[Some(base.shared.surface_format.into())],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            }),
        )
    }
    fn pass(
        &self,
        base: &mut WgpuRenderer,
        encoder: &mut wgpu::CommandEncoder,
        source: &CompositeTexture,
        dest: &CompositeTexture,
        data: [f32; 8],
    ) {
        // Each pass needs a distinct aligned slot until the submit completes.
        const { assert!(size_of::<[f32; 8]>() <= size_of::<PartUniform>()) };
        let offset = base.part_uniforms.reserve(base.shared.part_uniform_stride);
        let bytes = bytemuck::cast_slice(&data);
        base.part_uniforms.write(offset, bytes);
        let group = base.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Gaussian source"),
            layout: &self.0.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&source.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&base.shared.blit_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: base.part_uniforms.buffer(),
                        offset,
                        size: wgpu::BufferSize::new(bytes.len() as u64),
                    }),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Gaussian filter pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &dest.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.0);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}
