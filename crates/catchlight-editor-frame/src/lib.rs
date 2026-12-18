//! Draws one native Editor [`Scene`] into a wgpu texture: its background,
//! the posed model through its camera, and its overlay primitives above.
//! A frame may sit anywhere in the texture and be cut to part of it, so
//! a compare draws its two scenes into one viewport, one after the other.
//!
//! A frame is two calls. [`FrameRenderer::prepare`] runs with the scene
//! locked: it advances the puppet, reports whether it is still moving,
//! brings the model's GPU copy up to date and copies out everything the
//! frame draws. [`FrameRenderer::draw`] runs with the scene unlocked and
//! encodes and submits the frame into the caller's texture view. The caller
//! owns the device, the queue, the thread, the surface and presenting.
//!
//! # Colour
//!
//! The model draws as the web editor's canvas draws it: into an sRGB
//! texture over the opaque background, blending in linear light. That
//! texture is then written to the target as sRGB-encoded values. Overlay
//! colours are sRGB with straight alpha and blend in encoded values, as a
//! browser composites SVG over the canvas, so on an 8-bit non-sRGB target
//! (what a native viewport presents) every colour lands as specified. On an
//! sRGB target opaque colours still land exactly; translucent overlays then
//! blend in linear light.

mod gpu;
mod shapes;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use catchlight_core::{EncodedTexture, Model, Puppet, TexId, Vec2};
use catchlight_editor_workbench::panels::scene::Preview;
use catchlight_editor_workbench::{
    Backdrop, Background, Content, Look, OverlayStyle, Primitive, Scene,
};
use catchlight_scene_render::RenderComposition as _;
use catchlight_wgpu::{
    FrameTargets, PipelineOptions, PrepareOptions, RenderCache, RenderList, RenderTarget,
    RendererError, WgpuRenderer, create_orthographic_camera_at,
};

use gpu::{FrameUniform, Growing, Pipelines, STAGE_FORMAT, Shared, Stage};
use shapes::{Batch, Batches};

/// How many scenes keep their model's textures on the GPU while another is
/// drawn, unless [`FrameRenderer::set_kept_scenes`] says otherwise.
pub const KEPT_SCENES: usize = 4;

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error(transparent)]
    Render(#[from] RendererError),
    #[error("{0}")]
    Preview(String),
}

/// Where a frame is drawn.
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    pub view: &'a wgpu::TextureView,
    /// The view's format, which may differ from its texture's in
    /// sRGB-ness.
    pub format: wgpu::TextureFormat,
    /// The frame's size in pixels. It fills this much of the view from
    /// [`Self::origin`], cut to the view's texture.
    pub size: [u32; 2],
    /// Where the frame's top-left corner sits in the view, in pixels.
    pub origin: [u32; 2],
    /// The part of the view the frame draws on, `[x, y, width, height]` in
    /// the view's pixels; `None` for all of it. Nothing outside it is
    /// touched, and an empty one draws nothing.
    pub clip: Option<[u32; 4]>,
    /// Target pixels per logical pixel: the display's scale factor.
    pub scale: f32,
}

impl<'a> Target<'a> {
    /// A frame filling `size` pixels of `view` from its top-left corner.
    #[must_use]
    pub const fn new(
        view: &'a wgpu::TextureView,
        format: wgpu::TextureFormat,
        size: [u32; 2],
        scale: f32,
    ) -> Self {
        Self {
            view,
            format,
            size,
            origin: [0, 0],
            clip: None,
            scale,
        }
    }
}

/// The overlap of two `[x, y, width, height]` rectangles; empty when they
/// do not meet.
fn overlap(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let x = a[0].max(b[0]);
    let y = a[1].max(b[1]);
    let right = (a[0] + a[2]).min(b[0] + b[2]);
    let bottom = (a[1] + a[3]).min(b[1] + b[3]);
    [x, y, right.saturating_sub(x), bottom.saturating_sub(y)]
}

