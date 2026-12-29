//! Where on the screen a drawable can leave a mark.

use super::table::PartRecord;
use glam::{Vec2, Vec4, Vec4Swizzles as _};

#[derive(Copy, Clone, Debug)]
pub(super) struct Aabb2 {
    pub(super) min: Vec2,
    pub(super) max: Vec2,
}

impl Aabb2 {
    pub(super) const fn point(at: Vec2) -> Self {
        Self { min: at, max: at }
    }

    pub(super) fn with(self, at: Vec2) -> Self {
        Self {
            min: self.min.min(at),
            max: self.max.max(at),
        }
    }

    pub(super) fn grown(self, by: f32) -> Self {
        Self {
            min: self.min - by,
            max: self.max + by,
        }
    }
}

/// Framebuffer pixels, within the viewport.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ScreenRect {
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) width: u32,
    pub(super) height: u32,
}

impl ScreenRect {
    const fn right(self) -> u32 {
        self.x + self.width
    }

    const fn bottom(self) -> u32 {
        self.y + self.height
    }

    fn union(self, b: Self) -> Self {
        let (x, y) = (self.x.min(b.x), self.y.min(b.y));
        Self {
            x,
            y,
            width: self.right().max(b.right()) - x,
            height: self.bottom().max(b.bottom()) - y,
        }
    }

    fn intersection(self, b: Self) -> Option<Self> {
        let (x, y) = (self.x.max(b.x), self.y.max(b.y));
        let (right, bottom) = (self.right().min(b.right()), self.bottom().min(b.bottom()));
        (x < right && y < bottom).then(|| Self {
            x,
            y,
            width: right - x,
            height: bottom - y,
        })
    }

    const fn overlaps(self, b: Self) -> bool {
        self.x < b.right() && b.x < self.right() && self.y < b.bottom() && b.y < self.bottom()
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum ScreenBounds {
    Empty,
    /// The whole viewport, or unknown.
    Unbounded,
    Rect(ScreenRect),
}

/// Absorbs floor/ceil rounding and rasterization slack.
const PAD: f32 = 2.0;

impl ScreenBounds {
    /// Of a mesh within `local`, in a viewport of `size` pixels. Unbounded
    /// when a corner is non-finite or on or behind the eye plane, where the
    /// corners no longer bound what is between them.
    pub(super) fn of_mesh(record: &PartRecord, local: Aabb2, size: Vec2) -> Self {
        let corners = [
            local.min,
            Vec2::new(local.max.x, local.min.y),
            Vec2::new(local.min.x, local.max.y),
            local.max,
        ];
        let (mut min, mut max) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
        for corner in corners {
            let Some(pixel) = to_pixel(record.at(corner), size) else {
                return Self::Unbounded;
            };
            min = min.min(pixel);
            max = max.max(pixel);
        }
        let min = (min - PAD).floor().clamp(Vec2::ZERO, size);
        let max = (max + PAD).ceil().clamp(Vec2::ZERO, size);
        if max.cmple(min).any() {
            return Self::Empty;
        }
        let (corner, extent) = (min.as_uvec2(), (max - min).as_uvec2());
        Self::Rect(ScreenRect {
            x: corner.x,
            y: corner.y,
            width: extent.x,
            height: extent.y,
        })
    }

    pub(super) fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unbounded, _) | (_, Self::Unbounded) => Self::Unbounded,
            (Self::Empty, bounds) | (bounds, Self::Empty) => bounds,
            (Self::Rect(a), Self::Rect(b)) => Self::Rect(a.union(b)),
        }
    }

    pub(super) fn intersection(self, other: Self) -> Self {
        match (self, other) {
            (Self::Empty, _) | (_, Self::Empty) => Self::Empty,
            (Self::Unbounded, bounds) | (bounds, Self::Unbounded) => bounds,
            (Self::Rect(a), Self::Rect(b)) => a.intersection(b).map_or(Self::Empty, Self::Rect),
        }
    }

    pub(super) const fn overlaps(self, other: Self) -> bool {
        match (self, other) {
            (Self::Empty, _) | (_, Self::Empty) => false,
            (Self::Rect(a), Self::Rect(b)) => a.overlaps(b),
            _ => true,
        }
    }

    /// None for the whole viewport.
    pub(super) const fn rect(self) -> Option<ScreenRect> {
        match self {
            Self::Rect(rect) => Some(rect),
            Self::Empty | Self::Unbounded => None,
        }
    }
}

/// Clip space has y up, the framebuffer down.
fn to_pixel(clip: Vec4, size: Vec2) -> Option<Vec2> {
    if !clip.w.is_finite() || clip.w <= 1e-6 {
        return None;
    }
    let ndc = clip.xy() / clip.w;
    let pixel = (ndc * Vec2::new(0.5, -0.5) + 0.5) * size;
    pixel.is_finite().then_some(pixel)
}
