//! Passes and copies, recorded for a submit and then run.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use web_sys::WebGl2RenderingContext as Gl;
use wgpu::custom::{self, DispatchBuffer, DispatchQuerySet, DispatchTexture};

use super::context::Context;
use super::resources::{
    BindGroup, BindGroupHandle, Buffer, BufferHandle, Nothing, Pipeline, PipelineHandle, Texture,
    TextureHandle, View, ViewHandle, slot,
};
use super::{complain, opaque, ours};

pub enum Command {
    /// Starts a pass, over what is there unless it is cleared.
    Pass(View, Option<wgpu::Color>),
    Viewport([i32; 4]),
    Scissor([i32; 4]),
    Pipeline(Rc<Pipeline>),
    /// With its number and the offset of its dynamic buffer.
    Group(Rc<BindGroup>, u32, i32),
    Vertices(usize, Rc<Buffer>, i32),
    Indices(Rc<Buffer>, Index),
    Draw(Range<u32>),
    DrawIndexed(Range<u32>),
    Copy {
        source: Place,
        dest: Place,
        size: [i32; 2],
    },
    /// Into a buffer's memory, whose rows are this many bytes long.
    Read {
        source: Place,
        size: [i32; 2],
        buffer: Rc<Buffer>,
        offset: usize,
        stride: usize,
    },
}

/// A corner of an area of a texture's level.
pub struct Place {
    texture: Rc<Texture>,
    level: u32,
    x: i32,
    y: i32,
}

/// How indices are stored, and where they start.
#[derive(Clone, Copy)]
pub struct Index {
    kind: u32,
    size: u32,
    offset: u32,
}

pub type Commands = Vec<Command>;

impl Context {
    pub fn run(&self, commands: &[Command]) {
        let gl = &self.gl;
        let state = &mut *self.state.borrow_mut();
        let mut pipeline: Option<&Pipeline> = None;
        let mut vertices = [None, None];
        let mut index = Index {
            kind: Gl::UNSIGNED_INT,
            size: 4,
            offset: 0,
        };
        for command in commands {
            match command {
                Command::Pass(view, clear) => {
                    let level = view.levels.0;
                    let (width, height) = view.texture.size;
                    let size = ((width >> level).max(1), (height >> level).max(1));
                    let framebuffer = view.texture.framebuffer(state, level);
                    state.draw_into(gl, Some(framebuffer), size);
                    if let Some(color) = clear {
                        state.clear(gl, *color);
                    }
                }
                Command::Viewport(rect) => state.viewport(gl, *rect),
                Command::Scissor(rect) => state.scissor(gl, *rect),
                Command::Pipeline(next) => {
                    pipeline = Some(next);
                    state.program(gl, &next.program);
                    state.blend(gl, next.blend);
                    state.writes(gl, next.writes);
                }
                Command::Group(group, number, offset) => {
                    for (binding, view) in &group.textures {
                        let unit = slot(*number, *binding);
                        state.texture(gl, unit, &view.texture, view.levels);
                        state.sampler(gl, unit, group.sampler.as_deref());
                    }
                    for uniform in &group.uniforms {
                        let index = slot(*number, uniform.binding);
                        let offset = uniform.offset + if uniform.dynamic { *offset } else { 0 };
                        state.uniforms(gl, index, &uniform.buffer, offset, uniform.size);
                    }
                }
                Command::Vertices(slot, buffer, offset) => {
                    vertices[*slot] = Some((buffer.clone(), *offset));
                }
                Command::Indices(buffer, next) => {
                    state.buffer(self, buffer);
                    index = *next;
                }
                Command::Draw(range) => {
                    let Some(pipeline) = pipeline else { continue };
                    state.vertices(self, &pipeline.attributes, &vertices);
                    let [first, count] = [range.start, range.len() as u32].map(|n| n as i32);
                    gl.draw_arrays(Gl::TRIANGLES, first, count);
                }
                Command::DrawIndexed(range) => {
                    let Some(pipeline) = pipeline else { continue };
                    state.vertices(self, &pipeline.attributes, &vertices);
                    let first = index.offset + range.start * index.size;
                    let count = range.len() as i32;
                    gl.draw_elements_with_i32(Gl::TRIANGLES, count, index.kind, first as i32);
                }
                Command::Copy {
                    source,
                    dest,
                    size: [width, height],
                } => {
                    let framebuffer = source.texture.framebuffer(state, source.level);
                    state.read_from(gl, framebuffer);
                    state.edit(gl, &dest.texture);
                    gl.copy_tex_sub_image_2d(
                        Gl::TEXTURE_2D,
                        dest.level as i32,
                        dest.x,
                        dest.y,
                        source.x,
                        source.y,
                        *width,
                        *height,
                    );
                }
                Command::Read {
                    source,
                    size: [width, height],
                    buffer,
                    offset,
                    stride,
                } => {
                    let framebuffer = source.texture.framebuffer(state, source.level);
                    state.read_from(gl, framebuffer);
                    gl.pixel_storei(Gl::PACK_ROW_LENGTH, (stride / 4) as i32);
                    let mut bytes = buffer.bytes.borrow_mut();
                    let read = gl.read_pixels_with_opt_u8_array(
                        source.x,
                        source.y,
                        *width,
                        *height,
                        Gl::RGBA,
                        Gl::UNSIGNED_BYTE,
                        bytes.get_mut(*offset..),
                    );
                    if let Err(error) = read {
                        complain(&format!("reading a texture back failed: {error:?}"));
                    }
                }
            }
        }
    }
}