/// What a renderer has done.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// Scenes whose model is held on the GPU.
    pub scenes_kept: usize,
    /// Model textures uploaded for drawing models, over every scene since
    /// this renderer was made.
    pub texture_uploads: u64,
    /// Model textures uploaded for [`Primitive::Image`].
    pub image_uploads: u64,
    /// Of the last frame drawn: primitives drawn, and the draw calls they
    /// took.
    pub primitives: u32,
    pub primitive_draws: u32,
}

/// Draws whichever scene it is given, keeping each recent scene's model on
/// the GPU between frames.
#[derive(Debug)]
pub struct FrameRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    model_pipelines: Arc<catchlight_wgpu::Pipelines>,
    shared: Shared,
    pipelines: Vec<Pipelines>,
    uniform: wgpu::Buffer,
    frame_bind_group: wgpu::BindGroup,
    /// The frame's uniform for the model's stage, whose pixels start at
    /// the frame's corner wherever the frame sits.
    stage_uniform: wgpu::Buffer,
    stage_bind_group: wgpu::BindGroup,
    shape_buffer: Growing,
    image_buffer: Growing,
    stage: Option<Stage>,
    targets: FrameTargets,
    scenes: Vec<SceneState>,
    kept_scenes: usize,
    /// Counts prepares, to find the scene drawn longest ago.
    clock: u64,
    prepared: Prepared,
    batches: Batches,
    stats: FrameStats,
    /// Texture uploads of scenes no longer kept.
    evicted_uploads: u64,
}

/// One scene's model on the GPU.
struct SceneState {
    /// The scene's address, which is stable while its handle lives. A new
    /// scene at a freed address is told apart by its model's identity.
    key: usize,
    identity: u64,
    /// Each scene has its own: a renderer holds one model's textures.
    renderer: WgpuRenderer,
    preview: Option<catchlight_wgpu::SceneRenderer>,
    cache: Option<RenderCache>,
    /// A copy of the model, sharing its texture bytes, for phase two to
    /// build the cache from with the scene unlocked.
    waiting: Option<Box<Model>>,
    /// The generation whose cache could not be built; not tried again until
    /// the model changes.
    failed: Option<u64>,
    list: RenderList,
    images: HashMap<TexId, Image>,
    used: u64,
}

impl std::fmt::Debug for SceneState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SceneState")
            .field("key", &self.key)
            .field("identity", &self.identity)
            .field("cache", &self.cache)
            .field("images", &self.images.len())
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct Image {
    /// The encoded bytes it was decoded from, to notice a replaced texture.
    payload: Arc<[u8]>,
    /// `None` when it could not be decoded; not tried again until the
    /// texture changes.
    bind_group: Option<wgpu::BindGroup>,
}

/// What phase one copied out of the scene for phase two.
#[derive(Debug, Default)]
struct Prepared {
    preview: Option<Preview>,
    scene: Option<usize>,
    model: bool,
    camera_center: Vec2,
    camera_height: f32,
    background: Background,
    style: Option<OverlayStyle>,
    primitives: Vec<Primitive>,
    /// Image textures to decode and upload before drawing.
    pending: Vec<(TexId, EncodedTexture)>,
    /// A picture's pose, for a model whose GPU copy phase two builds first.
    posed: Option<Box<Puppet>>,
}

/// What a frame shows of its scene.
#[derive(Debug, Clone, Copy)]
struct Shown {
    background: Background,
    content: Content,
    camera_center: Vec2,
    camera_height: f32,
}

impl Shown {
    fn of(scene: &Scene) -> Self {
        let camera = scene.camera();
        Self {
            background: scene.background(),
            content: scene.content(),
            camera_center: Vec2::from_array(camera.center),
            camera_height: camera.height,
        }
    }
}

