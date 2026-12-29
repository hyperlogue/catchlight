//! One render pass, told only what changes from draw to draw.

use super::pipelines::{Masking, Paint, Shape};
use super::plan::{Mask, MaskShape};
use super::table::{PAGE, PAGE_BYTES};
use super::targets::{Behind, Canvas, CompositeTexture, MaskTarget};
use super::{RenderStats, ScreenBounds, ScreenRect, WgpuRenderer};
use std::ops::Range;

/// What the third bind group holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Read {
    Mask(usize),
    Behind,
    Both(usize),
}

/// Where a mask is written.
#[derive(Clone, Copy)]
pub(super) enum MaskInto {
    /// This value in the stencil.
    Stencil(u32),
    /// This channel of a texture.
    Channel(usize),
}

pub(super) struct Pass<'a> {
    raw: wgpu::RenderPass<'a>,
    renderer: &'a WgpuRenderer,
    stats: &'a mut RenderStats,
    viewport: ScreenRect,
    pipeline: Option<(Shape, Paint)>,
    page: Option<usize>,
    /// None after a texture that is no part's.
    texture: Option<u32>,
    read: Option<Read>,
    reference: u32,
    scissor: Option<ScreenRect>,
    /// Of the parts to draw as the pass is set up now. Meshes that follow each
    /// other in the index buffer draw together.
    indices: Range<u32>,
}

impl WgpuRenderer {
    /// Opens a pass on `canvas`, over what is there already.
    pub(super) fn begin_pass<'a>(
        &'a self,
        encoder: &'a mut wgpu::CommandEncoder,
        stats: &'a mut RenderStats,
        canvas: &mut Canvas,
    ) -> Pass<'a> {
        let load = std::mem::replace(&mut canvas.load, wgpu::LoadOp::Load);
        let stencil = self.shared.has_stencil().then_some(&canvas.mask.view);
        let color = (canvas.label, &canvas.view, load);
        self.open(encoder, stats, canvas, color, stencil)
    }

    /// Opens a pass on the masks `canvas` is clipped by, with each channel
    /// full or empty.
    pub(super) fn begin_mask_pass<'a>(
        &'a self,
        encoder: &'a mut wgpu::CommandEncoder,
        stats: &'a mut RenderStats,
        canvas: &Canvas,
        full: [bool; 4],
    ) -> Pass<'a> {
        let [r, g, b, a] = full.map(|full| f64::from(u8::from(full)));
        let load = wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a });
        self.open(
            encoder,
            stats,
            canvas,
            ("Masks", &canvas.mask.view, load),
            None,
        )
    }

    fn open<'a>(
        &'a self,
        encoder: &'a mut wgpu::CommandEncoder,
        stats: &'a mut RenderStats,
        canvas: &Canvas,
        (label, view, load): (&str, &wgpu::TextureView, wgpu::LoadOp<wgpu::Color>),
        stencil: Option<&wgpu::TextureView>,
    ) -> Pass<'a> {
        let mut raw = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            // Nothing reads the stencil across passes.
            depth_stencil_attachment: stencil.map(|view| wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: None,
                stencil_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0),
                    store: wgpu::StoreOp::Discard,
                }),
            }),
            ..Default::default()
        });
        let v = canvas.viewport;
        if canvas.partial {
            let [x, y, width, height] = [v.x, v.y, v.width, v.height].map(|v| v as f32);
            raw.set_viewport(x, y, width, height, 0.0, 1.0);
            raw.set_scissor_rect(v.x, v.y, v.width, v.height);
        }
        raw.set_vertex_buffer(0, self.geometry.vertices.slice(..));
        raw.set_vertex_buffer(1, self.deforms.slice(self.plan.deform_set));
        raw.set_index_buffer(self.geometry.indices.slice(..), wgpu::IndexFormat::Uint32);
        stats.render_passes += 1;
        Pass {
            raw,
            renderer: self,
            stats,
            viewport: v,
            pipeline: None,
            page: None,
            texture: None,
            read: None,
            reference: 0,
            scissor: None,
            indices: 0..0,
        }
    }
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        self.flush();
    }
}

