//! The camera's pan, zoom and fit, shared by every mode.

use catchlight_core::Vec2;
use catchlight_core::geometry::Bounds2;
use catchlight_editor_protocol::Camera;

use super::vertices::MeshOverlay;
use super::{Button, Gesture, PointerEvent, Tool, WheelEvent, camera};
use crate::{Background, Replica};

#[derive(Debug)]
pub(super) struct Pan {
    pub(super) button: Button,
    /// Where the pointer pressed, in logical pixels.
    from: Vec2,
    start: Camera,
}

/// The last fit, which a resize keeps and the zoom readout measures from.
#[derive(Debug, Default)]
pub struct Fitting {
    /// The once-per-session automatic fit has happened.
    auto_done: bool,
    /// The fitted camera and the bounds it framed; a resize while the camera
    /// is still this one refits to the same bounds, so a moving pose never
    /// recentres a fitted view.
    last: Option<(Camera, Bounds2)>,
}

impl Replica {
    /// The world point under a viewport position, through the camera now.
    #[must_use]
    pub fn world_at(&self, position: Vec2) -> Vec2 {
        let scene = self.scene().lock();
        camera::world_at(scene.camera(), scene.logical_size(), position)
    }

    /// The zoom readout: the fitted height over the camera's, as a rounded
    /// percentage; 100 before any fit.
    #[must_use]
    pub fn zoom_percent(&self) -> u32 {
        let Some((fitted, _)) = self.tools.fitting.last else {
            return 100;
        };
        let height = self.camera().height;
        (fitted.height / height * 100.0).round() as u32
    }

    /// Zooms in about the centre by the keys' step.
    pub fn zoom_in(&mut self) {
        let next = camera::zoom_step(self.camera(), camera::ZOOM_STEP);
        self.set_camera(next);
    }

    pub fn zoom_out(&mut self) {
        let next = camera::zoom_step(self.camera(), 1.0 / camera::ZOOM_STEP);
        self.set_camera(next);
    }

    /// Frames the posed model, or in mesh mode the draft's vertices or,
    /// with none, its artwork. `false`, the camera untouched, when nothing
    /// is drawn.
    pub fn fit_view(&mut self) -> bool {
        let mesh = self.scene().lock().mesh().map(MeshOverlay::bounds);
        let Some(bounds) = mesh.or_else(|| self.posed_bounds()) else {
            return false;
        };
        self.fit_to(bounds)
    }

    pub(crate) fn fit_to(&mut self, bounds: Bounds2) -> bool {
        let size = self.scene().lock().logical_size();
        let Some(fitted) = camera::fit(bounds, size) else {
            return false;
        };
        self.tools.fitting.last = Some((fitted, bounds));
        self.set_camera(fitted);
        true
    }

    /// The posed bounds after the last frame, or after a tick now if no
    /// frame has drawn this model yet.
    fn posed_bounds(&self) -> Option<Bounds2> {
        let mut scene = self.scene().lock();
        scene.view().bounds().or_else(|| {
            scene.view_mut().tick(0.0);
            scene.view().bounds()
        })
    }

    /// Fits once per session, as soon as the viewport has a size and the
    /// model draws something; not while mesh mode has the camera.
    pub(super) fn auto_fit(&mut self) {
        if self.tools.fitting.auto_done
            || self.mesh().is_some()
            || self.scene().lock().logical_size().y <= 0.0
        {
            return;
        }
        if let Some(bounds) = self.posed_bounds() {
            self.tools.fitting.auto_done = self.fit_to(bounds);
        }
    }

    /// The viewport's size or scale moved: a fitted camera refits to the
    /// bounds it framed.
    pub(crate) fn viewport_changed(&mut self) {
        if let Some((fitted, bounds)) = self.tools.fitting.last
            && camera::same(fitted, self.camera())
        {
            self.fit_to(bounds);
        }
        self.auto_fit();
        self.sync_gizmo();
    }

    pub fn set_scale_factor(&mut self, scale_factor: f32) {
        self.with_scene(|scene| scene.set_scale_factor(scale_factor));
        self.viewport_changed();
    }

    /// The grid shows the dots behind the model, or a plain backdrop. Mesh
    /// mode keeps its checkerboard and sets the backdrop it returns to.
    pub(crate) fn set_grid(&mut self, on: bool) {
        let background = if on {
            Background::Dots
        } else {
            Background::Plain
        };
        if let Some(mesh) = self.mesh_mut() {
            if mesh.stash.background != background {
                mesh.stash.background = background;
                self.changed();
            }
            return;
        }
        if self.scene().lock().background() != background {
            self.with_scene(|scene| scene.set_background(background));
        }
    }

    /// A press that pans: the middle button, or the primary one with Space
    /// held or the Hand tool.
    pub(super) const fn pans(&self, event: &PointerEvent) -> bool {
        match event.button {
            Button::Middle => true,
            Button::Primary => self.tools.space || matches!(self.tools.tool, Tool::Hand),
            Button::Secondary => false,
        }
    }

    pub(super) fn start_pan(&mut self, event: &PointerEvent) {
        self.tools.gesture = Gesture::Pan(Pan {
            button: event.button,
            from: event.position,
            start: self.camera(),
        });
        self.changed();
    }

    pub(super) fn pan_to(&mut self, position: Vec2) {
        let Gesture::Pan(pan) = &self.tools.gesture else {
            return;
        };
        let size = self.scene().lock().logical_size();
        let next = camera::pan_to(pan.start, pan.from, size, position);
        self.set_camera(next);
    }

    pub(super) fn wheel_zoom(&mut self, event: &WheelEvent) {
        let factor = camera::ZOOM_PER_NOTCH.powf(camera::wheel_notches(event.delta_y, event.unit));
        let (current, size) = {
            let scene = self.scene().lock();
            (scene.camera(), scene.logical_size())
        };
        self.set_camera(camera::zoom_about(current, size, event.position, factor));
    }

    pub(super) fn set_space(&mut self, held: bool) {
        if self.tools.space != held {
            self.tools.space = held;
            self.changed();
        }
    }
}
