//! A performance: one model's puppet, posed by live inputs and drawn frame
//! by frame.

use catchlight_core::geometry::{Bounds2, EvaluatedGeometry, GeometryError};
use catchlight_core::{Model, ModelNodeKind, Puppet};
use catchlight_extension_animations::{AnimationPlayer, Animations, LiveInputs, Rig};
use catchlight_wgpu::{
    Framing, PrepareOptions, RenderCache, RenderContext, RenderList, RendererError, WgpuRenderer,
    create_orthographic_camera_at,
};

/// How much of the frame's height the model at rest leaves empty.
const MARGIN: f32 = 0.05;

#[derive(Debug, thiserror::Error)]
pub enum PerformanceError {
    #[error(transparent)]
    Render(#[from] RendererError),
    #[error(transparent)]
    Geometry(#[from] GeometryError),
}

#[derive(Debug)]
pub struct Performance {
    model: Model,
    puppet: Puppet,
    player: AnimationPlayer,
    context: RenderContext,
    cache: RenderCache,
    list: RenderList,
    framing: Framing,
}

impl Performance {
    /// A performance of `model` drawn on `device` at `width` x `height`
    /// pixels, framed to hold the whole model at rest.
    pub fn new(
        model: Model,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
    ) -> Result<Self, PerformanceError> {
        let renderer = WgpuRenderer::new(
            device.clone(),
            queue.clone(),
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        let mut context = RenderContext::with_renderer(renderer, width, height);
        let cache = RenderCache::prepare(&mut context.renderer, &model, PrepareOptions::default())?;
        let mut puppet = Puppet::new(&model);
        puppet.tick(&model, 0.0);
        let framing = rest_framing(&model, &puppet, width as f32 / height.max(1) as f32)?;
        let player = model
            .extension::<Animations>()
            .map(AnimationPlayer::from_animations)
            .unwrap_or_default();
        Ok(Self {
            model,
            puppet,
            player,
            context,
            cache,
            list: RenderList::default(),
            framing,
        })
    }

    #[must_use]
    pub const fn model(&self) -> &Model {
        &self.model
    }

    #[must_use]
    pub const fn framing(&self) -> Framing {
        self.framing
    }

    pub const fn set_framing(&mut self, framing: Framing) {
        self.framing = framing;
    }

    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        (self.context.width(), self.context.height())
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.context.resize(width, height);
    }

    /// The texture [`Self::draw`] renders into: premultiplied alpha over
    /// transparency.
    #[must_use]
    pub const fn target(&self) -> &wgpu::Texture {
        self.context.target()
    }

    /// The device the performance draws on, and its queue.
    #[must_use]
    pub const fn gpu(&self) -> (&wgpu::Device, &wgpu::Queue) {
        (&self.context.renderer.device, &self.context.renderer.queue)
    }

    /// Poses the puppet for a frame `dt` seconds after the last and draws it.
    pub fn draw(&mut self, dt: f32, inputs: &LiveInputs) -> Result<(), PerformanceError> {
        self.player
            .advance_with(&mut self.puppet, dt, Rig::of(&self.model), inputs);
        self.puppet.tick(&self.model, dt);
        self.cache
            .refresh(&mut self.context.renderer, &self.model, &self.puppet)?;
        self.cache.collect_into(&self.puppet, &mut self.list);
        let (width, height) = self.size();
        self.context
            .renderer
            .update_camera(create_orthographic_camera_at(
                self.framing.height,
                width as f32 / height as f32,
                self.framing.center,
            ));
        self.context
            .render(&self.list, Some(wgpu::Color::TRANSPARENT));
        Ok(())
    }

    /// The last drawn frame as tightly packed premultiplied RGBA, replacing
    /// `pixels`. Waits for the GPU.
    pub fn read(&self, pixels: &mut Vec<u8>) -> Result<(), PerformanceError> {
        Ok(self.context.read_rgba_into(pixels)?)
    }
}

fn rest_framing(model: &Model, puppet: &Puppet, aspect: f32) -> Result<Framing, GeometryError> {
    let geometry = EvaluatedGeometry::new(model, puppet)?;
    let mut bounds: Option<Bounds2> = None;
    for id in model.nodes_in_order() {
        if !matches!(
            model.node(&id).map(|node| &node.kind),
            Some(ModelNodeKind::Part(_))
        ) {
            continue;
        }
        if let Some(part) = geometry.mesh(&id)?.world_bounds()? {
            bounds = Some(bounds.map_or(part, |all| all.union(part)));
        }
    }
    Ok(bounds.map_or(Framing::centered(1.0), |bounds| {
        let size = bounds.max - bounds.min;
        Framing {
            center: (bounds.min + bounds.max) / 2.0,
            height: size.y.max(size.x / aspect) / (1.0 - MARGIN),
        }
    }))
}