impl Pass<'_> {
    fn flush(&mut self) {
        if !self.indices.is_empty() {
            self.raw.draw_indexed(self.indices.clone(), 0, 0..1);
            self.stats.total_draw_calls += 1;
        }
        self.indices.start = self.indices.end;
    }

    fn set_up(&mut self, shape: Shape, paint: Paint, record: u32) {
        let renderer = self.renderer;
        if self.pipeline != Some((shape, paint)) {
            self.flush();
            self.pipeline = Some((shape, paint));
            self.raw.set_pipeline(renderer.shared.get(shape, paint));
            self.stats.pipeline_swaps += 1;
        }
        let page = renderer.plan.first_page + record as usize / PAGE;
        if self.page != Some(page) {
            self.flush();
            self.page = Some(page);
            let offset = (page as u64 * PAGE_BYTES) as u32;
            self.raw
                .set_bind_group(0, &renderer.tables.bind_group, &[offset]);
        }
    }

    /// Draws a part whose mesh and texture are resident.
    pub(super) fn part(&mut self, slot: u32, texture: u32, paint: Paint) {
        let renderer = self.renderer;
        let (Some(mesh), Some(bind_group)) =
            (renderer.geometry.mesh(slot), renderer.texture(texture))
        else {
            return;
        };
        self.set_up(Shape::Part, paint, slot);
        if self.texture != Some(texture) {
            self.flush();
            self.texture = Some(texture);
            self.raw.set_bind_group(1, bind_group, &[]);
            self.stats.texture_binds += 1;
        }
        if self.indices.end != mesh.indices.start {
            self.flush();
            self.indices.start = mesh.indices.start;
        }
        self.indices.end = mesh.indices.end;
    }

    /// Fills the viewport from a texture, as `record` says.
    pub(super) fn blit(&mut self, texture: &CompositeTexture, record: u32, paint: Paint) {
        self.flush();
        self.set_up(Shape::Blit, paint, record);
        self.texture = None;
        self.raw.set_bind_group(1, &texture.bind_group, &[]);
        self.stats.texture_binds += 1;
        let first = 3 * (record % PAGE as u32);
        self.raw.draw(first..first + 3, 0..1);
        self.stats.total_draw_calls += 1;
    }

    /// Writes what `mask` lets through within `area`.
    pub(super) fn mask(
        &mut self,
        mask: &Mask,
        area: ScreenBounds,
        into: MaskInto,
        coverage: &[Option<CompositeTexture>],
    ) {
        let plan = &self.renderer.plan;
        self.scissor(area.rect());
        for source in plan.sources(mask) {
            if !source.bounds.overlaps(area) {
                continue;
            }
            let paint = match into {
                MaskInto::Stencil(value) => {
                    // Content of an inverted mask is drawn where the value is
                    // not, which spares filling the stencil first.
                    let marks = source.dodges == mask.inverted;
                    self.reference(if marks { value } else { 0 });
                    Paint::Stencil
                }
                MaskInto::Channel(channel) => Paint::Channel(channel as u8, !source.dodges),
            };
            match source.shape {
                MaskShape::Part { slot, texture } => self.part(slot, texture, paint),
                MaskShape::Composite(index) => {
                    let index = index as usize;
                    if let Some(texture) = &coverage[index] {
                        self.blit(texture, plan.coverage[index].record, paint);
                    }
                }
            }
        }
    }

    /// Confines what follows to `rect`, or to the viewport.
    pub(super) fn scissor(&mut self, rect: Option<ScreenRect>) {
        if self.scissor != rect {
            self.flush();
            self.scissor = rect;
            let v = self.viewport;
            let r = rect.unwrap_or(ScreenRect { x: 0, y: 0, ..v });
            self.raw
                .set_scissor_rect(v.x + r.x, v.y + r.y, r.width, r.height);
        }
    }

    /// What marking the stencil writes, and what clipped draws compare with.
    pub(super) fn reference(&mut self, value: u32) {
        if self.reference != value {
            self.flush();
            self.reference = value;
            self.raw.set_stencil_reference(value);
        }
    }

    /// Binds what a draw reads beside its own texture.
    pub(super) fn reads(
        &mut self,
        mask: &MaskTarget,
        channel: Option<usize>,
        behind: Option<&Behind>,
    ) {
        let read = match (channel, behind) {
            (None, None) => return,
            (Some(channel), None) => Read::Mask(channel),
            (None, Some(_)) => Read::Behind,
            (Some(channel), Some(_)) => Read::Both(channel),
        };
        if self.read == Some(read) {
            return;
        }
        self.flush();
        self.read = Some(read);
        match (&self.renderer.shared.masking, channel, behind) {
            (Masking::Sampled(layouts), Some(channel), Some(behind)) => {
                let device = &self.renderer.device;
                let both = layouts.bind(device, &mask.view, channel, Some(&behind.view));
                self.raw.set_bind_group(2, &both, &[]);
            }
            (_, _, Some(behind)) => self.raw.set_bind_group(2, &behind.bind_group, &[]),
            (_, channel, None) => {
                if let (Some(channels), Some(channel)) = (&mask.channels, channel) {
                    self.raw.set_bind_group(2, &channels[channel], &[]);
                }
            }
        }
    }
}