/// Its passes write to the list it holds.
pub struct Encoder(pub Rc<RefCell<Commands>>);

impl Encoder {
    fn push(&self, command: Command) {
        self.0.borrow_mut().push(command);
    }
}

fn place(at: &wgpu::TexelCopyTextureInfo<'_>) -> Option<Place> {
    Some(Place {
        texture: at.texture.as_custom::<TextureHandle>()?.0.clone(),
        level: at.mip_level,
        x: at.origin.x as i32,
        y: at.origin.y as i32,
    })
}

impl custom::CommandEncoderInterface for Encoder {
    fn copy_texture_to_buffer(
        &self,
        source: wgpu::TexelCopyTextureInfo<'_>,
        destination: wgpu::TexelCopyBufferInfo<'_>,
        copy_size: wgpu::Extent3d,
    ) {
        let Some(source) = place(&source) else { return };
        let layout = destination.layout;
        let buffer = ours!(destination.buffer, BufferHandle).clone();
        self.push(Command::Read {
            source,
            size: [copy_size.width as i32, copy_size.height as i32],
            buffer,
            offset: layout.offset as usize,
            stride: layout.bytes_per_row.unwrap_or(copy_size.width * 4) as usize,
        });
    }

    fn copy_texture_to_texture(
        &self,
        source: wgpu::TexelCopyTextureInfo<'_>,
        destination: wgpu::TexelCopyTextureInfo<'_>,
        copy_size: wgpu::Extent3d,
    ) {
        if let (Some(source), Some(dest)) = (place(&source), place(&destination)) {
            self.push(Command::Copy {
                source,
                dest,
                size: [copy_size.width as i32, copy_size.height as i32],
            });
        }
    }

    fn begin_render_pass(
        &self,
        desc: &wgpu::RenderPassDescriptor<'_>,
    ) -> custom::DispatchRenderPass {
        let pass = custom::DispatchRenderPass::custom(Pass(self.0.clone()));
        if desc.depth_stencil_attachment.is_some() {
            complain("a pass with a depth or stencil attachment");
        }
        let Some(Some(target)) = desc.color_attachments.first() else {
            return pass;
        };
        let view = ours!(target.view, ViewHandle, pass).clone();
        let clear = match target.ops.load {
            wgpu::LoadOp::Clear(color) => Some(color),
            _ => None,
        };
        self.push(Command::Pass(view, clear));
        pass
    }

    fn finish(&mut self) -> custom::DispatchCommandBuffer {
        custom::DispatchCommandBuffer::custom(Recorded(self.0.take().into()))
    }

    // What follows is never called.

    fn begin_compute_pass(
        &self,
        _: &wgpu::ComputePassDescriptor<'_>,
    ) -> custom::DispatchComputePass {
        custom::DispatchComputePass::custom(ComputePass)
    }

    fn copy_buffer_to_buffer(
        &self,
        _: &DispatchBuffer,
        _: u64,
        _: &DispatchBuffer,
        _: u64,
        _: Option<u64>,
    ) {
    }

    fn copy_buffer_to_texture(
        &self,
        _: wgpu::TexelCopyBufferInfo<'_>,
        _: wgpu::TexelCopyTextureInfo<'_>,
        _: wgpu::Extent3d,
    ) {
    }

    fn clear_texture(&self, _: &DispatchTexture, _: &wgpu::ImageSubresourceRange) {}

    fn clear_buffer(&self, _: &DispatchBuffer, _: u64, _: Option<u64>) {}

    fn insert_debug_marker(&self, _: &str) {}

    fn push_debug_group(&self, _: &str) {}

    fn pop_debug_group(&self) {}

