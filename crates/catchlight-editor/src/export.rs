//! Exporting the preview on the render thread: the shown scene drawn as
//! the workbench's look has it, without its overlay, into a texture of its
//! own, and read back.

use catchlight_editor_frame::{FrameRenderer, Target};
use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::{Look, SceneHandle};
use catchlight_wgpu::GpuContext;

/// A frame the workbench asked for.
#[derive(Debug, Clone)]
pub struct Wanted {
    pub session: SessionId,
    pub scene: SceneHandle,
    /// Physical pixels.
    pub size: [u32; 2],
    pub look: Look,
}

/// Draws `wanted` and returns its straight-alpha RGBA rows, top first.
pub fn render(
    context: &GpuContext,
    renderer: &mut FrameRenderer,
    wanted: &Wanted,
    surface_format: wgpu::TextureFormat,
) -> Result<Vec<u8>, String> {
    let [width, height] = wanted.size;
    if width == 0 || height == 0 {
        return Err("the viewport has no size yet".into());
    }
    let scale = {
        let scene = wanted.scene.lock();
        renderer
            .prepare_picture(&scene, &wanted.look)
            .map_err(|error| error.to_string())?;
        scene.scale_factor()
    };
    // The surface's encoding, so the file holds what the viewport shows.
    let format = if surface_format.is_srgb() {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let device = &context.device;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("editor export"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    renderer
        .draw(&Target {
            view: &view,
            format,
            size: wanted.size,
            scale,
        })
        .map_err(|error| error.to_string())?;

    let row = padded_row(width);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("editor export readback"),
        size: u64::from(row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("editor export readback"),
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(height),
            },
        },
        texture.size(),
    );
    context.queue.submit([encoder.finish()]);
    let (sent, mapped) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            sent.send(result).ok();
        });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|error| error.to_string())?;
    mapped
        .recv()
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    let rgba = {
        let mapped = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|error| error.to_string())?;
        unpad(&mapped, width, height, row)
    };
    buffer.unmap();
    Ok(rgba)
}

/// Bytes per row as a copy into a buffer lays them out.
const fn padded_row(width: u32) -> u32 {
    let unpadded = width * 4;
    unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT
}

/// Drops each row's padding and undoes premultiplied alpha.
fn unpad(padded: &[u8], width: u32, height: u32, row: u32) -> Vec<u8> {
    let width = width as usize * 4;
    let mut rgba = Vec::with_capacity(width * height as usize);
    for line in padded.chunks(row as usize).take(height as usize) {
        rgba.extend_from_slice(&line[..width]);
    }
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = (u32::from(*channel) * 255 / alpha).min(255) as u8;
            }
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_lose_their_padding_and_alpha_its_premultiplication() {
        let row = padded_row(1);
        assert_eq!(row, 256);
        let mut padded = vec![0; row as usize * 2];
        padded[..4].copy_from_slice(&[10, 20, 30, 255]);
        padded[row as usize..row as usize + 4].copy_from_slice(&[64, 0, 128, 128]);
        assert_eq!(
            unpad(&padded, 1, 2, row),
            vec![10, 20, 30, 255, 127, 0, 255, 128]
        );
    }
}
