//! Every way to draw, built when first asked for.

use super::blend::{blend_state, reads_behind};
use super::geometry::VERTEX_LAYOUTS;
use super::table::PAGE_BYTES;
use super::textures::PUPPET_TEXTURE_FORMAT;
use crate::shaders;
use catchlight_core::{BlendMode, MaskMode, Model, ModelMask, ModelNodeKind};
use std::sync::OnceLock;
use wgpu::util::DeviceExt as _;

/// Masks a sampled mask texture holds at once.
pub(super) const CHANNELS: usize = 4;
pub(super) const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// What a draw covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shape {
    /// A mesh.
    Part,
    /// The viewport.
    Blit,
}

/// Which of the pixels it covers a draw may paint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Clip {
    Open,
    Inside,
    /// Outside of what the stencil marks. A sampled mask starts out full
    /// instead.
    Outside,
}

/// What a draw does to the pixels it covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Paint {
    Color(BlendMode, Clip),
    /// Leaves 1 in every color channel where it masks.
    Coverage,
    /// Marks the stencil where it masks.
    Stencil,
    /// Fills or clears one channel of a sampled mask where it masks.
    Channel(u8, bool),
}

const PAINTS: usize = BlendMode::ALL.len() * 3 + 2 + CHANNELS * 2;

impl Paint {
    const fn index(self) -> usize {
        const COLORS: usize = BlendMode::ALL.len() * 3;
        match self {
            Self::Color(blend, clip) => blend as usize * 3 + clip as usize,
            Self::Coverage => COLORS,
            Self::Stencil => COLORS + 1,
            Self::Channel(channel, fills) => COLORS + 2 + channel as usize * 2 + fills as usize,
        }
    }
}

/// How [`Pipelines`] mask a part.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum StencilMode {
    /// The stencil path, except on GL devices (WebGL2 included): Chromium's
    /// software WebGL2 fails `Depth24PlusStencil8`, so they discard on
    /// sampled mask alpha instead.
    #[default]
    Auto,
    /// The alpha-discard path on every backend.
    Off,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PipelineOptions {
    pub stencil: StencilMode,
}

pub(super) enum Masking {
    /// Sources mark the stencil and what they clip tests it, in one pass.
    Stencil,
    /// Sources fill a channel of a texture in a pass before.
    Sampled(MaskLayouts),
}

pub(super) struct MaskLayouts {
    /// A unit vector per channel, each at its own offset.
    channels: wgpu::Buffer,
    channel_stride: u64,
    mask: wgpu::BindGroupLayout,
    mask_and_behind: wgpu::BindGroupLayout,
}

/// Shared across every puppet in one world; made once per (device,
/// `surface_format`).
pub struct Pipelines {
    pub surface_format: wgpu::TextureFormat,
    device: wgpu::Device,
    pub(super) masking: Masking,
    /// For meshes, whose UVs may leave the texture.
    part_shader: wgpu::ShaderModule,
    blit_shader: OnceLock<wgpu::ShaderModule>,
    border: bool,
    built: [[OnceLock<wgpu::RenderPipeline>; PAINTS]; 2],
    pub(super) table_layout: wgpu::BindGroupLayout,
    pub(super) texture_layout: wgpu::BindGroupLayout,
    behind_layout: wgpu::BindGroupLayout,
    pub(super) texture_sampler: wgpu::Sampler,
    pub(super) blit_sampler: wgpu::Sampler,
    pub(super) mip_layout: wgpu::BindGroupLayout,
    pub(super) mip_pipeline: wgpu::RenderPipeline,
}

impl std::fmt::Debug for Pipelines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pipelines")
            .field("surface_format", &self.surface_format)
            .field("stencil", &self.has_stencil())
            .finish_non_exhaustive()
    }
}

const fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            multisampled: false,
            view_dimension: wgpu::TextureViewDimension::D2,
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
        },
        count: None,
    }
}

const fn uniform_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    has_dynamic_offset: bool,
    size: u64,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset,
            min_binding_size: wgpu::BufferSize::new(size),
        },
        count: None,
    }
}

const CHANNEL_BYTES: u64 = size_of::<[f32; 4]>() as u64;

