//! Records the passes that draw a plan.

use super::blend::reads_behind;
use super::pass::MaskInto;
use super::pipelines::{Clip, Paint, Pipelines};
use super::plan::{Content, Item, MaskShape};
use super::targets::{Canvas, CompositeTexture, FrameTargets};
use super::{RenderStats, ScreenBounds, ScreenRect, WgpuRenderer};
use catchlight_core::BlendMode;
use smallvec::SmallVec;
use std::ops::Range;

/// As many items as one pass can draw.
struct Batch {
    len: usize,
    /// The masks it needs and the area each clips: one after the other in the
    /// stencil, or side by side in a texture's channels.
    masks: SmallVec<[(u32, ScreenBounds); 8]>,
    /// What its blends read from below.
    reads: ScreenBounds,
}

impl Batch {
    fn first_of(items: &[Item], pipelines: &Pipelines) -> Self {
        let mut batch = Self {
            len: 0,
            masks: SmallVec::new(),
            reads: ScreenBounds::Empty,
        };
        let mut composites = 0;
        for item in items {
            // One composite at a time keeps the textures they are drawn into
            // to as many as they nest.
            composites += u32::from(matches!(item.content, Content::Composite { .. }));
            if item.layer != items[0].layer || composites > 1 {
                break;
            }
            if let Some(mask) = item.mask {
                let live = if pipelines.has_stencil() {
                    batch.masks.last_mut().filter(|(last, _)| *last == mask)
                } else {
                    batch.masks.iter_mut().find(|(held, _)| *held == mask)
                };
                if let Some((_, area)) = live {
                    *area = area.union(item.bounds);
                } else if batch.masks.len() == pipelines.masks_per_pass() {
                    break;
                } else {
                    batch.masks.push((mask, item.bounds));
                }
            }
            if reads_behind(item.blend) {
                batch.reads = batch.reads.union(item.bounds);
            }
            batch.len += 1;
        }
        batch
    }
}

pub(super) struct Painter<'a> {
    renderer: &'a WgpuRenderer,
    encoder: &'a mut wgpu::CommandEncoder,
    targets: &'a mut FrameTargets,
    stats: &'a mut RenderStats,
    /// By [`Plan::coverage`](super::plan::Plan::coverage), once needed.
    coverage: Vec<Option<CompositeTexture>>,
}

impl<'a> Painter<'a> {
    pub(super) const fn new(
        renderer: &'a WgpuRenderer,
        encoder: &'a mut wgpu::CommandEncoder,
        targets: &'a mut FrameTargets,
        stats: &'a mut RenderStats,
    ) -> Self {
        Self {
            renderer,
            encoder,
            targets,
            stats,
            coverage: Vec::new(),
        }
    }

