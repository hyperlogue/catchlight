//! What a device makes. Each type wgpu holds wraps an `Rc`, which recorded
//! commands share: a resource may be dropped before the submit that uses it.

use std::cell::{Cell, OnceCell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use web_sys::{
    WebGl2RenderingContext as Gl, WebGlBuffer, WebGlFramebuffer, WebGlSampler, WebGlTexture,
};
use wgpu::custom;

use super::context::{Context, State};
use super::glsl::GRID;
use super::shader::Program;
use super::{complain, opaque, ours};

const TEXTURE_MAX_ANISOTROPY: u32 = 0x84FE;

pub struct Buffer {
    context: Rc<Context>,
    /// None for one that is only read back.
    pub raw: Option<WebGlBuffer>,
    pub id: u32,
    /// WebGL keeps indices apart: their buffer binds to no other target.
    pub target: u32,
    /// What is mapped, or read back so far.
    pub bytes: RefCell<Vec<u8>>,
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.context.gl.delete_buffer(self.raw.as_ref());
    }
}

impl Buffer {
    pub fn new(context: &Rc<Context>, desc: &wgpu::BufferDescriptor<'_>) -> Self {
        let gl = &context.gl;
        let size = desc.size as usize;
        let target = if desc.usage.contains(wgpu::BufferUsages::INDEX) {
            Gl::ELEMENT_ARRAY_BUFFER
        } else {
            Gl::ARRAY_BUFFER
        };
        let on_cpu = desc.usage.contains(wgpu::BufferUsages::MAP_READ);
        let buffer = Self {
            context: context.clone(),
            raw: if on_cpu { None } else { gl.create_buffer() },
            id: context.id(),
            target,
            bytes: RefCell::new(if on_cpu || desc.mapped_at_creation {
                vec![0; size]
            } else {
                Vec::new()
            }),
        };
        if buffer.raw.is_some() && !desc.mapped_at_creation {
            context.state.borrow_mut().buffer(context, &buffer);
            gl.buffer_data_with_i32(target, size as i32, Gl::DYNAMIC_DRAW);
        }
        buffer
    }

    pub fn write(&self, offset: u64, data: &[u8]) {
        let context = &self.context;
        context.state.borrow_mut().buffer(context, self);
        context
            .gl
            .buffer_sub_data_with_i32_and_u8_array(self.target, offset as i32, data);
    }
}

pub struct BufferHandle(pub Rc<Buffer>);

impl custom::BufferInterface for BufferHandle {
    fn map_async(&self, _: wgpu::MapMode, _: Range<u64>, callback: custom::BufferMapCallback) {
        // A texture is read back as soon as the copy is submitted.
        callback(Ok(()));
    }

    fn get_mapped_range(
        &self,
        range: Range<u64>,
    ) -> Result<custom::DispatchBufferMappedRange, wgpu::MapRangeError> {
        let range = range.start as usize..range.end as usize;
        let bytes = self.0.bytes.borrow()[range.clone()].to_vec();
        Ok(custom::DispatchBufferMappedRange::custom(Mapped {
            buffer: self.0.clone(),
            start: range.start,
            bytes,
            array: OnceCell::new(),
        }))
    }

    fn unmap(&self) {
        let buffer = &self.0;
        if buffer.raw.is_none() {
            return;
        }
        let context = &buffer.context;
        let bytes = buffer.bytes.take();
        context.state.borrow_mut().buffer(context, buffer);
        context
            .gl
            .buffer_data_with_u8_array(buffer.target, &bytes, Gl::STATIC_DRAW);
    }

    fn destroy(&self) {}
}

/// A stretch of a mapped buffer, put back when dropped.
struct Mapped {
    buffer: Rc<Buffer>,
    start: usize,
    bytes: Vec<u8>,
    array: OnceCell<js_sys::Uint8Array>,
}

impl Drop for Mapped {
    fn drop(&mut self) {
        let mut bytes = self.buffer.bytes.borrow_mut();
        if let Some(place) = bytes.get_mut(self.start..self.start + self.bytes.len()) {
            place.copy_from_slice(&self.bytes);
        }
    }
}

