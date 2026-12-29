//! What the vertex shader reads about each part a list draws.

use super::Pipelines;
use crate::DrawableInfo;
use glam::{Vec2, Vec3, Vec4};

/// Parts in one uniform binding. A page fits the 16 KiB every device binds,
/// and is a whole number of offset alignments.
pub(super) const PAGE: usize = 128;
pub(super) const PAGE_BYTES: u64 = (PAGE * size_of::<PartRecord>()) as u64;
const _: () = assert!(PAGE_BYTES <= 16 << 10 && PAGE_BYTES.is_multiple_of(256));

/// `Part` in `part.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct PartRecord {
    pub(super) x: Vec4,
    pub(super) y: Vec4,
    pub(super) origin: Vec4,
    /// Linear, with the opacity.
    tint: Vec4,
    /// Linear, with the mask threshold.
    screen_tint: Vec4,
}

/// How a part or composite colours its texture. Tints are authored in sRGB.
#[derive(Clone, Copy, Debug)]
pub(super) struct Appearance {
    pub(super) opacity: f32,
    pub(super) tint: Vec3,
    pub(super) screen_tint: Vec3,
    pub(super) mask_threshold: f32,
}

impl Appearance {
    pub(super) const fn of(drawable: &DrawableInfo) -> Self {
        Self {
            opacity: drawable.opacity,
            tint: drawable.tint,
            screen_tint: drawable.screen_tint,
            mask_threshold: drawable.mask_threshold,
        }
    }

    /// The texture as it is.
    pub(super) const PLAIN: Self = Self::mask(0.5);

    /// Whether the texture shows as it is.
    pub(super) fn is_plain(self) -> bool {
        self.opacity == 1.0 && self.tint == Vec3::ONE && self.screen_tint == Vec3::ZERO
    }

    pub(super) const fn mask(mask_threshold: f32) -> Self {
        Self {
            opacity: 1.0,
            tint: Vec3::ONE,
            screen_tint: Vec3::ZERO,
            mask_threshold,
        }
    }
}

impl PartRecord {
    /// `clip` takes the mesh's space to clip space; meshes lie at z = 0.
    pub(super) fn mesh(clip: glam::Mat4, look: Appearance) -> Self {
        Self::new([clip.x_axis, clip.y_axis, clip.w_axis], look)
    }

    /// A viewport filled from the rectangle of a texture at `origin`.
    pub(super) fn blit(origin: Vec2, size: Vec2, look: Appearance) -> Self {
        let axes = [size.with_y(0.0), size.with_x(0.0), origin];
        Self::new(axes.map(|v| v.extend(0.0).extend(0.0)), look)
    }

    fn new([x, y, origin]: [Vec4; 3], look: Appearance) -> Self {
        Self {
            x,
            y,
            origin,
            tint: linear(look.tint).extend(look.opacity),
            screen_tint: linear(look.screen_tint).extend(look.mask_threshold),
        }
    }

    pub(super) fn at(&self, p: Vec2) -> Vec4 {
        self.x * p.x + self.y * p.y + self.origin
    }
}

/// The curve `Rgba8UnormSrgb` applies when a texture is read.
fn linear(srgb: Vec3) -> Vec3 {
    let channel = |c: f32| {
        if c == 1.0 {
            1.0
        } else if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    Vec3::new(channel(srgb.x), channel(srgb.y), channel(srgb.z))
}

/// The tables of one submit, each on pages of its own.
///
/// `write_buffer` lands before the whole submit, so a page is written once and
/// a later view of the same submit takes pages after the earlier ones.
pub(super) struct Tables {
    pub(super) buffer: wgpu::Buffer,
    /// One page, at a dynamic offset.
    pub(super) bind_group: wgpu::BindGroup,
    capacity: usize,
    records: Vec<PartRecord>,
    uploaded: usize,
}

impl Tables {
    pub(super) fn new(device: &wgpu::Device, pipelines: &Pipelines, pages: usize) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Part table"),
            size: pages as u64 * PAGE_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Part table"),
            layout: &pipelines.table_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(PAGE_BYTES),
                }),
            }],
        });
        Self {
            buffer,
            bind_group,
            capacity: pages,
            records: Vec::new(),
            uploaded: 0,
        }
    }

    /// Starts a submit's tables.
    pub(super) fn restart(&mut self) {
        self.records.clear();
        self.uploaded = 0;
    }

    /// Makes room for one table and returns its first page, and whether the
    /// buffer was replaced to fit it. Passes recorded before that keep the
    /// buffer they bound, which gets its last bytes here.
    pub(super) fn reserve(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipelines: &Pipelines,
        records: usize,
    ) -> (usize, bool) {
        let pages = records.div_ceil(PAGE);
        let grows = self.records.len() / PAGE + pages > self.capacity;
        if grows {
            self.upload(queue);
            *self = Self::new(device, pipelines, 2 * (self.capacity + pages));
        }
        let first = self.records.len() / PAGE;
        self.records
            .resize((first + pages) * PAGE, bytemuck::Zeroable::zeroed());
        (first, grows)
    }

    /// The records of the table that starts at `page`.
    pub(super) fn page(&mut self, page: usize) -> &mut [PartRecord] {
        &mut self.records[page * PAGE..]
    }

    /// Returns the bytes written.
    pub(super) fn upload(&mut self, queue: &wgpu::Queue) -> u64 {
        let staged: &[u8] = bytemuck::cast_slice(&self.records[self.uploaded..]);
        if !staged.is_empty() {
            let start = (self.uploaded * size_of::<PartRecord>()) as u64;
            queue.write_buffer(&self.buffer, start, staged);
        }
        self.uploaded = self.records.len();
        staged.len() as u64
    }
}