/// Depth is never tested or written; only the stencil half is used.
fn stencil_state(
    compare: wgpu::CompareFunction,
    pass_op: wgpu::StencilOperation,
) -> wgpu::DepthStencilState {
    let face = wgpu::StencilFaceState {
        compare,
        fail_op: wgpu::StencilOperation::Keep,
        depth_fail_op: wgpu::StencilOperation::Keep,
        pass_op,
    };
    wgpu::DepthStencilState {
        format: wgpu::TextureFormat::Depth24PlusStencil8,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::Always),
        stencil: wgpu::StencilState {
            front: face,
            back: face,
            read_mask: 0xff,
            write_mask: if matches!(pass_op, wgpu::StencilOperation::Keep) {
                0
            } else {
                0xff
            },
        },
        bias: wgpu::DepthBiasState::default(),
    }
}

impl Pipelines {
    #[must_use]
    pub fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        options: PipelineOptions,
    ) -> Self {
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let sampler = |label, address_mode, mipmap_filter, anisotropy_clamp| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                address_mode_u: address_mode,
                address_mode_v: address_mode,
                address_mode_w: address_mode,
                border_color: matches!(address_mode, wgpu::AddressMode::ClampToBorder)
                    .then_some(wgpu::SamplerBorderColor::TransparentBlack),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter,
                anisotropy_clamp,
                ..Default::default()
            })
        };

        let stencil = match options.stencil {
            StencilMode::Auto => device.adapter_info().backend != wgpu::Backend::Gl,
            StencilMode::Off => false,
        };
        let masking = if stencil {
            Masking::Stencil
        } else {
            let channel = uniform_entry(1, wgpu::ShaderStages::FRAGMENT, false, CHANNEL_BYTES);
            let channel_stride =
                CHANNEL_BYTES.max(device.limits().min_uniform_buffer_offset_alignment.into());
            let mut selectors = vec![0.0f32; channel_stride as usize / 4 * CHANNELS];
            for channel in 0..CHANNELS {
                selectors[channel_stride as usize / 4 * channel + channel] = 1.0;
            }
            Masking::Sampled(MaskLayouts {
                channels: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Mask channels"),
                    contents: bytemuck::cast_slice(&selectors),
                    usage: wgpu::BufferUsages::UNIFORM,
                }),
                channel_stride,
                mask: layout("Mask", &[texture_entry(0), channel]),
                mask_and_behind: layout(
                    "Mask and behind",
                    &[texture_entry(0), channel, texture_entry(2)],
                ),
            })
        };

        // Only native backends clamp to a border; the shader emulates one
        // elsewhere.
        let border = !device
            .features()
            .contains(wgpu::Features::ADDRESS_MODE_CLAMP_TO_BORDER);
        let edge = wgpu::AddressMode::ClampToEdge;
        let mip_layout = layout("Mip source", &[texture_entry(0)]);
        Self {
            surface_format,
            masking,
            part_shader: shader(device, shaders::part(border)),
            blit_shader: OnceLock::new(),
            border,
            built: std::array::from_fn(|_| std::array::from_fn(|_| OnceLock::new())),
            table_layout: layout(
                "Part table",
                &[uniform_entry(
                    0,
                    wgpu::ShaderStages::VERTEX,
                    true,
                    PAGE_BYTES,
                )],
            ),
            texture_layout: layout(
                "Color texture",
                &[
                    texture_entry(0),
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            ),
            behind_layout: layout("Behind", &[texture_entry(2)]),
            // Linear mip filtering avoids banding at fractional mip levels.
            // wgpu clamps anisotropy to what the hardware has, and requires
            // every filter Linear for it.
            texture_sampler: sampler(
                "Part texture",
                if border {
                    edge
                } else {
                    wgpu::AddressMode::ClampToBorder
                },
                wgpu::MipmapFilterMode::Linear,
                8,
            ),
            blit_sampler: sampler("Blit", edge, wgpu::MipmapFilterMode::Nearest, 1),
            mip_pipeline: mip_pipeline(device, &mip_layout),
            mip_layout,
            device: device.clone(),
        }
    }

    pub(super) const fn has_stencil(&self) -> bool {
        matches!(self.masking, Masking::Stencil)
    }

    /// Masked runs one pass can hold: a stencil value or a channel for each.
    pub(super) const fn masks_per_pass(&self) -> usize {
        match self.masking {
            Masking::Stencil => 255,
            Masking::Sampled(_) => CHANNELS,
        }
    }

    /// How a mask clips; `inverted` when all it does is dodge.
    pub(super) const fn clip(&self, inverted: bool) -> Clip {
        if inverted && self.has_stencil() {
            Clip::Outside
        } else {
            Clip::Inside
        }
    }

    pub(super) fn get(&self, shape: Shape, paint: Paint) -> &wgpu::RenderPipeline {
        self.built[shape as usize][paint.index()].get_or_init(|| self.build(shape, paint))
    }

    /// Builds what nearly every character takes, for which no model is needed:
    /// whoever has yet to read one lets the GPU begin meanwhile.
    pub fn build_usual(&self) {
        for clip in [Clip::Open, Clip::Inside] {
            self.get(Shape::Part, Paint::Color(BlendMode::Normal, clip));
        }
        if self.has_stencil() {
            self.get(Shape::Part, Paint::Stencil);
        } else {
            for channel in 0..CHANNELS {
                self.get(Shape::Part, Paint::Channel(channel as u8, true));
            }
        }
    }

    /// Builds what a drawable with these masks takes, so that its first frame
    /// does not have to.
    fn build_for(&self, shape: Shape, blend: BlendMode, masks: &[ModelMask]) {
        let dodges = |mask: &ModelMask| mask.mode() == MaskMode::DodgeMask;
        let clip = if masks.is_empty() {
            Clip::Open
        } else {
            self.clip(masks.iter().all(dodges))
        };
        self.get(shape, Paint::Color(blend, clip));
        for mask in masks {
            if self.has_stencil() {
                self.get(Shape::Part, Paint::Stencil);
            } else {
                for channel in 0..CHANNELS {
                    self.get(Shape::Part, Paint::Channel(channel as u8, !dodges(mask)));
                }
            }
        }
    }

    /// Builds what a model's nodes are drawn with. What is left out, such as
    /// for a composite that masks, is built when it is first drawn.
    pub fn build_for_model(&self, model: &Model) {
        for id in &model.nodes_in_order() {
            match model.node(id).map(|node| &node.kind) {
                Some(ModelNodeKind::Part(part)) => {
                    self.build_for(Shape::Part, part.blend_mode, part.masks());
                }
                Some(ModelNodeKind::Composite(composite)) => {
                    self.build_for(Shape::Blit, composite.blend_mode, composite.masks());
                }
                _ => {}
            }
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn built(&self) -> usize {
        self.built
            .iter()
            .flatten()
            .filter_map(OnceLock::get)
            .count()
    }

    fn build(&self, shape: Shape, paint: Paint) -> wgpu::RenderPipeline {
        use wgpu::{ColorWrites, CompareFunction, StencilOperation};

        let layouts = match &self.masking {
            Masking::Stencil => None,
            Masking::Sampled(layouts) => Some(layouts),
        };
        let mut extra = None;
        let mut fragment = String::from("fs_mask");
        let mut format = self.surface_format;
        let mut blend = wgpu::BlendState::REPLACE;
        let mut writes = ColorWrites::ALL;
        let mut stencil = (CompareFunction::Always, StencilOperation::Keep);
        match paint {
            Paint::Color(mode, clip) => {
                blend = blend_state(mode);
                fragment = String::from(match mode {
                    BlendMode::Overlay => "fs_overlay",
                    BlendMode::ColorBurn => "fs_color_burn",
                    BlendMode::LinearBurn => "fs_linear_burn",
                    _ => "fs_main",
                });
                if reads_behind(mode) {
                    extra = Some(&self.behind_layout);
                }
                stencil.0 = match clip {
                    Clip::Open => CompareFunction::Always,
                    Clip::Inside => CompareFunction::Equal,
                    Clip::Outside => CompareFunction::NotEqual,
                };
                if let Some(layouts) = layouts.filter(|_| clip != Clip::Open) {
                    fragment += "_clipped";
                    extra = Some(match extra {
                        Some(_) => &layouts.mask_and_behind,
                        None => &layouts.mask,
                    });
                }
            }
            Paint::Coverage => {}
            Paint::Stencil => {
                writes = ColorWrites::empty();
                stencil.1 = StencilOperation::Replace;
            }
            Paint::Channel(channel, fills) => {
                format = MASK_FORMAT;
                writes = ColorWrites::from_bits_truncate(1 << channel);
                if !fills {
                    let nothing = wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::Zero,
                        dst_factor: wgpu::BlendFactor::Zero,
                        operation: wgpu::BlendOperation::Add,
                    };
                    blend = wgpu::BlendState {
                        color: nothing,
                        alpha: nothing,
                    };
                }
            }
        }

        let label = format!("{shape:?} {paint:?}");
        let mut groups = vec![Some(&self.table_layout), Some(&self.texture_layout)];
        groups.extend(extra.map(Some));
        let layout = self
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(&label),
                bind_group_layouts: &groups,
                immediate_size: 0,
            });
        let (module, vertex, buffers) = match shape {
            Shape::Part => (&self.part_shader, "vs_part", VERTEX_LAYOUTS.as_slice()),
            Shape::Blit => (self.blit_shader(), "vs_blit", [].as_slice()),
        };
        self.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(&label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some(vertex),
                    buffers,
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(&fragment),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: writes,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                // A pass and its pipelines must agree on the attachment, so
                // every one carries it.
                depth_stencil: self
                    .has_stencil()
                    .then(|| stencil_state(stencil.0, stencil.1)),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
    }

    /// A blit's UVs stay inside its texture.
    fn blit_shader(&self) -> &wgpu::ShaderModule {
        if self.border {
            self.blit_shader
                .get_or_init(|| shader(&self.device, shaders::part(false)))
        } else {
            &self.part_shader
        }
    }

    pub(super) fn bind_texture(
        &self,
        device: &wgpu::Device,
        label: &str,
        view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    pub(super) fn bind_behind(
        &self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Behind"),
            layout: &self.behind_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(view),
            }],
        })
    }
}

