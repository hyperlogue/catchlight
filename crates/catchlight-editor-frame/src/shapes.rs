//! Primitives as the instances one draw call draws many of.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use catchlight_core::TexId;
use catchlight_editor_workbench::{Color, Primitive, Stroke};

const LINE: u32 = 0;
const TRIANGLE: u32 = 1;
const RECT: u32 = 2;
const CIRCLE: u32 = 3;

/// `frame.wgsl`'s `Shape`. Points and sizes in logical pixels; colours
/// sRGB-encoded, straight alpha.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct ShapeInstance {
    a: [f32; 2],
    b: [f32; 2],
    c: [f32; 2],
    size: [f32; 2],
    fill: [u8; 4],
    stroke: [u8; 4],
    kind: u32,
    _pad: u32,
}

impl ShapeInstance {
    pub const ATTRIBUTES: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
        0 => Float32x2,
        1 => Float32x2,
        2 => Float32x2,
        3 => Float32x2,
        4 => Unorm8x4,
        5 => Unorm8x4,
        6 => Uint32,
    ];
}

/// `frame.wgsl`'s `Image`, in logical pixels.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct ImageInstance {
    corners: [[f32; 2]; 4],
    opacity: f32,
}

impl ImageInstance {
    pub const ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
        0 => Float32x2,
        1 => Float32x2,
        2 => Float32x2,
        3 => Float32x2,
        4 => Float32,
    ];
}

/// One draw call, in the order the primitives came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Batch {
    Shapes(Range<u32>),
    /// One instance of the image buffer.
    Image {
        texture: TexId,
        instance: u32,
    },
}

/// The frame's primitives as instances and the draw calls over them.
#[derive(Debug, Default)]
pub struct Batches {
    pub shapes: Vec<ShapeInstance>,
    pub images: Vec<ImageInstance>,
    pub batches: Vec<Batch>,
}

impl Batches {
    /// `drawable` says whether an image's texture is ready; one that is not
    /// is left out. So is a primitive with a non-finite number, which would
    /// smear across the target.
    pub fn build(&mut self, primitives: &[Primitive], mut drawable: impl FnMut(&TexId) -> bool) {
        self.shapes.clear();
        self.images.clear();
        self.batches.clear();
        let mut run_start = 0u32;
        for primitive in primitives {
            if let Primitive::Image {
                texture,
                corners,
                opacity,
            } = primitive
            {
                let finite = corners.iter().all(|corner| corner.is_finite()) && opacity.is_finite();
                if !finite || !drawable(texture) {
                    continue;
                }
                self.close_run(&mut run_start);
                self.batches.push(Batch::Image {
                    texture: texture.clone(),
                    instance: self.images.len() as u32,
                });
                self.images.push(ImageInstance {
                    corners: corners.map(|corner| corner.to_array()),
                    opacity: opacity.clamp(0.0, 1.0),
                });
            } else if let Some(shape) = shape(primitive) {
                self.shapes.push(shape);
            }
        }
        self.close_run(&mut run_start);
    }

    fn close_run(&mut self, start: &mut u32) {
        let end = self.shapes.len() as u32;
        if end > *start {
            self.batches.push(Batch::Shapes(*start..end));
        }
        *start = end;
    }
}

fn shape(primitive: &Primitive) -> Option<ShapeInstance> {
    let none = Color {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };
    let stroke_of = |stroke: &Option<Stroke>| {
        stroke.map_or((none, 0.0), |stroke| (stroke.color, stroke.width.max(0.0)))
    };
    let instance = match primitive {
        Primitive::Line {
            from,
            to,
            width,
            color,
        } => ShapeInstance {
            a: from.to_array(),
            b: to.to_array(),
            c: [0.0; 2],
            size: [width.max(0.0), 0.0],
            fill: rgba(none),
            stroke: rgba(*color),
            kind: LINE,
            _pad: 0,
        },
        Primitive::Triangle { points, color } => ShapeInstance {
            a: points[0].to_array(),
            b: points[1].to_array(),
            c: points[2].to_array(),
            size: [0.0; 2],
            fill: rgba(*color),
            stroke: rgba(none),
            kind: TRIANGLE,
            _pad: 0,
        },
        Primitive::Rect {
            min,
            max,
            fill,
            stroke,
        } => {
            let (stroke, width) = stroke_of(stroke);
            ShapeInstance {
                a: min.to_array(),
                b: max.to_array(),
                c: [0.0; 2],
                size: [0.0, width],
                fill: rgba(fill.unwrap_or(none)),
                stroke: rgba(stroke),
                kind: RECT,
                _pad: 0,
            }
        }
        Primitive::Circle {
            center,
            radius,
            fill,
            stroke,
        } => {
            let (stroke, width) = stroke_of(stroke);
            ShapeInstance {
                a: center.to_array(),
                b: [0.0; 2],
                c: [0.0; 2],
                size: [radius.max(0.0), width],
                fill: rgba(fill.unwrap_or(none)),
                stroke: rgba(stroke),
                kind: CIRCLE,
                _pad: 0,
            }
        }
        Primitive::Image { .. } => return None,
    };
    let numbers = instance
        .a
        .iter()
        .chain(&instance.b)
        .chain(&instance.c)
        .chain(&instance.size);
    numbers
        .into_iter()
        .all(|n| n.is_finite())
        .then_some(instance)
}

const fn rgba(color: Color) -> [u8; 4] {
    [color.r, color.g, color.b, color.a]
}

#[cfg(test)]
mod tests {
    use super::*;
    use catchlight_core::Vec2;

    fn line(x: f32) -> Primitive {
        Primitive::Line {
            from: Vec2::new(x, 0.0),
            to: Vec2::new(x, 10.0),
            width: 1.0,
            color: Color::hex(0xffffff),
        }
    }

    fn image(texture: &TexId) -> Primitive {
        Primitive::Image {
            texture: texture.clone(),
            corners: [Vec2::ZERO; 4],
            opacity: 1.0,
        }
    }

    #[test]
    fn shapes_between_images_share_a_draw_call_and_keep_their_order() {
        let a = TexId::new("a").unwrap();
        let missing = TexId::new("missing").unwrap();
        let mut batches = Batches::default();
        let primitives = [
            line(0.0),
            line(1.0),
            image(&a),
            line(2.0),
            image(&missing),
            line(3.0),
            line(f32::NAN),
            image(&a),
        ];
        batches.build(&primitives, |id| *id == a);
        assert_eq!(
            batches.batches,
            [
                Batch::Shapes(0..2),
                Batch::Image {
                    texture: a.clone(),
                    instance: 0
                },
                Batch::Shapes(2..4),
                Batch::Image {
                    texture: a.clone(),
                    instance: 1
                },
            ]
        );
        assert_eq!(batches.shapes.len(), 4);
    }
}
