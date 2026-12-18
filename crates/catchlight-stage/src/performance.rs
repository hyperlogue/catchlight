//! A performance: one model's puppet, posed by live inputs and drawn frame
//! by frame.

use catchlight_core::geometry::{EvaluatedGeometry, GeometryError};
use catchlight_core::{Model, Puppet};
use catchlight_extension_animations::{AnimationPlayer, Animations, LiveInputs, Rig};
use catchlight_wgpu::{
    CameraMotion, CameraTransition, Framing, PrepareOptions, RenderCache, RenderContext,
    RenderList, RendererError, WgpuRenderer, create_orthographic_camera_at,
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
    camera: CameraMotion,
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
        let framing = shot.framing(&subjects, context.width() as f32 / context.height() as f32);
        let player = model
            .extension::<Animations>()
            .map_or_default(AnimationPlayer::from_animations);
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
            camera: CameraMotion::new(framing),
        })
    }

    #[must_use]
    pub const fn model(&self) -> &Model {
        &self.model
    }

    #[must_use]
    pub const fn framing(&self) -> Framing {
        self.camera.framing()
    }

    /// Cuts to an explicit framing and stops following the puppet.
    pub fn set_framing(&mut self, framing: Framing) {
        self.move_to_framing(framing, CameraTransition::CUT);
    }

    /// Moves to an explicit framing and holds there. Invalid destinations
    /// leave the current move and tracking untouched.
    pub fn move_to_framing(&mut self, framing: Framing, transition: CameraTransition) -> bool {
        if !self.camera.move_to(framing, transition) {
            return false;
        }
        self.shot.follow = false;
        true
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
        self.move_to_shot(shot, CameraTransition::CUT);
    }

    /// Resolve the destination once. Tracking resumes from that centre on
    /// the frame after the move lands.
    pub fn move_to_shot(&mut self, shot: &Shot, transition: CameraTransition) -> bool {
        let framed = shot.framed(&self.subjects);
        let followed =
            if framed != self.shot.framed(&self.subjects) || (shot.follow && !self.shot.follow) {
                rest_centre(&self.subjects, shot)
            } else {
                self.followed
            };
        let target = self.shot_framing(shot, followed);
        if !self.camera.move_to_fit(target, transition) {
            return false;
        }
        self.followed = followed;
        self.shot = shot.clone();
        true
    }

    fn shot_framing(&self, shot: &Shot, followed: Vec2) -> Framing {
        let (width, height) = self.size();
        let aspect = width as f32 / height.max(1) as f32;
        if shot.follow {
            shot.following(&self.subjects, followed, aspect)
        } else {
            shot.framing(&self.subjects, aspect)
        }
    }

    pub(crate) fn displayed_shot(&self) -> Shot {
        if !self.camera.moving() {
            return self.shot.clone();
        }
        self.shot
            .at_framing(self.shot_framing(&self.shot, self.followed), self.framing())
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
        self.camera.move_to(
            self.shot_framing(&self.shot, self.followed),
            CameraTransition::CUT,
        );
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
        if self.camera.moving() {
            self.camera.advance(f64::from(dt));
        } else {
            self.follow(dt)?;
        }
        self.cache
            .refresh(&mut self.context.renderer, &self.model, &self.puppet)?;
        self.cache.collect_into(&self.puppet, &mut self.list);
        let (width, height) = self.size();
        let framing = self.framing();
        self.context
            .renderer
            .update_camera(create_orthographic_camera_at(
                framing.height,
                width as f32 / height as f32,
                framing.center,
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