impl MaskLayouts {
    /// One channel of `mask`, with `behind` for blends that read it.
    pub(super) fn bind(
        &self,
        device: &wgpu::Device,
        mask: &wgpu::TextureView,
        channel: usize,
        behind: Option<&wgpu::TextureView>,
    ) -> wgpu::BindGroup {
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(mask),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &self.channels,
                    offset: self.channel_stride * channel as u64,
                    size: wgpu::BufferSize::new(CHANNEL_BYTES),
                }),
            },
        ];
        entries.extend(behind.map(|view| wgpu::BindGroupEntry {
            binding: 2,
            resource: wgpu::BindingResource::TextureView(view),
        }));
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Mask"),
            layout: if behind.is_some() {
                &self.mask_and_behind
            } else {
                &self.mask
            },
            entries: &entries,
        })
    }
}

pub(super) fn shader(device: &wgpu::Device, (label, code): shaders::Source) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(code.into()),
    })
}

fn mip_pipeline(device: &wgpu::Device, layout: &wgpu::BindGroupLayout) -> wgpu::RenderPipeline {
    let module = shader(device, shaders::mip_downsample());
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Mip downsample"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Mip downsample"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            targets: &[Some(PUPPET_TEXTURE_FORMAT.into())],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_paint_owns_its_slot() {
        let clips = [Clip::Open, Clip::Inside, Clip::Outside];
        let mut taken = [false; PAINTS];
        let paints = BlendMode::ALL
            .iter()
            .flat_map(|&blend| clips.map(|clip| Paint::Color(blend, clip)))
            .chain([Paint::Coverage, Paint::Stencil])
            .chain((0..CHANNELS as u8).flat_map(|c| [false, true].map(|f| Paint::Channel(c, f))));
        for paint in paints {
            assert!(
                !std::mem::replace(&mut taken[paint.index()], true),
                "{paint:?}"
            );
        }
        assert!(taken.iter().all(|&t| t));
    }
}