    fn write_timestamp(&self, _: &DispatchQuerySet, _: u32) {}

    fn resolve_query_set(&self, _: &DispatchQuerySet, _: u32, _: u32, _: &DispatchBuffer, _: u64) {}

    fn mark_acceleration_structures_built<'a>(
        &self,
        _: &mut dyn Iterator<Item = &'a wgpu::Blas>,
        _: &mut dyn Iterator<Item = &'a wgpu::Tlas>,
    ) {
    }

    fn build_acceleration_structures<'a>(
        &self,
        _: &mut dyn Iterator<Item = &'a wgpu::BlasBuildEntry<'a>>,
        _: &mut dyn Iterator<Item = &'a wgpu::Tlas>,
    ) {
    }

    fn transition_resources<'a>(
        &mut self,
        _: &mut dyn Iterator<Item = wgpu::wgt::BufferTransition<&'a DispatchBuffer>>,
        _: &mut dyn Iterator<Item = wgpu::wgt::TextureTransition<&'a DispatchTexture>>,
    ) {
    }
}

pub struct Recorded(pub RefCell<Commands>);

impl custom::CommandBufferInterface for Recorded {}

pub struct Pass(Rc<RefCell<Commands>>);

impl Pass {
    fn push(&self, command: Command) {
        self.0.borrow_mut().push(command);
    }
}

impl Drop for Pass {
    fn drop(&mut self) {}
}

impl custom::RenderPassInterface for Pass {
    fn set_pipeline(&mut self, pipeline: &custom::DispatchRenderPipeline) {
        if let Some(pipeline) = ours!(pipeline, PipelineHandle) {
            self.push(Command::Pipeline(pipeline.clone()));
        }
    }

    fn set_bind_group(
        &mut self,
        index: u32,
        group: Option<&custom::DispatchBindGroup>,
        offsets: &[u32],
    ) {
        if let Some(group) = group {
            let group = ours!(group, BindGroupHandle).clone();
            let offset = offsets.first().copied().unwrap_or(0) as i32;
            self.push(Command::Group(group, index, offset));
        }
    }

    fn set_index_buffer(
        &mut self,
        buffer: &DispatchBuffer,
        format: wgpu::IndexFormat,
        offset: u64,
        _: Option<wgpu::BufferSize>,
    ) {
        let (kind, size) = match format {
            wgpu::IndexFormat::Uint16 => (Gl::UNSIGNED_SHORT, 2),
            wgpu::IndexFormat::Uint32 => (Gl::UNSIGNED_INT, 4),
        };
        let buffer = ours!(buffer, BufferHandle).clone();
        let offset = offset as u32;
        self.push(Command::Indices(buffer, Index { kind, size, offset }));
    }

    fn set_vertex_buffer(
        &mut self,
        slot: u32,
        buffer: Option<&DispatchBuffer>,
        offset: u64,
        _: Option<wgpu::BufferSize>,
    ) {
        if let Some(buffer) = buffer {
            let buffer = ours!(buffer, BufferHandle).clone();
            self.push(Command::Vertices(slot as usize, buffer, offset as i32));
        }
    }

    fn set_scissor_rect(&mut self, x: u32, y: u32, width: u32, height: u32) {
        self.push(Command::Scissor([x, y, width, height].map(|v| v as i32)));
    }

    fn set_viewport(&mut self, x: f32, y: f32, width: f32, height: f32, _: f32, _: f32) {
        self.push(Command::Viewport([x, y, width, height].map(|v| v as i32)));
    }

    fn draw(&mut self, vertices: Range<u32>, _: Range<u32>) {
        self.push(Command::Draw(vertices));
    }

    fn draw_indexed(&mut self, indices: Range<u32>, _: i32, _: Range<u32>) {
        self.push(Command::DrawIndexed(indices));
    }

    // What follows is never called.

    fn set_immediates(&mut self, _: u32, _: &[u8]) {}

    fn set_blend_constant(&mut self, _: wgpu::Color) {}

    fn set_stencil_reference(&mut self, _: u32) {}

    fn draw_mesh_tasks(&mut self, _: u32, _: u32, _: u32) {}

    fn draw_indirect(&mut self, _: &DispatchBuffer, _: u64) {}

    fn draw_indexed_indirect(&mut self, _: &DispatchBuffer, _: u64) {}

    fn draw_mesh_tasks_indirect(&mut self, _: &DispatchBuffer, _: u64) {}

    fn multi_draw_indirect(&mut self, _: &DispatchBuffer, _: u64, _: u32) {}

    fn multi_draw_indexed_indirect(&mut self, _: &DispatchBuffer, _: u64, _: u32) {}

