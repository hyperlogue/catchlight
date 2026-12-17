//! The passes around the model: background, the model's stage onto the
//! target, primitives and images.

use bytemuck::{Pod, Zeroable};
use catchlight_core::DecodedTexture;
use catchlight_editor_workbench::{Background, Color, OverlayStyle};

use crate::shapes::{ImageInstance, ShapeInstance};

const SHADER: &str = include_str!("frame.wgsl");

/// What the model renderer draws into: premultiplied linear colour, which
/// the stage keeps sRGB-encoded.
pub const STAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// `frame.wgsl`'s `Frame`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct FrameUniform {
    size: [f32; 2],
    scale: f32,
    background: u32,
    canvas: [f32; 4],
    dots: [f32; 4],
    checker: [f32; 4],
    checker_alt: [f32; 4],
    origin: [f32; 2],
    padding: [f32; 2],
}

impl FrameUniform {
    pub fn new(
        size: [u32; 2],
        origin: [u32; 2],
        scale: f32,
        background: Background,
        style: &OverlayStyle,
    ) -> Self {
        Self {
            size: [size[0] as f32, size[1] as f32],
            origin: [origin[0] as f32, origin[1] as f32],
            padding: [0.0; 2],
            scale,
            background: match background {
                Background::Plain => 0,
                Background::Dots => 1,
                Background::Checker => 2,
            },
            canvas: unorm(style.canvas),
            dots: unorm(style.dots),
            checker: unorm(style.checker),
            checker_alt: unorm(style.checker_alt),
        }
    }
}

fn unorm(color: Color) -> [f32; 4] {
    [color.r, color.g, color.b, color.a].map(|c| f32::from(c) / 255.0)
}

/// What every format's pipelines share.
#[derive(Debug)]
pub struct Shared {
    shader: wgpu::ShaderModule,
    frame_layout: wgpu::BindGroupLayout,
    pub picture_layout: wgpu::BindGroupLayout,
    full_layout: wgpu::PipelineLayout,
    pictured_layout: wgpu::PipelineLayout,
    pub sampler: wgpu::Sampler,
}

impl Shared {
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("editor frame"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("editor frame"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(size_of::<FrameUniform>() as u64),
                },
                count: None,
            }],
        });
        let picture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("editor frame picture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let full_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("editor frame"),
            bind_group_layouts: &[Some(&frame_layout)],
            immediate_size: 0,
        });
        let pictured_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("editor frame picture"),
            bind_group_layouts: &[Some(&frame_layout), Some(&picture_layout)],
            immediate_size: 0,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("editor frame picture"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        Self {
            shader,
            frame_layout,
            picture_layout,
            full_layout,
            pictured_layout,
            sampler,
        }
    }

    pub fn frame_bind_group(
        &self,
        device: &wgpu::Device,
        buffer: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("editor frame"),
            layout: &self.frame_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        })
    }

    pub fn picture_bind_group(
        &self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("editor frame picture"),
            layout: &self.picture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }
}

/// The pipelines for one target format.
#[derive(Debug)]
pub struct Pipelines {
    pub format: wgpu::TextureFormat,
    pub background: wgpu::RenderPipeline,
    pub model: wgpu::RenderPipeline,
    pub shapes: wgpu::RenderPipeline,
    pub images: wgpu::RenderPipeline,
}

