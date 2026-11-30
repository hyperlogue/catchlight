//! A performance: one model's puppet, posed by live inputs and drawn frame
//! by frame.

use catchlight_core::geometry::{EvaluatedGeometry, GeometryError};
use catchlight_core::{Model, Puppet};
use catchlight_extension_animations::{AnimationPlayer, Animations, LiveInputs, Rig};
use catchlight_wgpu::{
    Framing, PrepareOptions, RenderCache, RenderContext, RenderList, RendererError, WgpuRenderer,
    create_orthographic_camera_at,
};

use glam::Vec2;

use crate::shot::{Shot, Subjects, approach, centre};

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
    subjects: Subjects,
    shot: Shot,
    /// Where a following camera has the framed subject's centre, closing on
    /// where the subject lies in the posed puppet.
    followed: Vec2,
    framing: Framing,
}

impl Performance {
    /// A performance of `model` drawn on `device` at `width` x `height`
    /// pixels, framed with the default shot.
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
        let subjects = Subjects::at_rest(&model)?;
        let shot = Shot::default();
        let followed = rest_centre(&subjects, &shot);
        let framing = shot.framing(&subjects, width as f32 / height.max(1) as f32);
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
            subjects,
            shot,
            followed,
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

    /// Holds the camera at `framing` until the next [`Self::frame`].
    pub const fn set_framing(&mut self, framing: Framing) {
        self.shot.follow = false;
        self.framing = framing;
    }

    /// Where the model's body lies at rest, which sizes a shot.
    #[must_use]
    pub const fn subjects(&self) -> &Subjects {
        &self.subjects
    }

    /// Frames `shot` at the performance's size. A shot that starts
    /// following, or follows another subject, starts from where the subject
    /// lies at rest.
    pub fn frame(&mut self, shot: &Shot) {
        let framed = shot.framed(&self.subjects);
        if framed != self.shot.framed(&self.subjects) || (shot.follow && !self.shot.follow) {
            self.followed = rest_centre(&self.subjects, shot);
        }
        self.shot = shot.clone();
        self.framing = self.shot_framing();
    }

    fn shot_framing(&self) -> Framing {
        let (width, height) = self.size();
        let aspect = width as f32 / height.max(1) as f32;
        if self.shot.follow {
            self.shot.following(&self.subjects, self.followed, aspect)
        } else {
            self.shot.framing(&self.subjects, aspect)
        }
    }

    /// Moves a following camera `dt` seconds closer to where the framed
    /// subject lies in the posed puppet. A subject that draws nothing in this
    /// pose leaves the camera where it is.
    fn follow(&mut self, dt: f32) -> Result<(), PerformanceError> {
        if !self.shot.follow {
            return Ok(());
        }
        let subject = self.shot.framed(&self.subjects);
        let geometry = EvaluatedGeometry::new(&self.model, &self.puppet)?;
        if let Some(live) = Subjects::measure_one(&self.model, &geometry, subject)? {
            self.followed = approach(self.followed, centre(live), dt);
        }
        self.framing = self.shot_framing();
        Ok(())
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
        self.follow(dt)?;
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

fn rest_centre(subjects: &Subjects, shot: &Shot) -> Vec2 {
    subjects
        .get(shot.framed(subjects))
        .map_or(Vec2::ZERO, centre)
}
