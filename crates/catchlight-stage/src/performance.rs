//! A performance: one model's puppet, posed by live inputs and drawn frame
//! by frame.

use catchlight_core::geometry::GeometryError;
use catchlight_core::{Model, Puppet};
use catchlight_extension_animations::{AnimationPlayer, Animations, LiveInputs, Rig};
use catchlight_extension_humanoid::BodyRegions;
use catchlight_wgpu::{
    Framing, PrepareOptions, RenderCache, RenderContext, RenderList, RendererError, WgpuRenderer,
    create_orthographic_camera_at,
};

use crate::shot::Shot;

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
    regions: BodyRegions,
    framing: Framing,
}

impl Performance {
    /// A performance of `model` drawn on `device` at `width` x `height`
    /// pixels, framed to hold the whole model at rest.
    ///
    /// The shot frames the body as it lies at rest rather than following
    /// the posed puppet: a camera that chased every nod would swim, and
    /// the shot's margin leaves room for the head to move.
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
        let regions = BodyRegions::of(&model)?;
        let framing = Shot::default().framing(&regions, width as f32 / height.max(1) as f32);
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
            regions,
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

    /// Where the model's body lies at rest, for a shot to frame.
    #[must_use]
    pub const fn regions(&self) -> &BodyRegions {
        &self.regions
    }

    /// Frames `shot` at the performance's size.
    pub fn frame(&mut self, shot: &Shot) {
        let (width, height) = self.size();
        self.framing = shot.framing(&self.regions, width as f32 / height.max(1) as f32);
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