impl FrameRenderer {
    /// Compiles the model renderer's pipelines, which takes a while.
    #[must_use]
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let model_pipelines = Arc::new(catchlight_wgpu::Pipelines::new(
            device,
            STAGE_FORMAT,
            PipelineOptions::default(),
        ));
        let shared = Shared::new(device);
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("editor frame"),
            size: size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let frame_bind_group = shared.frame_bind_group(device, &uniform);
        let stage_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("editor frame stage"),
            size: size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let stage_bind_group = shared.frame_bind_group(device, &stage_uniform);
        Self {
            device: device.clone(),
            queue: queue.clone(),
            model_pipelines,
            shared,
            pipelines: Vec::new(),
            uniform,
            frame_bind_group,
            stage_uniform,
            stage_bind_group,
            shape_buffer: Growing::new("editor frame shapes"),
            image_buffer: Growing::new("editor frame images"),
            stage: None,
            targets: FrameTargets::new(),
            scenes: Vec::new(),
            kept_scenes: KEPT_SCENES,
            clock: 0,
            prepared: Prepared::default(),
            batches: Batches::default(),
            stats: FrameStats::default(),
            evicted_uploads: 0,
        }
    }

    /// How many scenes keep their model on the GPU, at least one. Fewer
    /// spends less memory; a scene drawn again after it was let go uploads
    /// its textures again.
    pub fn set_kept_scenes(&mut self, kept: usize) {
        self.kept_scenes = kept.max(1);
        while self.scenes.len() > self.kept_scenes {
            self.evict(None);
        }
    }

    #[must_use]
    pub fn stats(&self) -> FrameStats {
        let held: u64 = self
            .scenes
            .iter()
            .filter_map(|state| state.cache.as_ref())
            .map(|cache| cache.stats().texture_uploads)
            .sum();
        FrameStats {
            scenes_kept: self.scenes.len(),
            texture_uploads: self.evicted_uploads + held,
            ..self.stats
        }
    }

    /// Phase one, with the scene locked: advances it to `now` ([`Scene::advance`], a
    /// time on the caller's own clock; frames at one `now` advance it once),
    /// records whether it is still moving with [`Scene::set_moving`], brings
    /// the model's GPU copy up to date and collects what it draws, and
    /// copies out the background, style and overlay primitives.
    ///
    /// A model's first frame only copies the model, sharing its texture
    /// bytes: [`Self::draw`] decodes and uploads its textures with the scene
    /// unlocked and draws that frame without the model, and the scene is
    /// left moving so the next frame comes at once and shows it. A model
    /// edit uploads what changed here; other frames upload only the
    /// puppet's deformation. A failure leaves the frame without the model.
    pub fn prepare(&mut self, scene: &mut Scene, now: Duration) -> Result<(), FrameError> {
        self.prepare_with(scene, now, Scene::overlay)
    }

    /// [`Self::prepare`], with the primitives `overlay` lays out instead of
    /// the scene's own.
    pub fn prepare_with(
        &mut self,
        scene: &mut Scene,
        now: Duration,
        overlay: impl FnOnce(&Scene, &mut Vec<Primitive>),
    ) -> Result<(), FrameError> {
        let moving = scene.advance(now);
        scene.set_moving(moving);
        let shown = Shown::of(scene);
        if self.gather(scene, shown, false, overlay)? {
            // The model's first frame is still to come.
            scene.set_moving(true);
        }
        Ok(())
    }

    /// Phase one of a picture, such as an exported preview: the scene as
    /// `look` has it, at its current pose and without primitives. Nothing
    /// of the scene changes, so its viewport's next frame is as it would
    /// have been. A model whose GPU copy is not built yet has its pose
    /// copied here and is built and drawn by [`Self::draw`], so the picture
    /// always shows it.
    pub fn prepare_picture(&mut self, scene: &Scene, look: &Look) -> Result<(), FrameError> {
        let mut shown = Shown::of(scene);
        shown.content = look.content;
        shown.background = match look.backdrop {
            Backdrop::Canvas => Background::Plain,
        };
        if let Some(camera) = look.camera {
            shown.camera_center = Vec2::from_array(camera.center);
            shown.camera_height = camera.height;
        }
        self.gather(scene, shown, true, |_, _| {})?;
        Ok(())
    }

    /// Copies what the frame draws out of `scene`. Returns whether the
    /// model is to be shown but waits for phase two to build its GPU copy.
    fn gather(
        &mut self,
        scene: &Scene,
        shown: Shown,
        picture: bool,
        overlay: impl FnOnce(&Scene, &mut Vec<Primitive>),
    ) -> Result<bool, FrameError> {
        self.clock += 1;

        let key = std::ptr::from_ref::<Scene>(scene).addr();
        let identity = scene.view().model().identity();
        let index = self.state_of(key, identity);

        let prepared = &mut self.prepared;
        prepared.scene = Some(key);
        prepared.model = false;
        prepared.posed = None;
        prepared.camera_center = shown.camera_center;
        prepared.camera_height = shown.camera_height;
        prepared.background = shown.background;
        prepared.style = Some(scene.style());
        prepared.primitives.clear();
        prepared.preview = if picture {
            None
        } else {
            scene.preview().cloned()
        };
        if prepared.preview.is_none() {
            overlay(scene, &mut prepared.primitives);
        }

        let state = &mut self.scenes[index];
        state.used = self.clock;
        prepared.pending.clear();
        if let Some(preview) = &prepared.preview {
            prepared.model = true;
            prepared.background = if preview.clear {
                Background::Checker
            } else {
                Background::Plain
            };
            return Ok(false);
        }
        if !picture {
            state.preview = None;
        }
        let model = scene.view().model();
        for primitive in &prepared.primitives {
            let Primitive::Image { texture, .. } = primitive else {
                continue;
            };
            let Some(held) = model.texture(texture) else {
                state.images.remove(texture);
                continue;
            };
            let current = state
                .images
                .get(texture)
                .is_some_and(|image| Arc::ptr_eq(&image.payload, &held.data));
            if !current && !prepared.pending.iter().any(|(id, _)| id == texture) {
                prepared.pending.push((texture.clone(), held.into()));
            }
        }

        if shown.content == Content::Nothing {
            return Ok(false);
        }
        let (model, puppet) = scene.view().model_and_puppet();
        let Some(cache) = &mut state.cache else {
            let generation = model.generation();
            if state.failed == Some(generation) {
                return Ok(false);
            }
            if state
                .waiting
                .as_ref()
                .is_none_or(|waiting| waiting.generation() != generation)
            {
                state.waiting = Some(Box::new(model.clone()));
            }
            if picture {
                prepared.posed = Some(Box::new(puppet.clone()));
            }
            return Ok(true);
        };
        // Rebuilds the cache when the model moved, keeping every texture
        // whose payload it already holds.
        cache.refresh(&mut state.renderer, model, puppet)?;
        cache.collect_into(puppet, &mut state.list);
        prepared.model = true;
        Ok(false)
    }

    /// Phase two, with the scene unlocked: draws the frame last prepared
    /// into `target` and submits it. Nothing is drawn into a zero-sized
    /// or wholly clipped target, or before any frame was prepared; then
    /// this returns `None`, though a model's first frame still builds its
    /// GPU copy.
    pub fn draw(
        &mut self,
        target: &Target<'_>,
    ) -> Result<Option<wgpu::SubmissionIndex>, FrameError> {
        let Some(key) = self.prepared.scene else {
            return Ok(None);
        };
        let Some(state) = self.scenes.iter_mut().find(|state| state.key == key) else {
            return Ok(None);
        };
        let posed = self.prepared.posed.take();
        let built = build_cache(state).and_then(|model| {
            // A picture draws its model now, from the pose phase one copied.
            if let (Some(model), Some(puppet), Some(cache)) = (model, posed, &mut state.cache) {
                cache.refresh(&mut state.renderer, &model, &puppet)?;
                cache.collect_into(&puppet, &mut state.list);
                self.prepared.model = true;
            }
            Ok(())
        });
        let texture = target.view.texture();
        let origin = target.origin;
        let size = [
            target.size[0].min(texture.width().saturating_sub(origin[0])),
            target.size[1].min(texture.height().saturating_sub(origin[1])),
        ];
        let frame = [origin[0], origin[1], size[0], size[1]];
        let clip = target.clip.map_or(frame, |clip| overlap(frame, clip));
        if size[0] == 0 || size[1] == 0 || clip[2] == 0 || clip[3] == 0 {
            return built.map(|()| None);
        }
        let scale = if target.scale.is_finite() && target.scale > 0.0 {
            target.scale
        } else {
            1.0
        };
        let Self {
            device,
            queue,
            shared,
            pipelines,
            uniform,
            frame_bind_group,
            stage_uniform,
            stage_bind_group,
            shape_buffer,
            image_buffer,
            stage,
            targets,
            prepared,
            batches,
            stats,
            ..
        } = self;

        for (texture, encoded) in prepared.pending.drain(..) {
            let bind_group = match encoded.decode() {
                Ok(decoded) => {
                    stats.image_uploads += 1;
                    gpu::upload_image(device, queue, shared, decoded)
                }
                Err(error) => {
                    tracing::warn!(%texture, "an overlay image could not be decoded: {error}");
                    None
                }
            };
            state.images.insert(
                texture,
                Image {
                    payload: encoded.data,
                    bind_group,
                },
            );
        }
        batches.build(&prepared.primitives, |texture| {
            state
                .images
                .get(texture)
                .is_some_and(|image| image.bind_group.is_some())
        });
        stats.primitives = (batches.shapes.len() + batches.images.len()) as u32;
        stats.primitive_draws = batches.batches.len() as u32;

        let style = prepared.style.unwrap_or_default();
        let placed = FrameUniform::new(size, origin, scale, prepared.background, &style);
        queue.write_buffer(uniform, 0, bytemuck::bytes_of(&placed));
        let unplaced = FrameUniform::new(size, [0, 0], scale, prepared.background, &style);
        queue.write_buffer(stage_uniform, 0, bytemuck::bytes_of(&unplaced));
        let shapes = shape_buffer.write(device, queue, bytemuck::cast_slice(&batches.shapes));
        let images = image_buffer.write(device, queue, bytemuck::cast_slice(&batches.images));

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("editor frame"),
        });
        let staged = if prepared.model {
            let stage = Stage::ensure(stage, device, shared, size);
            if let Some(preview) = &prepared.preview {
                let renderer = state.preview.get_or_insert_with(|| {
                    catchlight_wgpu::SceneRenderer::new(&state.renderer, PrepareOptions::default())
                });
                let clear = if preview.clear {
                    wgpu::Color::TRANSPARENT
                } else {
                    wgpu::Color::WHITE
                };
                preview
                    .lock()
                    .render(
                        renderer,
                        RenderTarget::copyable(&stage.view),
                        size[1],
                        clear,
                    )
                    .map_err(|e| FrameError::Preview(e.to_string()))?;
            } else {
                let for_stage = pipelines_for(pipelines, device, shared, STAGE_FORMAT);
                full_pass(
                    &mut encoder,
                    &stage.view,
                    &for_stage.background,
                    stage_bind_group,
                );
                state.renderer.update_camera(create_orthographic_camera_at(
                    prepared.camera_height,
                    size[0] as f32 / size[1] as f32,
                    prepared.camera_center,
                ));
                let mut submission = state.renderer.submission();
                state.renderer.render_into(
                    &mut submission,
                    &[&state.list],
                    &mut encoder,
                    RenderTarget::copyable(&stage.view),
                    targets,
                    None,
                )?;
            }
            Some(&stage.bind_group)
        } else {
            None
        };

        let for_target = pipelines_for(pipelines, device, shared, target.format);
        {
            let mut pass = begin(&mut encoder, target.view, "editor frame");
            pass.set_viewport(
                origin[0] as f32,
                origin[1] as f32,
                size[0] as f32,
                size[1] as f32,
                0.0,
                1.0,
            );
            pass.set_scissor_rect(clip[0], clip[1], clip[2], clip[3]);
            pass.set_bind_group(0, &*frame_bind_group, &[]);
            match staged {
                Some(stage) => {
                    pass.set_pipeline(&for_target.model);
                    pass.set_bind_group(1, stage, &[]);
                }
                None => pass.set_pipeline(&for_target.background),
            }
            pass.draw(0..3, 0..1);
            for batch in &batches.batches {
                match batch {
                    Batch::Shapes(range) => {
                        let Some(shapes) = shapes else { continue };
                        pass.set_pipeline(&for_target.shapes);
                        pass.set_vertex_buffer(0, shapes.slice(..));
                        pass.draw(0..6, range.clone());
                    }
                    Batch::Image { texture, instance } => {
                        let (Some(images), Some(bind_group)) = (
                            images,
                            state
                                .images
                                .get(texture)
                                .and_then(|image| image.bind_group.as_ref()),
                        ) else {
                            continue;
                        };
                        pass.set_pipeline(&for_target.images);
                        pass.set_bind_group(1, bind_group, &[]);
                        pass.set_vertex_buffer(0, images.slice(..));
                        pass.draw(0..6, *instance..*instance + 1);
                    }
                }
            }
        }
        if prepared.model {
            state.renderer.resolve_gpu_queries(&mut encoder);
        }
        let index = queue.submit(Some(encoder.finish()));
        if prepared.model {
            state.renderer.end_gpu_frame();
        }
        built.map(|()| Some(index))
    }

    /// The index of the state kept for the scene at `key`, made if there is
    /// none or it holds another model.
    fn state_of(&mut self, key: usize, identity: u64) -> usize {
        if let Some(index) = self.scenes.iter().position(|state| state.key == key) {
            if self.scenes[index].identity == identity {
                return index;
            }
            let state = self.scenes.swap_remove(index);
            self.forget(&state);
        }
        while self.scenes.len() >= self.kept_scenes {
            self.evict(Some(key));
        }
        let renderer = WgpuRenderer::from_pipelines(
            self.device.clone(),
            self.queue.clone(),
            self.model_pipelines.clone(),
        );
        self.scenes.push(SceneState {
            key,
            identity,
            renderer,
            preview: None,
            cache: None,
            waiting: None,
            failed: None,
            list: RenderList::default(),
            images: HashMap::new(),
            used: self.clock,
        });
        self.scenes.len() - 1
    }

    /// Lets go of the scene drawn longest ago other than `keep`.
    fn evict(&mut self, keep: Option<usize>) {
        let oldest = self
            .scenes
            .iter()
            .enumerate()
            .filter(|(_, state)| Some(state.key) != keep)
            .min_by_key(|(_, state)| state.used)
            .map(|(index, _)| index);
        if let Some(index) = oldest {
            let state = self.scenes.swap_remove(index);
            self.forget(&state);
        }
    }

    fn forget(&mut self, state: &SceneState) {
        if let Some(cache) = &state.cache {
            self.evicted_uploads += cache.stats().texture_uploads;
        }
        if self.prepared.scene == Some(state.key) {
            self.prepared.scene = None;
        }
    }
}

