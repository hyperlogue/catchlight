//! The shot: the size of the frames the show hands to streaming software,
//! and how its camera frames the puppet in them.

use catchlight_core::geometry::Bounds2;
use catchlight_extension_humanoid::{BodyRegion, BodyRegions};
use catchlight_wgpu::Framing;
use glam::Vec2;

/// A frame size streaming software commonly takes, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolution {
    pub name: &'static str,
    pub width: u32,
    pub height: u32,
}

pub const RESOLUTIONS: [Resolution; 4] = [
    Resolution {
        name: "1920×1080",
        width: 1920,
        height: 1080,
    },
    Resolution {
        name: "1280×720",
        width: 1280,
        height: 720,
    },
    Resolution {
        name: "1080×1920 portrait",
        width: 1080,
        height: 1920,
    },
    Resolution {
        name: "1080×1080 square",
        width: 1080,
        height: 1080,
    },
];

const ZOOM_RANGE: (f32, f32) = (0.25, 8.0);

/// What the camera frames: a region of the body at rest, then the
/// performer's own zoom and pan from there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shot {
    pub region: BodyRegion,
    /// How many times closer than the region's own framing.
    pub zoom: f32,
    /// How far the puppet is moved in the frame, in heights of the region's
    /// own framing, Y up.
    pub pan: Vec2,
}

impl Default for Shot {
    fn default() -> Self {
        Self::of(BodyRegion::FullBody)
    }
}

impl Shot {
    #[must_use]
    pub const fn of(region: BodyRegion) -> Self {
        Self {
            region,
            zoom: 1.0,
            pan: Vec2::ZERO,
        }
    }

    /// `factor` times closer, about the frame's centre.
    #[must_use]
    pub fn zoomed(self, factor: f32) -> Self {
        Self {
            zoom: (self.zoom * factor).clamp(ZOOM_RANGE.0, ZOOM_RANGE.1),
            ..self
        }
    }

    /// Moves the puppet by `by`, in heights of the frame as it now shows,
    /// Y up.
    #[must_use]
    pub fn panned(self, by: Vec2) -> Self {
        Self {
            pan: self.pan + by / self.zoom,
            ..self
        }
    }

    /// The camera for a frame `aspect` wide per unit of height. A region
    /// the model gives no way to find falls back to the full body.
    #[must_use]
    pub fn framing(&self, regions: &BodyRegions, aspect: f32) -> Framing {
        let (bounds, margin) = match regions.get(self.region) {
            Some(bounds) => (Some(bounds), margin(self.region)),
            None => (regions.full_body, margin(BodyRegion::FullBody)),
        };
        let base = bounds.map_or(Framing::centered(1.0), |bounds| fit(bounds, aspect, margin));
        Framing {
            center: base.center - self.pan * base.height,
            height: base.height / self.zoom,
        }
    }
}

/// How much of the frame's height a region leaves empty. A close-up of the
/// head leaves room above the hair and below the chin.
const fn margin(region: BodyRegion) -> f32 {
    match region {
        BodyRegion::Head => 0.25,
        BodyRegion::UpperBody => 0.08,
        BodyRegion::FullBody => 0.05,
    }
}

fn fit(bounds: Bounds2, aspect: f32, margin: f32) -> Framing {
    let size = bounds.max - bounds.min;
    Framing {
        center: (bounds.min + bounds.max) / 2.0,
        height: size.y.max(size.x / aspect.max(f32::EPSILON)) / (1.0 - margin),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regions() -> BodyRegions {
        BodyRegions {
            head: Some(Bounds2 {
                min: Vec2::new(-1.0, 8.0),
                max: Vec2::new(1.0, 10.0),
            }),
            upper_body: None,
            full_body: Some(Bounds2 {
                min: Vec2::new(-2.0, 0.0),
                max: Vec2::new(2.0, 10.0),
            }),
        }
    }

    #[test]
    fn a_region_fills_the_frame_less_its_margin() {
        let head = Shot::of(BodyRegion::Head).framing(&regions(), 16.0 / 9.0);
        assert_eq!(head.center, Vec2::new(0.0, 9.0));
        assert!((head.height - 2.0 / 0.75).abs() < 1e-5);
        // Too wide for a narrow frame: the width decides.
        let full = Shot::of(BodyRegion::FullBody).framing(&regions(), 0.25);
        assert!((full.height - 16.0 / 0.95).abs() < 1e-4);
    }

    #[test]
    fn a_region_the_model_lacks_frames_the_full_body() {
        let shot = Shot::of(BodyRegion::UpperBody);
        assert_eq!(
            shot.framing(&regions(), 1.0),
            Shot::of(BodyRegion::FullBody).framing(&regions(), 1.0)
        );
    }

    #[test]
    fn panning_moves_the_puppet_by_the_shown_frame() {
        let shot = Shot::of(BodyRegion::Head).zoomed(2.0);
        let before = shot.framing(&regions(), 1.0);
        let after = shot.panned(Vec2::new(0.5, 0.0)).framing(&regions(), 1.0);
        // Half the shown frame to the right moves the camera half of it left.
        assert!((before.center.x - after.center.x - before.height / 2.0).abs() < 1e-5);
        assert_eq!(after.height, before.height);
    }

    #[test]
    fn zoom_keeps_the_centre_and_stays_in_range() {
        let shot = Shot::of(BodyRegion::Head).panned(Vec2::new(0.1, 0.2));
        let near = shot.zoomed(2.0).framing(&regions(), 1.0);
        let far = shot.framing(&regions(), 1.0);
        assert_eq!(near.center, far.center);
        assert!((near.height * 2.0 - far.height).abs() < 1e-5);
        assert_eq!(shot.zoomed(1000.0).zoom, ZOOM_RANGE.1);
    }
}
