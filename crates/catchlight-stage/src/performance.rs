//! A performance: one model's puppet, posed by live inputs and drawn frame
//! by frame.

use catchlight_core::geometry::{EvaluatedGeometry, GeometryError};
use catchlight_core::{Model, Puppet};
use catchlight_extension_animations::{AnimationPlayer, Animations, LiveInputs, Rig};
use catchlight_extension_humanoid::{ControlValues, Humanoid};
use catchlight_wgpu::{
    CameraMotion, CameraTransition, Framing, PrepareOptions, RenderCache, RenderContext,
    RenderList, RendererError, WgpuRenderer, create_orthographic_camera_at,
};

use catchlight_extension_scene::{Cast, Recipe, Scene};
use catchlight_player::composition::Composition;
pub use catchlight_wgpu::BlurMode;
use catchlight_wgpu::{RenderTarget, SceneRenderer};
use glam::Vec2;
use std::collections::BTreeMap;

use crate::shot::{Shot, Subjects, approach, centre};

#[derive(Debug, thiserror::Error)]
pub enum PerformanceError {
    #[error(transparent)]
    Scene(#[from] catchlight_extension_scene::Error),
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
    cache: Option<RenderCache>,
    ensemble: Option<Ensemble>,
    list: RenderList,
    subjects: Subjects,
    shot: Shot,
    /// Where a following camera has the framed subject's centre, closing on
    /// where the subject lies in the posed puppet.
    followed: Vec2,
    camera: CameraMotion,
}

#[derive(Debug)]
struct Ensemble {
    cast: Composition,
    renderer: SceneRenderer,
    lead: usize,
    authored_camera: bool,
}

impl Performance {
    /// Select the scene's depth-of-field filter. Single puppets have no depth planes.
    pub const fn set_blur_mode(&mut self, mode: BlurMode) {
        if let Some(ensemble) = &mut self.ensemble {
            ensemble.renderer.blur_mode = mode;
        }
    }

    pub fn from_recipe(
        recipe: &Recipe,
        models: &BTreeMap<String, Model>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
    ) -> Result<Self, PerformanceError> {
        let cast = Composition::from_recipe(recipe, models, width as f32 / height.max(1) as f32)?;
        let lead = usize::from(!recipe.cast.placements.is_empty());
        let model = models
            .get(
                recipe
                    .cast
                    .placements
                    .first()
                    .map_or(&recipe.cast.scene, |p| &p.model),
            )
            .ok_or_else(|| catchlight_extension_scene::Error("missing lead model".into()))?
            .clone();
        Self::build(
            model,
            Some((cast, lead, true)),
            device,
            queue,
            width,
            height,
        )
    }

    pub(crate) fn uses_authored_camera(&self) -> bool {
        self.ensemble.as_ref().is_some_and(|e| e.authored_camera)
    }

    pub fn composition_mut(&mut self) -> Option<&mut Composition> {
        self.ensemble.as_mut().map(|s| &mut s.cast)
    }

    fn lead(&self) -> (&Model, &Puppet) {
        self.ensemble
            .as_ref()
            .and_then(|e| e.cast.instances().nth(e.lead))
            .map_or((&self.model, &self.puppet), |(p, _)| p.model_and_puppet())
    }

    /// A performance of `model` drawn on `device` at `width` x `height`
    /// pixels, framed with the default shot.
    pub fn new(
        model: Model,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
    ) -> Result<Self, PerformanceError> {
        let cast = if matches!(
            model.extension::<Scene>(),
            Err(catchlight_core::extension::ExtensionError::Missing)
        ) {
            None
        } else {
            Some((
                Composition::new(
                    Cast {
                        scene: "set".into(),
                        ..Default::default()
                    },
                    |_| Some(model.clone()),
                    width as f32 / height.max(1) as f32,
                )?,
                0,
                false,
            ))
        };
        Self::build(model, cast, device, queue, width, height)
    }

