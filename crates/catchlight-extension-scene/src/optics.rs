use super::*;
use glam::Vec2;

/// Orthographic world space, Y up. Canvas coordinates use pixels, Y down.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Camera {
    pub center: Vec2,
    pub height: f32,
    /// Fractional change in magnification at depth zero. Positive moves forward.
    pub dolly: f32,
    pub focus_depth: f32,
    pub defocus_strength: f32,
    pub parallax: f32,
    pub observer: Vec2,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            center: Vec2::ZERO,
            height: 2.,
            dolly: 0.,
            focus_depth: 0.,
            defocus_strength: 0.,
            parallax: 1.,
            observer: Vec2::ZERO,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Effects {
    pub offset: Vec2,
    /// Magnification about the optical center, after the world-space offset.
    pub scale: f32,
    pub sigma: f32,
}

impl Default for Effects {
    fn default() -> Self {
        Self {
            offset: Vec2::ZERO,
            scale: 1.,
            sigma: 0.,
        }
    }
}

impl<N> Plane<N> {
    #[must_use]
    pub fn effective_parallax(&self) -> f32 {
        self.parallax_depth.unwrap_or_else(|| self.depth.max(-1.))
    }
    #[must_use]
    pub fn effective_blur(&self) -> f32 {
        self.blur_scale.unwrap_or(1.)
    }
    pub(crate) fn validate_optics(&self) -> Result<()> {
        let q = self.effective_parallax();
        let b = self.effective_blur();
        if !self.depth.is_finite() || !q.is_finite() || q < -1. || !b.is_finite() || b < 0. {
            return Err(Error(format!(
                "plane {} needs finite depth, parallax_depth >= -1 and blur_scale >= 0",
                self.id
            )));
        }
        Ok(())
    }
}

impl Camera {
    /// Vertical world extent at the reference plane.
    #[must_use]
    pub fn effective_height(self) -> f32 {
        self.height / (1. + self.dolly)
    }

    pub fn validate(self) -> Result<()> {
        if !self.dolly.is_finite() || self.dolly <= -1. {
            return Err(Error("dolly must be finite and greater than -1".into()));
        }
        if !self.center.is_finite()
            || !self.effective_height().is_finite()
            || self.effective_height() <= 0.
            || !self.focus_depth.is_finite()
            || !self.defocus_strength.is_finite()
            || self.defocus_strength < 0.
            || !(0.0..=1.).contains(&self.parallax)
            || !self.observer.is_finite()
        {
            return Err(Error("invalid scene camera".into()));
        }
        Ok(())
    }
    pub fn effects(
        self,
        plane: &Plane,
        reference_height: f32,
        viewport_height: f32,
    ) -> Result<Effects> {
        self.validate()?;
        plane.validate_optics()?;
        let motion = 1. + self.parallax * plane.effective_parallax();
        let offset = -self.observer * reference_height * motion;
        let scale = if self.dolly == 0. {
            1.
        } else {
            (1. + self.dolly).powf(motion)
        };
        let sigma = plane.effective_blur()
            * self.defocus_strength
            * (plane.depth - self.focus_depth).abs()
            * (reference_height / self.effective_height())
            * viewport_height;
        if !offset.is_finite()
            || !scale.is_finite()
            || scale <= 0.
            || !(viewport_height / self.height * scale).is_normal()
            || !sigma.is_finite()
            || reference_height <= 0.
            || viewport_height <= 0.
        {
            return Err(Error(format!(
                "unrepresentable camera effect on plane {}",
                plane.id
            )));
        }
        Ok(Effects {
            offset,
            scale,
            sigma,
        })
    }
    #[must_use]
    pub fn canvas_at(self, world: Vec2, size: Vec2, effects: Effects) -> Vec2 {
        size * 0.5
            + (world + effects.offset - self.center)
                * Vec2::new(1., -1.)
                * (size.y / self.height * effects.scale)
    }
    #[must_use]
    pub fn world_at(self, canvas: Vec2, size: Vec2, effects: Effects) -> Vec2 {
        self.center
            + (canvas - size * 0.5) * Vec2::new(1., -1.) * (self.height / size.y / effects.scale)
            - effects.offset
    }
}
