//! Four points at once, a column per axis.

use std::ops::{Add, Mul, Sub};

use glam::{Affine2, Mat2, Vec2, Vec4};

/// How many vertices are worked on at once. Lists of offsets are filled up to
/// a whole number of it.
pub const LANES: usize = 4;

#[derive(Debug, Clone, Copy)]
pub struct Points {
    pub x: Vec4,
    pub y: Vec4,
}

impl Points {
    #[inline(always)]
    pub const fn new(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> Self {
        Self {
            x: Vec4::new(a.x, b.x, c.x, d.x),
            y: Vec4::new(a.y, b.y, c.y, d.y),
        }
    }

    #[inline(always)]
    pub fn load(points: &[Vec2; LANES]) -> Self {
        // Two reads, where picking out each number can become eight.
        let [ab, cd]: [Vec4; 2] = bytemuck::cast(*points);
        Self {
            x: Vec4::new(ab.x, ab.z, cd.x, cd.z),
            y: Vec4::new(ab.y, ab.w, cd.y, cd.w),
        }
    }

    /// The points at four places of a longer list.
    #[inline(always)]
    pub const fn pick(points: &[Vec2], a: u32, b: u32, c: u32, d: u32) -> Self {
        Self::new(
            points[a as usize],
            points[b as usize],
            points[c as usize],
            points[d as usize],
        )
    }

    #[inline(always)]
    pub fn store(self) -> [Vec2; LANES] {
        let Self { x, y } = self;
        [
            Vec2::new(x.x, y.x),
            Vec2::new(x.y, y.y),
            Vec2::new(x.z, y.z),
            Vec2::new(x.w, y.w),
        ]
    }

    #[inline(always)]
    pub fn turned(self, m: &Mat2) -> Self {
        Self {
            x: self.x * m.x_axis.x + self.y * m.y_axis.x,
            y: self.x * m.x_axis.y + self.y * m.y_axis.y,
        }
    }

    #[inline(always)]
    pub fn placed(self, m: &Affine2) -> Self {
        let turned = self.turned(&m.matrix2);
        Self {
            x: turned.x + m.translation.x,
            y: turned.y + m.translation.y,
        }
    }
}

impl Add for Points {
    type Output = Self;
    #[inline(always)]
    fn add(self, other: Self) -> Self {
        Self {
            x: self.x + other.x,
            y: self.y + other.y,
        }
    }
}

impl Sub for Points {
    type Output = Self;
    #[inline(always)]
    fn sub(self, other: Self) -> Self {
        Self {
            x: self.x - other.x,
            y: self.y - other.y,
        }
    }
}

/// Scales each point by its own factor.
impl Mul<Vec4> for Points {
    type Output = Self;
    #[inline(always)]
    fn mul(self, factors: Vec4) -> Self {
        Self {
            x: self.x * factors,
            y: self.y * factors,
        }
    }
}