impl Pipelines {
    pub fn new(device: &wgpu::Device, shared: &Shared, format: wgpu::TextureFormat) -> Self {
        let constants = [("srgb_target", if format.is_srgb() { 1.0 } else { 0.0 })];
        let pipeline = |label: &str,
                        layout: &wgpu::PipelineLayout,
                        vertex: &str,
                        fragment: &str,
                        buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
                        blend: Option<wgpu::BlendState>| {
            let options = wgpu::PipelineCompilationOptions {
                constants: &constants,
                ..Default::default()
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &shared.shader,
                    entry_point: Some(vertex),
                    buffers,
                    compilation_options: options.clone(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shared.shader,
                    entry_point: Some(fragment),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: options,
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let shape_buffer = wgpu::VertexBufferLayout {
            array_stride: size_of::<ShapeInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &ShapeInstance::ATTRIBUTES,
        };
        let image_buffer = wgpu::VertexBufferLayout {
            array_stride: size_of::<ImageInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &ImageInstance::ATTRIBUTES,
        };
        let over = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        Self {
            format,
            background: pipeline(
                "editor frame background",
                &shared.full_layout,
                "full_vertex",
                "background",
                &[],
                None,
            ),
            model: pipeline(
                "editor frame model",
                &shared.pictured_layout,
                "full_vertex",
                "model",
                &[],
                None,
            ),
            shapes: pipeline(
                "editor frame shapes",
                &shared.full_layout,
                "shape_vertex",
                "shape_fragment",
                &[Some(shape_buffer)],
                over,
            ),
            images: pipeline(
                "editor frame images",
                &shared.pictured_layout,
                "image_vertex",
                "image_fragment",
                &[Some(image_buffer)],
                over,
            ),
        }
    }
}

/// A vertex buffer that grows to hold what it is given.
#[derive(Debug)]
pub struct Growing {
    label: &'static str,
    buffer: Option<wgpu::Buffer>,
}

impl Growing {
    pub const fn new(label: &'static str) -> Self {
        Self {
            label,
            buffer: None,
        }
    }

    /// `None` when `bytes` is empty.
    pub fn write(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bytes: &[u8],
    ) -> Option<&wgpu::Buffer> {
        if bytes.is_empty() {
            return None;
        }
        let needed = bytes.len() as u64;
        if self
            .buffer
            .as_ref()
            .is_none_or(|buffer| buffer.size() < needed)
        {
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size: needed.next_power_of_two().max(4096),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let buffer = self.buffer.as_ref()?;
        queue.write_buffer(buffer, 0, bytes);
        Some(buffer)
    }
}

/// The model's off-screen target, the size of the frame.
#[derive(Debug)]
pub struct Stage {
    pub view: wgpu::TextureView,
    pub bind_group: wgpu::BindGroup,
    size: [u32; 2],
}

impl Stage {
    pub fn ensure<'s>(
        stage: &'s mut Option<Self>,
        device: &wgpu::Device,
        shared: &Shared,
        size: [u32; 2],
    ) -> &'s Self {
        if let Some(held) = stage.take_if(|held| held.size != size) {
            drop(held);
        }
        stage.get_or_insert_with(|| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("editor frame stage"),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: STAGE_FORMAT,
                // Copied from by the model's Overlay, ColorBurn and
                // LinearBurn blends.
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = shared.picture_bind_group(device, &view);
            Self {
                view,
                bind_group,
                size,
            }
        })
    }
}

/// A model texture for [`Primitive::Image`](catchlight_editor_workbench::Primitive::Image),
/// with its mips.
pub fn upload_image(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    shared: &Shared,
    mut decoded: DecodedTexture,
) -> Option<wgpu::BindGroup> {
    let limit = device.limits().max_texture_dimension_2d;
    while decoded.width.max(decoded.height) > limit {
        decoded = decoded.halved();
    }
    if decoded.width == 0 || decoded.height == 0 {
        return None;
    }
    let mut levels = vec![decoded];
    while let Some(last) = levels.last()
        && last.width.max(last.height) > 1
    {
        let next = last.halved();
        levels.push(next);
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("editor frame image"),
        size: wgpu::Extent3d {
            width: levels[0].width,
            height: levels[0].height,
            depth_or_array_layers: 1,
        },
        mip_level_count: levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        // The decoded bytes are premultiplied linear, sRGB-encoded.
        format: STAGE_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (mip, level) in levels.iter().enumerate() {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: mip as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &level.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(level.width * 4),
                rows_per_image: Some(level.height),
            },
            wgpu::Extent3d {
                width: level.width,
                height: level.height,
                depth_or_array_layers: 1,
            },
        );
    }
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Some(shared.picture_bind_group(device, &view))
}