impl custom::BufferMappedRangeInterface for Mapped {
    fn len(&self) -> usize {
        self.bytes.len()
    }

    unsafe fn read_slice(&self) -> &[u8] {
        &self.bytes
    }

    unsafe fn write_slice(&mut self) -> wgpu::WriteOnly<'_, [u8]> {
        wgpu::WriteOnly::from_mut(&mut self.bytes)
    }

    fn as_uint8array(&self) -> &js_sys::Uint8Array {
        self.array
            .get_or_init(|| js_sys::Uint8Array::from(self.bytes.as_slice()))
    }
}

/// A texture's level as something to draw into.
pub struct Framebuffer {
    pub raw: Option<WebGlFramebuffer>,
    pub id: u32,
}

pub struct Texture {
    context: Rc<Context>,
    pub raw: Option<WebGlTexture>,
    pub id: u32,
    pub size: (u32, u32),
    /// The first level it samples, and how many.
    pub levels: Cell<(u32, u32)>,
    count: u32,
    /// By level.
    framebuffers: Vec<OnceCell<Framebuffer>>,
}

impl Drop for Texture {
    fn drop(&mut self) {
        let gl = &self.context.gl;
        for framebuffer in self.framebuffers.iter().filter_map(OnceCell::get) {
            gl.delete_framebuffer(framebuffer.raw.as_ref());
        }
        gl.delete_texture(self.raw.as_ref());
    }
}

impl Texture {
    pub fn new(
        context: &Rc<Context>,
        format: wgpu::TextureFormat,
        (width, height): (u32, u32),
        count: u32,
    ) -> Self {
        let internal = match format {
            wgpu::TextureFormat::Rgba8UnormSrgb => Gl::SRGB8_ALPHA8,
            wgpu::TextureFormat::Rgba8Unorm => Gl::RGBA8,
            _ => {
                complain(&format!("no {format:?} textures"));
                Gl::RGBA8
            }
        };
        let gl = &context.gl;
        let texture = Self {
            context: context.clone(),
            raw: gl.create_texture(),
            id: context.id(),
            size: (width, height),
            levels: Cell::new((0, count)),
            count,
            framebuffers: (0..count).map(|_| OnceCell::new()).collect(),
        };
        context.state.borrow_mut().edit(gl, &texture);
        // Without a sampler these are what applies, and the filters a texture
        // starts out with leave one without mips incomplete.
        for name in [Gl::TEXTURE_MIN_FILTER, Gl::TEXTURE_MAG_FILTER] {
            gl.tex_parameteri(Gl::TEXTURE_2D, name, Gl::NEAREST as i32);
        }
        let [levels, width, height] = [count, width, height].map(|size| size as i32);
        gl.tex_storage_2d(Gl::TEXTURE_2D, levels, internal, width, height);
        texture
    }

    pub fn framebuffer(&self, state: &mut State, level: u32) -> &Framebuffer {
        self.framebuffers[level as usize].get_or_init(|| {
            let gl = &self.context.gl;
            let framebuffer = Framebuffer {
                raw: gl.create_framebuffer(),
                id: self.context.id(),
            };
            state.read_from(gl, &framebuffer);
            gl.framebuffer_texture_2d(
                Gl::READ_FRAMEBUFFER,
                Gl::COLOR_ATTACHMENT0,
                Gl::TEXTURE_2D,
                self.raw.as_ref(),
                level as i32,
            );
            framebuffer
        })
    }