/// Builds the cache from the copy phase one left, decoding and uploading
/// the model's textures, and hands back that copy. A live frame goes
/// without the model; the next one shows it.
fn build_cache(state: &mut SceneState) -> Result<Option<Box<Model>>, FrameError> {
    let Some(model) = state.waiting.take() else {
        return Ok(None);
    };
    match RenderCache::prepare(&mut state.renderer, &model, PrepareOptions::default()) {
        Ok(cache) => {
            state.cache = Some(cache);
            Ok(Some(model))
        }
        Err(error) => {
            state.failed = Some(model.generation());
            Err(error.into())
        }
    }
}

fn pipelines_for<'p>(
    pipelines: &'p mut Vec<Pipelines>,
    device: &wgpu::Device,
    shared: &Shared,
    format: wgpu::TextureFormat,
) -> &'p Pipelines {
    let index = match pipelines.iter().position(|held| held.format == format) {
        Some(index) => index,
        None => {
            pipelines.push(Pipelines::new(device, shared, format));
            pipelines.len() - 1
        }
    };
    &pipelines[index]
}

fn begin<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    label: &str,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            // Every pass starts with an opaque full-frame draw.
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// One full-screen triangle through `pipeline`.
fn full_pass(
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    frame: &wgpu::BindGroup,
) {
    let mut pass = begin(encoder, view, "editor frame background");
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, frame, &[]);
    pass.draw(0..3, 0..1);
}