    fn build(
        model: Model,
        cast: Option<(Composition, usize, bool)>,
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
        let (cache, ensemble) = if let Some((cast, lead, authored_camera)) = cast {
            let mut renderer = SceneRenderer::new(&context.renderer, PrepareOptions::default());
            cast.prepare(&mut renderer)?;
            (
                None,
                Some(Ensemble {
                    cast,
                    renderer,
                    lead,
                    authored_camera,
                }),
            )
        } else {
            (
                Some(RenderCache::prepare(
                    &mut context.renderer,
                    &model,
                    PrepareOptions::default(),
                )?),
                None,
            )
        };
        let mut puppet = Puppet::new(&model);
        puppet.tick(&model, 0.0);
        let subjects = if let Some((p, _)) = ensemble
            .as_ref()
            .and_then(|e| e.cast.instances().nth(e.lead))
        {
            Subjects::measure(p.model(), &EvaluatedGeometry::new(p.model(), p.puppet())?)?
        } else {
            Subjects::at_rest(&model)?
        };
        let shot = Shot::default();
        let followed = rest_centre(&subjects, &shot);
        let framing = if let Some(e) = ensemble.as_ref().filter(|e| e.authored_camera) {
            let camera = e.cast.view.camera();
            Framing {
                center: camera.center,
                height: camera.height,
            }
        } else {
            shot.framing(&subjects, context.width() as f32 / context.height() as f32)
        };
        let player = model
            .extension::<Animations>()
            .map_or_default(AnimationPlayer::from_animations);
        Ok(Self {
            model,
            puppet,
            player,
            context,
            cache,
            ensemble,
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
        if let Some(e) = &mut self.ensemble {
            e.authored_camera = false;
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
        if let Some(e) = &mut self.ensemble {
            e.authored_camera = false;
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
        let (model, puppet) = self.lead();
        let geometry = EvaluatedGeometry::new(model, puppet)?;
        if let Some(live) = Subjects::measure_one(model, &geometry, subject)? {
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

    /// Makes the gaze that tracking reads count as the model it poses takes it.
    pub fn aim(&self, tracked: &mut ControlValues) {
        if let Ok(humanoid) = self.lead().0.extension::<Humanoid>() {
            humanoid.aim_tracked(tracked);
        }
    }

    /// Poses the puppet for a frame `dt` seconds after the last and draws it.
    pub fn draw(&mut self, dt: f32, inputs: &LiveInputs) -> Result<(), PerformanceError> {
        if let Some(e) = &mut self.ensemble {
            let id = e
                .cast
                .cast()
                .placements
                .first()
                .map_or_default(|x| x.id.clone());
            e.cast.playback_mut(&id)?.set_live_inputs(inputs);
            e.cast.tick(dt);
            if e.authored_camera {
                let camera = e.cast.view.camera();
                self.camera = CameraMotion::new(Framing {
                    center: camera.center,
                    height: camera.height,
                });
            }
        } else {
            self.player
                .advance_with(&mut self.puppet, dt, Rig::of(&self.model), inputs);
            self.puppet.tick(&self.model, dt);
        }
        if self.camera.moving() {
            self.camera.advance(f64::from(dt));
        } else if !self.uses_authored_camera() {
            self.follow(dt)?;
        }
        let (width, height) = self.size();
        let framing = self.framing();
        if let Some(e) = &mut self.ensemble {
            if !e.authored_camera {
                let mut c = e.cast.view.camera();
                c.center = framing.center;
                c.height = framing.height;
                e.cast.view.set_camera(c)?;
            }
            let view = self
                .context
                .target()
                .create_view(&wgpu::TextureViewDescriptor::default());
            e.cast.render(
                &mut e.renderer,
                RenderTarget::copyable(&view),
                height,
                wgpu::Color::TRANSPARENT,
            )?;
            return Ok(());
        }
        let cache = self
            .cache
            .as_mut()
            .ok_or_else(|| RendererError::Scene("unprepared performance".into()))?;
        cache.refresh(&mut self.context.renderer, &self.model, &self.puppet)?;
        cache.collect_into(&self.puppet, &mut self.list);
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