    pub fn write(
        &self,
        origin: wgpu::Origin3d,
        level: u32,
        data: &[u8],
        layout: wgpu::TexelCopyBufferLayout,
        size: wgpu::Extent3d,
    ) {
        let gl = &self.context.gl;
        self.context.state.borrow_mut().edit(gl, self);
        let row = layout.bytes_per_row.unwrap_or(size.width * 4) / 4;
        gl.pixel_storei(Gl::UNPACK_ROW_LENGTH, row as i32);
        let [x, y, width, height] =
            [origin.x, origin.y, size.width, size.height].map(|place| place as i32);
        let written = gl.tex_sub_image_2d_with_i32_and_i32_and_u32_and_type_and_opt_u8_array(
            Gl::TEXTURE_2D,
            level as i32,
            x,
            y,
            width,
            height,
            Gl::RGBA,
            Gl::UNSIGNED_BYTE,
            data.get(layout.offset as usize..),
        );
        if let Err(error) = written {
            complain(&format!("a texture upload failed: {error:?}"));
        }
    }
}

pub struct TextureHandle(pub Rc<Texture>);

impl custom::TextureInterface for TextureHandle {
    fn create_view(&self, desc: &wgpu::TextureViewDescriptor<'_>) -> custom::DispatchTextureView {
        let first = desc.base_mip_level;
        let count = desc.mip_level_count.unwrap_or(self.0.count - first);
        custom::DispatchTextureView::custom(ViewHandle(View {
            texture: self.0.clone(),
            levels: (first, count),
        }))
    }

    fn destroy(&self) {}
}

#[derive(Clone)]
pub struct View {
    pub texture: Rc<Texture>,
    /// The first of its levels, and how many.
    pub levels: (u32, u32),
}

pub struct ViewHandle(pub View);

impl custom::TextureViewInterface for ViewHandle {}

pub struct Sampler {
    context: Rc<Context>,
    pub raw: Option<WebGlSampler>,
    pub id: u32,
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.context.gl.delete_sampler(self.raw.as_ref());
    }
}

impl Sampler {
    pub fn new(context: &Rc<Context>, desc: &wgpu::SamplerDescriptor<'_>) -> Self {
        let gl = &context.gl;
        let raw = gl.create_sampler();
        if let Some(sampler) = &raw {
            let set = |name, value: u32| gl.sampler_parameteri(sampler, name, value as i32);
            let wrap = |mode| match mode {
                wgpu::AddressMode::Repeat => Gl::REPEAT,
                wgpu::AddressMode::MirrorRepeat => Gl::MIRRORED_REPEAT,
                _ => Gl::CLAMP_TO_EDGE,
            };
            set(Gl::TEXTURE_WRAP_S, wrap(desc.address_mode_u));
            set(Gl::TEXTURE_WRAP_T, wrap(desc.address_mode_v));
            let linear = desc.min_filter == wgpu::FilterMode::Linear;
            let across = desc.mipmap_filter == wgpu::MipmapFilterMode::Linear;
            let min = match (linear, across) {
                (false, false) => Gl::NEAREST_MIPMAP_NEAREST,
                (false, true) => Gl::NEAREST_MIPMAP_LINEAR,
                (true, false) => Gl::LINEAR_MIPMAP_NEAREST,
                (true, true) => Gl::LINEAR_MIPMAP_LINEAR,
            };
            set(Gl::TEXTURE_MIN_FILTER, min);
            let mag = match desc.mag_filter {
                wgpu::FilterMode::Nearest => Gl::NEAREST,
                wgpu::FilterMode::Linear => Gl::LINEAR,
            };
            set(Gl::TEXTURE_MAG_FILTER, mag);
            let anisotropy = f32::from(desc.anisotropy_clamp).min(context.max_anisotropy);
            if anisotropy > 1.0 {
                gl.sampler_parameterf(sampler, TEXTURE_MAX_ANISOTROPY, anisotropy);
            }
        }
        Self {
            context: context.clone(),
            raw,
            id: context.id(),
        }
    }
}

pub struct SamplerHandle(pub Rc<Sampler>);

impl custom::SamplerInterface for SamplerHandle {}

/// Has a bit for each binding that takes a dynamic offset.
#[derive(Clone, Copy, Default)]
pub struct Layout(pub u32);

impl custom::BindGroupLayoutInterface for Layout {}

