//! Cutting a rotated rectangle out of a frame, as the models want their input.

use glam::Vec2;

use crate::Frame;

/// A rectangle on the frame, in pixels with y down. `rotation` is the angle
/// of its own x axis in the frame, in radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Roi {
    pub center: Vec2,
    pub size: Vec2,
    pub rotation: f32,
}

impl Roi {
    /// The square around the whole frame that a letterboxed input covers.
    pub fn letterbox(frame: &Frame<'_>) -> Self {
        let (w, h) = (frame.width() as f32, frame.height() as f32);
        Self {
            center: Vec2::new(w, h) / 2.0,
            size: Vec2::splat(w.max(h)),
            rotation: 0.0,
        }
    }

    /// The frame position of `uv`, which runs -0.5..0.5 across the rectangle.
    pub fn to_frame(self, uv: Vec2) -> Vec2 {
        let (sin, cos) = self.rotation.sin_cos();
        let p = uv * self.size;
        self.center + Vec2::new(cos * p.x - sin * p.y, sin * p.x + cos * p.y)
    }
}

/// What a sample outside the frame reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Border {
    Black,
    Edge,
}

/// Resamples `roi` to `side` x `side` RGB, bilinearly, as `value / 255 *
/// scale + offset`, replacing `out`.
pub fn crop(
    frame: &Frame<'_>,
    roi: Roi,
    side: usize,
    border: Border,
    scale: f32,
    offset: f32,
    out: &mut Vec<f32>,
) {
    out.clear();
    out.reserve(side * side * 3);
    let (w, h) = (i64::from(frame.width()), i64::from(frame.height()));
    let rgb = frame.rgb();
    let texel = |x: i64, y: i64| -> [f32; 3] {
        let (x, y) = match border {
            Border::Edge => (x.clamp(0, w - 1), y.clamp(0, h - 1)),
            Border::Black if x < 0 || y < 0 || x >= w || y >= h => return [0.0; 3],
            Border::Black => (x, y),
        };
        let i = (y * w + x) as usize * 3;
        match rgb.get(i..i + 3) {
            Some(&[r, g, b]) => [f32::from(r), f32::from(g), f32::from(b)],
            _ => [0.0; 3],
        }
    };
    let scale = scale / 255.0;
    for row in 0..side {
        for col in 0..side {
            // MediaPipe's own cropping reads a texel's index as its position
            // on both sides, and the models were trained through it.
            let p = roi.to_frame(Vec2::new(col as f32, row as f32) / side as f32 - 0.5);
            let base = p.floor();
            let f = p - base;
            let (x, y) = (base.x as i64, base.y as i64);
            let (a, b, c, d) = (
                texel(x, y),
                texel(x + 1, y),
                texel(x, y + 1),
                texel(x + 1, y + 1),
            );
            for ch in 0..3 {
                let top = a[ch] + (b[ch] - a[ch]) * f.x;
                let bottom = c[ch] + (d[ch] - c[ch]) * f.x;
                out.push((top + (bottom - top) * f.y) * scale + offset);
            }
        }
    }
}