    /// Draws the plan's list.
    pub(super) fn paint_list(mut self, canvas: &mut Canvas) {
        let plan = &self.renderer.plan;
        self.coverage.resize(plan.coverage.len(), None);
        self.paint(canvas, &plan.root);
        for texture in self.coverage.into_iter().flatten() {
            self.targets.release(texture);
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, items: &Range<u32>) {
        let mut items = self.renderer.plan.items(items);
        while !items.is_empty() {
            let batch = Batch::first_of(items, &self.renderer.shared);
            let (now, later) = items.split_at(batch.len);
            self.paint_batch(canvas, now, &batch);
            items = later;
        }
    }

    fn paint_batch(&mut self, canvas: &mut Canvas, items: &[Item], batch: &Batch) {
        let renderer = self.renderer;
        let plan = &renderer.plan;
        let stencil = renderer.shared.has_stencil();

        // Everything the pass reads comes before it. Composites come first:
        // drawing one takes the same mask and copy.
        let mut slot = None;
        for item in items {
            if let Content::Composite { items, .. } = &item.content {
                slot = Some(self.composite(items));
            }
        }
        for &(mask, _) in &batch.masks {
            for source in plan.sources(&plan.masks[mask as usize]) {
                if let MaskShape::Composite(index) = source.shape {
                    self.cover(index as usize);
                }
            }
        }
        if batch.reads != ScreenBounds::Empty {
            self.copy_behind(canvas, batch.reads);
        }
        if !stencil && !batch.masks.is_empty() {
            let inverted = |&(mask, _): &(u32, ScreenBounds)| plan.masks[mask as usize].inverted;
            let full =
                std::array::from_fn(|channel| batch.masks.get(channel).is_some_and(inverted));
            let mut pass = renderer.begin_mask_pass(self.encoder, self.stats, canvas, full);
            for (channel, &(mask, area)) in batch.masks.iter().enumerate() {
                let into = MaskInto::Channel(channel);
                pass.mask(&plan.masks[mask as usize], area, into, &self.coverage);
            }
        }

        let mut pass = renderer.begin_pass(self.encoder, self.stats, canvas);
        let mut marked = 0;
        for item in items {
            let mut clip = Clip::Open;
            let mut channel = None;
            let mut scissor = None;
            if let Some(id) = item.mask {
                let mask = &plan.masks[id as usize];
                clip = renderer.shared.clip(mask.inverted);
                if stencil {
                    if marked == 0 || batch.masks[marked - 1].0 != id {
                        marked += 1;
                        let area = batch.masks[marked - 1].1;
                        let into = MaskInto::Stencil(marked as u32);
                        pass.mask(mask, area, into, &self.coverage);
                    }
                    pass.reference(marked as u32);
                    scissor = batch.masks[marked - 1].1.rect();
                } else {
                    channel = batch.masks.iter().position(|(held, _)| *held == id);
                }
            }
            let behind = self.targets.copied().filter(|_| reads_behind(item.blend));
            pass.reads(&canvas.mask, channel, behind);
            let paint = Paint::Color(item.blend, clip);
            match (&item.content, &slot) {
                (&Content::Part { slot, texture }, _) => {
                    pass.scissor(scissor);
                    pass.part(slot, texture, paint);
                }
                (Content::Composite { record, .. }, Some(texture)) => {
                    pass.scissor(item.bounds.rect());
                    pass.blit(texture, *record, paint);
                }
                (Content::Composite { .. }, None) => {}
            }
        }
        drop(pass);

        self.stats.drawn_parts += (items.len() - usize::from(slot.is_some())) as u32;
        if let Some(slot) = slot {
            self.stats.drawn_composites += 1;
            self.targets.release(slot);
        }
    }

    /// Draws a composite's items into a texture. The caller releases it.
    fn composite(&mut self, items: &Range<u32>) -> CompositeTexture {
        let renderer = self.renderer;
        let (texture, mut canvas) =
            self.targets
                .slot(&renderer.shared, &renderer.device, "Composite");
        self.paint(&mut canvas, items);
        self.clear(&mut canvas);
        texture
    }

    /// Clears `canvas` unless something was drawn on it since.
    fn clear(&mut self, canvas: &mut Canvas) {
        if matches!(canvas.load, wgpu::LoadOp::Clear(_)) {
            self.renderer.begin_pass(self.encoder, self.stats, canvas);
        }
    }

    /// Draws where a mask's composite covers, unless it is drawn already.
    fn cover(&mut self, index: usize) {
        if self.coverage[index].is_some() {
            return;
        }
        let renderer = self.renderer;
        let (texture, mut canvas) =
            self.targets
                .slot(&renderer.shared, &renderer.device, "Mask composite");
        let mut pass = renderer.begin_pass(self.encoder, self.stats, &mut canvas);
        for &(slot, texture) in renderer.plan.covering(&renderer.plan.coverage[index]) {
            pass.part(slot, texture, Paint::Coverage);
        }
        drop(pass);
        self.coverage[index] = Some(texture);
    }

    /// Blends a texture over all of `canvas`.
    pub(super) fn blit(
        &mut self,
        canvas: &mut Canvas,
        texture: &CompositeTexture,
        record: u32,
        blend: BlendMode,
    ) {
        if reads_behind(blend) {
            self.copy_behind(canvas, ScreenBounds::Unbounded);
        }
        let mut pass = self.renderer.begin_pass(self.encoder, self.stats, canvas);
        let behind = self.targets.copied().filter(|_| reads_behind(blend));
        pass.reads(&canvas.mask, None, behind);
        pass.blit(texture, record, Paint::Color(blend, Clip::Open));
    }

    fn copy_behind(&mut self, canvas: &mut Canvas, area: ScreenBounds) {
        let renderer = self.renderer;
        self.clear(canvas);
        let Some(painted) = &canvas.texture else {
            return;
        };
        let size = (painted.width(), painted.height());
        let behind = self
            .targets
            .behind(&renderer.shared, &renderer.device, size);
        let v = canvas.viewport;
        let r = area.rect().unwrap_or(ScreenRect { x: 0, y: 0, ..v });
        let at = |texture| wgpu::TexelCopyTextureInfo {
            origin: wgpu::Origin3d {
                x: v.x + r.x,
                y: v.y + r.y,
                z: 0,
            },
            ..wgpu::Texture::as_image_copy(texture)
        };
        self.encoder.copy_texture_to_texture(
            at(painted),
            at(&behind.texture),
            wgpu::Extent3d {
                width: r.width,
                height: r.height,
                depth_or_array_layers: 1,
            },
        );
    }
}