impl Layout {
    pub fn new(desc: &wgpu::BindGroupLayoutDescriptor<'_>) -> Self {
        let mut dynamic = 0;
        for entry in desc.entries {
            if let wgpu::BindingType::Buffer {
                has_dynamic_offset: true,
                ..
            } = entry.ty
            {
                dynamic |= 1 << entry.binding;
            }
        }
        Self(dynamic)
    }
}

pub struct BindGroup {
    pub textures: Vec<(u32, View)>,
    /// What every texture of the group is sampled through. The generator of
    /// the shaders sees to it that none has two.
    pub sampler: Option<Rc<Sampler>>,
    pub uniforms: Vec<Uniform>,
}

pub struct Uniform {
    pub binding: u32,
    pub buffer: Rc<Buffer>,
    pub offset: i32,
    pub size: i32,
    pub dynamic: bool,
}

impl BindGroup {
    pub fn new(desc: &wgpu::BindGroupDescriptor<'_>) -> Self {
        let mut group = Self {
            textures: Vec::new(),
            sampler: None,
            uniforms: Vec::new(),
        };
        let dynamic = *ours!(desc.layout, Layout, group);
        for entry in desc.entries {
            let binding = entry.binding;
            match &entry.resource {
                wgpu::BindingResource::TextureView(view) => {
                    let view = ours!(view, ViewHandle, group);
                    group.textures.push((binding, view.clone()));
                }
                wgpu::BindingResource::Sampler(sampler) => {
                    group.sampler = Some(ours!(sampler, SamplerHandle, group).clone());
                }
                wgpu::BindingResource::Buffer(bound) => {
                    let whole = bound.buffer.size() - bound.offset;
                    group.uniforms.push(Uniform {
                        binding,
                        buffer: ours!(bound.buffer, BufferHandle, group).clone(),
                        offset: bound.offset as i32,
                        size: bound.size.map_or(whole, u64::from) as i32,
                        dynamic: dynamic & (1 << binding) != 0,
                    });
                }
                _ => complain("a binding that is no texture, sampler or buffer"),
            }
        }
        group
    }
}

pub struct BindGroupHandle(pub Rc<BindGroup>);

impl custom::BindGroupInterface for BindGroupHandle {}

/// Where a binding is found: its texture unit, or the index of its uniform
/// buffer.
pub const fn slot(group: u32, binding: u32) -> usize {
    (group * GRID + binding) as usize
}

/// What a draw does with what is there already. Color, then alpha.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Blend {
    pub equations: [u32; 2],
    /// Of the source and of what is behind.
    pub factors: [u32; 4],
}

impl Blend {
    /// None for a draw that replaces it.
    fn new(state: wgpu::BlendState) -> Option<Self> {
        use wgpu::{BlendFactor as Factor, BlendOperation as Operation};

        let factor = |factor| match factor {
            Factor::Zero => Gl::ZERO,
            Factor::One => Gl::ONE,
            Factor::Src => Gl::SRC_COLOR,
            Factor::OneMinusSrc => Gl::ONE_MINUS_SRC_COLOR,
            Factor::SrcAlpha => Gl::SRC_ALPHA,
            Factor::OneMinusSrcAlpha => Gl::ONE_MINUS_SRC_ALPHA,
            Factor::Dst => Gl::DST_COLOR,
            Factor::OneMinusDst => Gl::ONE_MINUS_DST_COLOR,
            Factor::DstAlpha => Gl::DST_ALPHA,
            Factor::OneMinusDstAlpha => Gl::ONE_MINUS_DST_ALPHA,
            other => {
                complain(&format!("no {other:?} blend factor"));
                Gl::ONE
            }
        };
        let equation = |operation| match operation {
            Operation::Add => Gl::FUNC_ADD,
            Operation::Subtract => Gl::FUNC_SUBTRACT,
            Operation::ReverseSubtract => Gl::FUNC_REVERSE_SUBTRACT,
            Operation::Min => Gl::MIN,
            Operation::Max => Gl::MAX,
        };
        let wgpu::BlendState { color, alpha } = state;
        (state != wgpu::BlendState::REPLACE).then(|| Self {
            equations: [color, alpha].map(|part| equation(part.operation)),
            factors: [
                color.src_factor,
                color.dst_factor,
                alpha.src_factor,
                alpha.dst_factor,
            ]
            .map(factor),
        })
    }
}