    fn multi_draw_indirect_count(
        &mut self,
        _: &DispatchBuffer,
        _: u64,
        _: &DispatchBuffer,
        _: u64,
        _: u32,
    ) {
    }

    fn multi_draw_mesh_tasks_indirect(&mut self, _: &DispatchBuffer, _: u64, _: u32) {}

    fn multi_draw_indexed_indirect_count(
        &mut self,
        _: &DispatchBuffer,
        _: u64,
        _: &DispatchBuffer,
        _: u64,
        _: u32,
    ) {
    }

    fn multi_draw_mesh_tasks_indirect_count(
        &mut self,
        _: &DispatchBuffer,
        _: u64,
        _: &DispatchBuffer,
        _: u64,
        _: u32,
    ) {
    }

    fn insert_debug_marker(&mut self, _: &str) {}

    fn push_debug_group(&mut self, _: &str) {}

    fn pop_debug_group(&mut self) {}

    fn write_timestamp(&mut self, _: &DispatchQuerySet, _: u32) {}

    fn begin_occlusion_query(&mut self, _: u32) {}

    fn end_occlusion_query(&mut self) {}

    fn begin_pipeline_statistics_query(&mut self, _: &DispatchQuerySet, _: u32) {}

    fn end_pipeline_statistics_query(&mut self) {}

    fn execute_bundles(&mut self, _: &mut dyn Iterator<Item = &custom::DispatchRenderBundle>) {}
}

/// WebGL2 has no compute shaders.
struct ComputePass;

impl Drop for ComputePass {
    fn drop(&mut self) {}
}

impl custom::ComputePassInterface for ComputePass {
    fn set_pipeline(&mut self, _: &custom::DispatchComputePipeline) {}

    fn set_bind_group(&mut self, _: u32, _: Option<&custom::DispatchBindGroup>, _: &[u32]) {}

    fn set_immediates(&mut self, _: u32, _: &[u8]) {}

    fn insert_debug_marker(&mut self, _: &str) {}

    fn push_debug_group(&mut self, _: &str) {}

    fn pop_debug_group(&mut self) {}

    fn write_timestamp(&mut self, _: &DispatchQuerySet, _: u32) {}

    fn begin_pipeline_statistics_query(&mut self, _: &DispatchQuerySet, _: u32) {}

    fn end_pipeline_statistics_query(&mut self) {}

    fn dispatch_workgroups(&mut self, _: u32, _: u32, _: u32) {}

    fn dispatch_workgroups_indirect(&mut self, _: &DispatchBuffer, _: u64) {}

    fn transition_resources<'a>(
        &mut self,
        _: &mut dyn Iterator<Item = wgpu::wgt::BufferTransition<&'a DispatchBuffer>>,
        _: &mut dyn Iterator<Item = wgpu::wgt::TextureTransition<&'a custom::DispatchTextureView>>,
    ) {
    }
}

/// Replays nothing: no render bundle is ever made.
impl custom::RenderBundleEncoderInterface for Nothing {
    fn set_pipeline(&mut self, _: &custom::DispatchRenderPipeline) {}

    fn set_bind_group(&mut self, _: u32, _: Option<&custom::DispatchBindGroup>, _: &[u32]) {}

    fn set_index_buffer(
        &mut self,
        _: &DispatchBuffer,
        _: wgpu::IndexFormat,
        _: u64,
        _: Option<wgpu::BufferSize>,
    ) {
    }

    fn set_vertex_buffer(
        &mut self,
        _: u32,
        _: Option<&DispatchBuffer>,
        _: u64,
        _: Option<wgpu::BufferSize>,
    ) {
    }

    fn set_immediates(&mut self, _: u32, _: &[u8]) {}

    fn draw(&mut self, _: Range<u32>, _: Range<u32>) {}

    fn draw_indexed(&mut self, _: Range<u32>, _: i32, _: Range<u32>) {}

    fn draw_indirect(&mut self, _: &DispatchBuffer, _: u64) {}

    fn draw_indexed_indirect(&mut self, _: &DispatchBuffer, _: u64) {}

    fn finish(self, _: &wgpu::RenderBundleDescriptor<'_>) -> custom::DispatchRenderBundle {
        custom::DispatchRenderBundle::custom(self)
    }

    fn finish_boxed(
        self: Box<Self>,
        desc: &wgpu::RenderBundleDescriptor<'_>,
    ) -> custom::DispatchRenderBundle {
        custom::RenderBundleEncoderInterface::finish(*self, desc)
    }
}

opaque!(Encoder, Recorded, Pass, ComputePass);
