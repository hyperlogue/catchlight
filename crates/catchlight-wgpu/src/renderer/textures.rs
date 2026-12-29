//! Part textures and their mips.

use super::{Pipelines, RendererError, RendererResult, WgpuRenderer};
use catchlight_core::DecodedTexture;

/// Bytes are premultiplied linear encoded as sRGB; the sampler's decode hands
/// shaders premultiplied linear, so CPU-side tints are converted to linear.
pub(super) const PUPPET_TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// Fills mips 1.. by successively halving the level above.
fn generate_mips(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    pipelines: &Pipelines,
) {
    let mut views = (0..texture.mip_level_count()).map(|mip| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            base_mip_level: mip,
            mip_level_count: Some(1),
            ..Default::default()
        })
    });
    let Some(mut above) = views.next() else {
        return;
    };
    for view in views {
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Mip source"),
            layout: &pipelines.mip_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&above),
            }],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Mip downsample"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    // The triangle covers every texel, so the cleared value is
                    // never read.
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipelines.mip_pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        above = view;
    }
}

/// Returns the bytes of a row.
fn check_rgba8(tex: &DecodedTexture, limit: u32) -> RendererResult<u32> {
    let (width, height, actual) = (tex.width, tex.height, tex.rgba.len());
    if width == 0 || height == 0 || width > limit || height > limit {
        return Err(RendererError::TextureDimensionsOutOfRange {
            width,
            height,
            limit,
        });
    }
    let overflow = || RendererError::TextureByteLengthOverflow { width, height };
    let row = width.checked_mul(4).ok_or_else(overflow)?;
    let expected = usize::try_from(u64::from(row) * u64::from(height)).map_err(|_| overflow())?;
    if actual != expected {
        return Err(RendererError::TextureByteLengthMismatch {
            width,
            height,
            expected,
            actual,
        });
    }
    Ok(row)
}

impl WgpuRenderer {
    /// `keep` maps old slots to new slots; every other texture is dropped.
    pub(crate) fn retain_textures(&mut self, keep: &[(u32, u32)]) {
        let slots = keep.iter().map(|&(_, to)| to as usize + 1).max();
        let mut kept = vec![None; slots.unwrap_or(0)];
        for &(from, to) in keep {
            kept[to as usize] = self.textures.get_mut(from as usize).and_then(Option::take);
        }
        self.textures = kept;
    }

    /// Checked without touching GPU state, so a rebuild can validate before
    /// releasing the build it replaces.
    pub(crate) fn validate_texture_upload(&self, tex: &DecodedTexture) -> RendererResult<()> {
        check_rgba8(tex, self.max_texture_dimension()).map(drop)
    }

    #[doc(hidden)]
    pub fn max_texture_dimension(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    #[doc(hidden)]
    pub fn live_texture_slots(&self) -> usize {
        self.textures.iter().flatten().count()
    }

    pub(super) fn texture(&self, slot: u32) -> Option<&wgpu::BindGroup> {
        self.textures.get(slot as usize)?.as_ref()
    }

    /// Generates every texture's mips in one submit. Stops at the first
    /// texture refused, keeping the ones uploaded before it.
    pub(crate) fn upload_textures<'t>(
        &mut self,
        textures: impl IntoIterator<Item = (u32, &'t DecodedTexture)>,
    ) -> RendererResult<()> {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Texture mips"),
            });
        let mut has_mips = false;
        let mut uploaded = Ok(());
        for (slot, tex) in textures {
            match self.upload_texture(&mut encoder, slot, tex) {
                Ok(mips) => has_mips |= mips > 1,
                Err(error) => {
                    uploaded = Err(error);
                    break;
                }
            }
        }
        if has_mips {
            self.queue.submit(Some(encoder.finish()));
            self.frame_stats.queue_submits += 1;
        }
        uploaded
    }

    /// The mips are recorded into `encoder`; the texture is complete once it
    /// is submitted. Returns how many levels it has.
    fn upload_texture(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        slot: u32,
        tex: &DecodedTexture,
    ) -> RendererResult<u32> {
        let bytes_per_row = check_rgba8(tex, self.max_texture_dimension())?;
        let size = wgpu::Extent3d {
            width: tex.width,
            height: tex.height,
            depth_or_array_layers: 1,
        };
        let label = format!("Texture {slot}");
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(&label),
            size,
            mip_level_count: size.max_mips(wgpu::TextureDimension::D2),
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: PUPPET_TEXTURE_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        self.queue.write_texture(
            texture.as_image_copy(),
            &tex.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: None,
            },
            size,
        );
        generate_mips(&self.device, encoder, &texture, &self.shared);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group =
            self.shared
                .bind_texture(&self.device, &label, &view, &self.shared.texture_sampler);
        let index = slot as usize;
        if index >= self.textures.len() {
            self.textures.resize(index + 1, None);
        }
        self.textures[index] = Some(bind_group);
        Ok(texture.mip_level_count())
    }
}
