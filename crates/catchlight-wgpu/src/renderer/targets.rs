//! The textures a frame draws into: the host's target and the scratch around
//! it.

use super::pipelines::{CHANNELS, MASK_FORMAT, Masking};
use super::{Pipelines, ScreenRect};

#[derive(Clone)]
pub struct CompositeTexture {
    pub(super) view: wgpu::TextureView,
    pub(super) texture: wgpu::Texture,
    pub(super) bind_group: wgpu::BindGroup,
}

impl CompositeTexture {
    pub(super) fn new(pipelines: &Pipelines, device: &wgpu::Device, size: (u32, u32)) -> Self {
        let texture = create_texture(
            device,
            "Composite",
            size,
            pipelines.surface_format,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group =
            pipelines.bind_texture(device, "Composite", &view, &pipelines.blit_sampler);
        Self {
            view,
            texture,
            bind_group,
        }
    }

    pub(super) fn size(&self) -> (u32, u32) {
        (self.texture.width(), self.texture.height())
    }
}

fn create_texture(
    device: &wgpu::Device,
    label: &str,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

/// Viewport-sized textures for composites. The encoder runs its passes in
/// order, so a slot can be drawn again as soon as its blit is recorded.
#[derive(Default)]
struct Slots {
    free: Vec<CompositeTexture>,
    made: usize,
    /// The most in use at once since the frame began.
    peak: usize,
}

/// A copy of what is painted so far, for blends that read it. A pass reads it
/// right after the copy, so one serves a whole frame.
#[derive(Clone)]
pub(super) struct Behind {
    pub(super) texture: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
    /// Without a mask.
    pub(super) bind_group: wgpu::BindGroup,
}

/// What masks are written to, the size of the view they clip.
#[derive(Clone)]
pub(super) struct MaskTarget {
    pub(super) view: wgpu::TextureView,
    /// One mask per channel; only where masks are sampled.
    pub(super) channels: Option<[wgpu::BindGroup; CHANNELS]>,
}

impl MaskTarget {
    fn new(pipelines: &Pipelines, device: &wgpu::Device, size: (u32, u32)) -> Self {
        let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let (format, usage, layouts) = match &pipelines.masking {
            Masking::Stencil => (wgpu::TextureFormat::Depth24PlusStencil8, attachment, None),
            Masking::Sampled(layouts) => (
                MASK_FORMAT,
                attachment | wgpu::TextureUsages::TEXTURE_BINDING,
                Some(layouts),
            ),
        };
        let view = create_texture(device, "Mask", size, format, usage)
            .create_view(&wgpu::TextureViewDescriptor::default());
        let channels = layouts.map(|layouts| {
            std::array::from_fn(|channel| layouts.bind(device, &view, channel, None))
        });
        Self { view, channels }
    }

    /// `slot`, replaced unless it has `size`.
    fn ensure(
        slot: &mut Option<Self>,
        pipelines: &Pipelines,
        device: &wgpu::Device,
        size: (u32, u32),
    ) -> Self {
        slot.take_if(|mask| {
            let texture = mask.view.texture();
            (texture.width(), texture.height()) != size
                || mask.channels.is_some() == pipelines.has_stencil()
        });
        slot.get_or_insert_with(|| Self::new(pipelines, device, size))
            .clone()
    }
}

/// What a frame draws into: a view of a texture's first mip level, sized by
/// that texture, and the rectangle of it the frame covers.
#[derive(Debug, Clone, Copy)]
pub struct RenderTarget<'a> {
    view: &'a wgpu::TextureView,
    copyable: bool,
    viewport: ScreenRect,
}

impl<'a> RenderTarget<'a> {
    /// `Overlay`, `ColorBurn` and `LinearBurn` draw as Normal: nothing reads
    /// the destination back.
    #[must_use]
    pub fn new(view: &'a wgpu::TextureView) -> Self {
        let texture = view.texture();
        Self {
            view,
            copyable: false,
            viewport: ScreenRect {
                x: 0,
                y: 0,
                width: texture.width(),
                height: texture.height(),
            },
        }
    }

    /// `Overlay`, `ColorBurn` and `LinearBurn` read the destination through a
    /// copy of the view's texture, which must carry `COPY_SRC`.
    #[must_use]
    pub fn copyable(view: &'a wgpu::TextureView) -> Self {
        Self {
            copyable: true,
            ..Self::new(view)
        }
    }

    /// Draws only inside the rectangle, given in the texture's pixels from its
    /// top-left corner and clamped into it. A frame's clear still covers the
    /// whole texture.
    #[must_use]
    pub fn with_viewport(mut self, x: u32, y: u32, width: u32, height: u32) -> Self {
        let (target_width, target_height) = self.size();
        let x = x.min(target_width - 1);
        let y = y.min(target_height - 1);
        self.viewport = ScreenRect {
            x,
            y,
            width: width.clamp(1, target_width - x),
            height: height.clamp(1, target_height - y),
        };
        self
    }

    pub(super) const fn viewport(&self) -> ScreenRect {
        self.viewport
    }

    pub(super) fn size(&self) -> (u32, u32) {
        let texture = self.view.texture();
        (texture.width(), texture.height())
    }