/// One value a vertex shader reads: 32-bit floats, or unsigned integers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Attribute {
    pub location: u32,
    /// The vertex buffer it is in.
    pub slot: usize,
    pub components: i32,
    pub integer: bool,
    pub stride: i32,
    pub offset: i32,
}

pub struct Pipeline {
    pub program: Rc<Program>,
    pub blend: Option<Blend>,
    pub writes: u8,
    /// Empty where the shader makes its own vertices.
    pub attributes: Rc<[Attribute]>,
}

impl Pipeline {
    pub fn new(context: &Context, desc: &wgpu::RenderPipelineDescriptor<'_>) -> Option<Self> {
        let fragment = desc.fragment.as_ref()?;
        let target = fragment.targets.first()?.as_ref()?;
        if desc.depth_stencil.is_some() || desc.primitive != wgpu::PrimitiveState::default() {
            complain("a pipeline with a depth or stencil test, or of other than triangles");
        }
        let entry = |module: &wgpu::ShaderModule, name| {
            module.as_custom::<super::shader::Module>()?.entry(name)
        };
        let vertex = entry(desc.vertex.module, desc.vertex.entry_point)?;
        let fragment = entry(fragment.module, fragment.entry_point)?;
        let mut attributes = Vec::new();
        for (slot, layout) in desc.vertex.buffers.iter().enumerate() {
            let Some(layout) = layout else { continue };
            for attribute in layout.attributes {
                let (components, integer) = match attribute.format {
                    wgpu::VertexFormat::Float32x2 => (2, false),
                    wgpu::VertexFormat::Uint32 => (1, true),
                    other => {
                        complain(&format!("no {other:?} attributes"));
                        continue;
                    }
                };
                attributes.push(Attribute {
                    location: attribute.shader_location,
                    slot,
                    components,
                    integer,
                    stride: layout.array_stride as i32,
                    offset: attribute.offset as i32,
                });
            }
        }
        Some(Self {
            program: context.program(vertex, fragment),
            blend: target.blend.and_then(Blend::new),
            writes: target.write_mask.bits() as u8,
            attributes: attributes.into(),
        })
    }
}

/// None when its shaders are not among the translated ones.
pub struct PipelineHandle(pub Option<Rc<Pipeline>>);

impl custom::RenderPipelineInterface for PipelineHandle {
    fn get_bind_group_layout(&self, _: u32) -> custom::DispatchBindGroupLayout {
        custom::DispatchBindGroupLayout::custom(Layout::default())
    }
}

/// Stands for what no device here makes, or needs to know.
pub struct Nothing;

impl custom::PipelineLayoutInterface for Nothing {}

impl custom::QuerySetInterface for Nothing {
    fn destroy(&self) {}
}

impl custom::ComputePipelineInterface for Nothing {
    fn get_bind_group_layout(&self, _: u32) -> custom::DispatchBindGroupLayout {
        custom::DispatchBindGroupLayout::custom(Layout::default())
    }
}

impl custom::PipelineCacheInterface for Nothing {
    fn get_data(&self) -> Option<Vec<u8>> {
        None
    }
}

impl custom::ExternalTextureInterface for Nothing {
    fn destroy(&self) {}
}

impl custom::BlasInterface for Nothing {
    fn prepare_compact_async(&self, _: custom::BlasCompactCallback) {}

    fn ready_for_compaction(&self) -> bool {
        false
    }
}

impl custom::TlasInterface for Nothing {}

impl custom::RenderBundleInterface for Nothing {}

opaque!(
    BufferHandle,
    Mapped,
    TextureHandle,
    ViewHandle,
    SamplerHandle,
    Layout,
    BindGroupHandle,
    PipelineHandle,
    Nothing,
);
