//! The viewport's rounded corners. The surface is a rectangle the window
//! cannot clip, so where a corner of it meets a rounded corner of the
//! centre column the render thread paints the column's border and what lies
//! outside it into the surface itself, last, over every presented frame.

use catchlight_ui::TOKENS;
use catchlight_ui::gpui::Rgba;

/// Which corners of the viewport the render thread rounds, and how.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rounding {
    /// Top-left, top-right, bottom-right, bottom-left.
    pub corners: [bool; 4],
    /// The column's outer corner radius and its border's width, in logical
    /// pixels. The viewport sits inside the border.
    pub radius: f32,
    pub border: f32,
    /// Opaque sRGB-encoded colours: the border's and what the window shows
    /// around the column.
    pub border_color: [f32; 3],
    pub outside: [f32; 3],
    /// Device pixels per logical pixel.
    pub scale: f32,
}

impl Rounding {
    /// The centre column's, at `scale`: its top corners are the viewport's
    /// unless a bar sits `above` it; the dock is always under it.
    pub fn column(above: bool, scale: f32) -> Self {
        let rgb = |color: Rgba| [color.r, color.g, color.b];
        Self {
            corners: [!above, !above, false, false],
            radius: TOKENS.radius_large.into(),
            border: 1.0,
            border_color: rgb(TOKENS.border),
            outside: rgb(TOKENS.crust),
            scale,
        }
    }

    /// For each rounded corner, the border's circle then the outside's, on
    /// a target of `size` device pixels.
    fn instances(&self, size: [u32; 2], srgb: bool) -> Vec<Instance> {
        let [width, height] = size.map(|side| side as f32);
        let border = self.border * self.scale;
        // The inner edge's radius, and the side of the square it bounds.
        let inner = (self.radius * self.scale - border).max(0.0);
        let side = inner.min(width).min(height);
        let color = |[r, g, b]: [f32; 3]| {
            let rgb = [r, g, b].map(|c| if srgb { decode(c) } else { c });
            [rgb[0], rgb[1], rgb[2], 1.0]
        };
        let mut instances = Vec::new();
        for (corner, rounded) in self.corners.into_iter().enumerate() {
            if !rounded || side <= 0.0 {
                continue;
            }
            let (right, bottom) = match corner {
                0 => (false, false),
                1 => (true, false),
                2 => (true, true),
                _ => (false, true),
            };
            let left = if right { width - side } else { 0.0 };
            let top = if bottom { height - side } else { 0.0 };
            let centre = [
                if right { width - inner } else { inner },
                if bottom { height - inner } else { inner },
            ];
            for (radius, fill) in [(inner, self.border_color), (inner + border, self.outside)] {
                instances.push(Instance {
                    rect: [left, top, left + side, top + side],
                    circle: [centre[0], centre[1], radius],
                    color: color(fill),
                    size: [width, height],
                });
            }
        }
        instances
    }
}

fn decode(encoded: f32) -> f32 {
    if encoded <= 0.04045 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// One corner square and the circle past which it is painted.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Instance {
    rect: [f32; 4],
    circle: [f32; 3],
    color: [f32; 4],
    size: [f32; 2],
}

impl Instance {
    const FLOATS: usize = 4 + 3 + 4 + 2;
    const ATTRIBUTES: [wgpu::VertexAttribute; 4] =
        wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x3, 2 => Float32x4, 3 => Float32x2];

    fn floats(&self) -> impl Iterator<Item = f32> {
        let Self {
            rect,
            circle,
            color,
            size,
        } = *self;
        rect.into_iter().chain(circle).chain(color).chain(size)
    }
}

/// The pass, made once for the surface's format.
#[derive(Debug)]
pub struct CornerPass {
    pipeline: wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
    srgb: bool,
}

/// Two circles for each of four corners.
const MOST: u64 = 8;

impl CornerPass {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("editor viewport corners"),
            source: wgpu::ShaderSource::Wgsl(include_str!("corners.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("editor viewport corners"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let stride = (Instance::FLOATS * size_of::<f32>()) as u64;
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("editor viewport corners"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("corner_vertex"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: stride,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &Instance::ATTRIBUTES,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("corner_fragment"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("editor viewport corners"),
            size: stride * MOST,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            buffer,
            srgb: format.is_srgb(),
        }
    }

    /// Paints `rounding`'s corners over what `view`, `size` device pixels,
    /// already holds.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &wgpu::TextureView,
        size: [u32; 2],
        rounding: &Rounding,
    ) {
        let instances = self.instances(size, rounding);
        if instances.is_empty() {
            return;
        }
        let bytes: Vec<u8> = instances
            .iter()
            .flat_map(Instance::floats)
            .flat_map(f32::to_ne_bytes)
            .collect();
        queue.write_buffer(&self.buffer, 0, &bytes);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("editor viewport corners"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("editor viewport corners"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_vertex_buffer(0, self.buffer.slice(..));
            pass.draw(0..6, 0..instances.len() as u32);
        }
        queue.submit(std::iter::once(encoder.finish()));
    }

    fn instances(&self, size: [u32; 2], rounding: &Rounding) -> Vec<Instance> {
        if size.contains(&0) {
            return Vec::new();
        }
        rounding.instances(size, self.srgb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_above_squares_the_top_corners_and_the_dock_the_bottom() {
        assert_eq!(
            Rounding::column(false, 1.0).corners,
            [true, true, false, false]
        );
        assert_eq!(Rounding::column(true, 1.0).corners, [false; 4]);
        assert!(
            Rounding::column(true, 2.0)
                .instances([800, 600], false)
                .is_empty()
        );
    }

    #[test]
    fn corners_scale_with_the_display_inside_the_border() {
        let rounding = Rounding::column(false, 2.0);
        let instances = rounding.instances([800, 600], false);
        let circles: Vec<_> = instances
            .iter()
            .map(|instance| (instance.rect, instance.circle))
            .collect();
        // A 12 px radius and a 1 px border at scale 2: the inner edge is a
        // 22 px circle centred 22 px in, and the outer one 24 px.
        assert_eq!(
            circles,
            [
                ([0.0, 0.0, 22.0, 22.0], [22.0, 22.0, 22.0]),
                ([0.0, 0.0, 22.0, 22.0], [22.0, 22.0, 24.0]),
                ([778.0, 0.0, 800.0, 22.0], [778.0, 22.0, 22.0]),
                ([778.0, 0.0, 800.0, 22.0], [778.0, 22.0, 24.0]),
            ]
        );
        assert_eq!(instances[0].color[..3], rounding.border_color);
        assert_eq!(instances[1].color[..3], rounding.outside);
    }
}