    /// The texture blends copy from, if any. Drops one that cannot be copied,
    /// warning once, so a host's mistake takes the Normal fallback instead of
    /// failing validation mid-frame. The format may differ in sRGB-ness only:
    /// a surface renders through an sRGB view of its native format.
    pub(super) fn copy_source(&self, format: wgpu::TextureFormat) -> Option<&'a wgpu::Texture> {
        if !self.copyable {
            return None;
        }
        let texture = self.view.texture();
        let usable = texture.usage().contains(wgpu::TextureUsages::COPY_SRC)
            && texture.format().remove_srgb_suffix() == format.remove_srgb_suffix();
        if !usable {
            static UNUSABLE_WARNED: std::sync::Once = std::sync::Once::new();
            UNUSABLE_WARNED.call_once(|| {
                tracing::warn!(
                    usage = ?texture.usage(),
                    format = ?texture.format(),
                    pipelines = ?format,
                    "the render target's texture lacks COPY_SRC or does not match the \
                     pipelines' format; Overlay, ColorBurn and LinearBurn draw as Normal",
                );
            });
            return None;
        }
        Some(texture)
    }
}

/// A texture being painted: a frame's target or a composite's slot.
pub(super) struct Canvas {
    pub(super) view: wgpu::TextureView,
    /// Present when blends may read back what is painted.
    pub(super) texture: Option<wgpu::Texture>,
    /// In the view's pixels. Every bound and scissor is relative to it.
    pub(super) viewport: ScreenRect,
    /// Whether `viewport` leaves part of the view uncovered.
    pub(super) partial: bool,
    pub(super) mask: MaskTarget,
    /// What the next pass does first: `Clear` until one has run.
    pub(super) load: wgpu::LoadOp<wgpu::Color>,
    pub(super) label: &'static str,
}

/// The scratch one view draws through: its mask, composite slots and the copy
/// blends read.
///
/// Keep one per view and hand it to every frame of that view. It allocates on
/// first use and rebuilds itself when the frame's size or pipelines change.
/// Views of one device may share one when they never record into the same
/// submit at different sizes.
#[derive(Default)]
pub struct FrameTargets {
    /// Of slots and the copy.
    format: Option<wgpu::TextureFormat>,
    viewport: (u32, u32),
    slots: Slots,
    slot_mask: Option<MaskTarget>,
    /// For a target larger than its viewport: a mask is attached beside a
    /// texture of its own size.
    target_mask: Option<MaskTarget>,
    behind: Option<Behind>,
}

impl std::fmt::Debug for FrameTargets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameTargets")
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}

impl FrameTargets {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a frame on `target`.
    pub(super) fn canvas(
        &mut self,
        pipelines: &Pipelines,
        device: &wgpu::Device,
        target: RenderTarget<'_>,
        clear: Option<wgpu::Color>,
    ) -> Canvas {
        let viewport = target.viewport();
        let size = (viewport.width, viewport.height);
        if self.format != Some(pipelines.surface_format) || self.viewport != size {
            *self = Self {
                format: Some(pipelines.surface_format),
                viewport: size,
                ..Self::default()
            };
        }
        self.slots.peak = 0;
        let partial = target.size() != size;
        let mask = if partial {
            MaskTarget::ensure(&mut self.target_mask, pipelines, device, target.size())
        } else {
            MaskTarget::ensure(&mut self.slot_mask, pipelines, device, size)
        };
        Canvas {
            view: target.view.clone(),
            texture: target.copy_source(pipelines.surface_format).cloned(),
            viewport,
            partial,
            mask,
            load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
            label: "Frame",
        }
    }

    /// A transparent canvas of the viewport's size; return its texture with
    /// [`Self::release`].
    pub(super) fn slot(
        &mut self,
        pipelines: &Pipelines,
        device: &wgpu::Device,
        label: &'static str,
    ) -> (CompositeTexture, Canvas) {
        let slots = &mut self.slots;
        let texture = slots.free.pop().unwrap_or_else(|| {
            slots.made += 1;
            CompositeTexture::new(pipelines, device, self.viewport)
        });
        slots.peak = slots.peak.max(slots.made - slots.free.len());
        let (width, height) = self.viewport;
        let canvas = Canvas {
            view: texture.view.clone(),
            texture: Some(texture.texture.clone()),
            viewport: ScreenRect {
                x: 0,
                y: 0,
                width,
                height,
            },
            partial: false,
            mask: MaskTarget::ensure(&mut self.slot_mask, pipelines, device, self.viewport),
            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            label,
        };
        (texture, canvas)
    }

    pub(super) fn release(&mut self, slot: CompositeTexture) {
        self.slots.free.push(slot);
    }

    /// The copy for a canvas of `size`; one for a smaller canvas fits in it.
    pub(super) fn behind(
        &mut self,
        pipelines: &Pipelines,
        device: &wgpu::Device,
        (width, height): (u32, u32),
    ) -> &Behind {
        self.behind
            .take_if(|behind| behind.texture.width() < width || behind.texture.height() < height);
        self.behind.get_or_insert_with(|| {
            let texture = create_texture(
                device,
                "Behind",
                (width, height),
                pipelines.surface_format,
                wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = pipelines.bind_behind(device, &view);
            Behind {
                texture,
                view,
                bind_group,
            }
        })
    }

    pub(super) const fn copied(&self) -> Option<&Behind> {
        self.behind.as_ref()
    }

    /// The most composite slots this frame held at once.
    pub(super) const fn slots_used(&self) -> usize {
        self.slots.peak
    }

    /// Composite slots allocated so far; they are reused across frames.
    #[doc(hidden)]
    #[must_use]
    pub const fn composite_slots(&self) -> usize {
        self.slots.made
    }
}
