//! `IOSurface`s that a wgpu Metal device writes as textures.

use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_io_surface::{
    IOSurfaceRef, kIOSurfaceBytesPerElement, kIOSurfaceHeight, kIOSurfacePixelFormat,
    kIOSurfaceWidth,
};
use objc2_metal::{MTLDevice, MTLPixelFormat, MTLTextureDescriptor, MTLTextureType};
use wgpu::hal::api::Metal;

use super::mach::SendRight;
use crate::Unavailable;
use crate::protocol::MODIFIER_LINEAR;

const WGPU_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The surfaces hold R, G, B, A bytes, but are labelled `BGRA`: the only
/// four-byte format OBS imports. The plugin swaps the channels back.
const PIXEL_FORMAT: i32 = i32::from_be_bytes(*b"BGRA");

/// What a Metal device can share.
#[derive(Debug, Clone)]
pub struct Exporter {
    device: wgpu::Device,
}

/// Opens a device like `adapter.request_device(desc)`, and says whether it
/// can share: any Metal device can.
pub async fn request_device(
    adapter: &wgpu::Adapter,
    desc: &wgpu::DeviceDescriptor<'_>,
) -> Result<(wgpu::Device, wgpu::Queue, Result<Exporter, Unavailable>), wgpu::RequestDeviceError> {
    let (device, queue) = adapter.request_device(desc).await?;
    // SAFETY: the guard is only checked for presence and dropped at once.
    let metal = unsafe { device.as_hal::<Metal>() }.is_some();
    let exporter = if metal {
        Ok(Exporter {
            device: device.clone(),
        })
    } else {
        Err(Unavailable::new("the GPU is not driven through Metal"))
    };
    Ok((device, queue, exporter))
}

/// One shared surface: the texture wgpu writes, and the port another
/// process looks the surface up by.
#[derive(Debug)]
pub struct ExportedBuffer {
    pub texture: wgpu::Texture,
    pub handle: SendRight,
    pub offset: u32,
    pub stride: u32,
    pub modifier: u64,
}

impl Exporter {
    #[must_use]
    pub const fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Surfaces have one layout, rows of pixels at the surface's stride.
    pub fn modifiers(&self, width: u32, height: u32) -> Vec<u64> {
        let side = self.device.limits().max_texture_dimension_2d;
        if width <= side && height <= side {
            vec![MODIFIER_LINEAR]
        } else {
            Vec::new()
        }
    }

    pub fn export(
        &self,
        width: u32,
        height: u32,
        modifiers: &[u64],
    ) -> Result<ExportedBuffer, Unavailable> {
        if width == 0 || height == 0 {
            return Err(Unavailable::new("a shared buffer cannot be empty"));
        }
        if !modifiers.contains(&MODIFIER_LINEAR) {
            return Err(Unavailable::new("no buffer layout suits both ends"));
        }
        let surface = surface(width, height)?;
        let stride = u32::try_from(surface.bytes_per_row())
            .map_err(|_| Unavailable::new("a shared surface's layout does not fit the protocol"))?;
        let port = surface.create_mach_port();
        if port == 0 {
            return Err(Unavailable::new(
                "could not make a port for a shared surface",
            ));
        }
        // SAFETY: `IOSurfaceCreateMachPort` returns a send right the caller
        // owns.
        let handle = unsafe { SendRight::from_raw(port) };
        let texture = self.texture(&surface, width, height)?;
        Ok(ExportedBuffer {
            texture,
            handle,
            offset: 0,
            stride,
            modifier: MODIFIER_LINEAR,
        })
    }

    /// A wgpu texture whose storage is `surface`.
    fn texture(
        &self,
        surface: &IOSurfaceRef,
        width: u32,
        height: u32,
    ) -> Result<wgpu::Texture, Unavailable> {
        let raw = {
            // SAFETY: the guard lives only for this block, while a texture
            // is made on the device it wraps.
            let hal = unsafe { self.device.as_hal::<Metal>() }
                .ok_or_else(|| Unavailable::new("the GPU is not driven through Metal"))?;
            // SAFETY: a plain 2D RGBA8 descriptor of a nonzero size within
            // the device's limits (checked by `modifiers`).
            let desc = unsafe {
                MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                    MTLPixelFormat::RGBA8Unorm,
                    width as usize,
                    height as usize,
                    false,
                )
            };
            hal.raw_device()
                .newTextureWithDescriptor_iosurface_plane(&desc, surface, 0)
                .ok_or_else(|| Unavailable::new("Metal could not use a shared surface"))?
        };
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        // SAFETY: `raw` is a 2D, single-mip, single-layer RGBA8 texture of
        // this device, of exactly `size`. It keeps its surface alive.
        let hal_texture = unsafe {
            wgpu::hal::metal::Device::texture_from_raw(
                raw,
                WGPU_FORMAT,
                MTLTextureType::Type2D,
                1,
                1,
                wgpu::hal::CopyExtent {
                    width,
                    height,
                    depth: 1,
                },
                // wgpu owns `raw`, so nothing needs to outlive it.
                None,
            )
        };
        let desc = wgpu::TextureDescriptor {
            label: Some("frame share buffer"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: WGPU_FORMAT,
            usage: wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        };
        // SAFETY: `hal_texture` is a texture of this device matching `desc`,
        // with no contents to keep, which is what `UNINITIALIZED` declares;
        // the sender writes the whole texture before any receiver is told
        // of it.
        Ok(unsafe {
            self.device.create_texture_from_hal::<Metal>(
                hal_texture,
                &desc,
                wgpu::TextureUses::UNINITIALIZED,
            )
        })
    }

    /// Nothing to record: Metal tracks a surface's writes itself, and the
    /// sender waits for the copy to finish before announcing it.
    pub fn take_back(&self, _texture: &wgpu::Texture) -> wgpu::CommandBuffer {
        self.empty()
    }

    /// As [`Self::take_back`].
    pub fn hand_over(&self, _texture: &wgpu::Texture) -> wgpu::CommandBuffer {
        self.empty()
    }

    fn empty(&self) -> wgpu::CommandBuffer {
        self.device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame share handoff"),
            })
            .finish()
    }
}

fn surface(width: u32, height: u32) -> Result<CFRetained<IOSurfaceRef>, Unavailable> {
    let number = |value: i32| CFNumber::new_i32(value);
    let (width_value, height_value) = (
        number(i32::try_from(width).unwrap_or(i32::MAX)),
        number(i32::try_from(height).unwrap_or(i32::MAX)),
    );
    let (bytes, format) = (number(4), number(PIXEL_FORMAT));
    // SAFETY: the keys are IOSurface's own constants, set before `main`.
    let keys: [&CFString; 4] = unsafe {
        [
            kIOSurfaceWidth,
            kIOSurfaceHeight,
            kIOSurfaceBytesPerElement,
            kIOSurfacePixelFormat,
        ]
    };
    let values: [&CFType; 4] = [&width_value, &height_value, &bytes, &format];
    let properties = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
    // SAFETY: every key is an IOSurface property and every value the
    // `CFNumber` that property takes.
    unsafe { IOSurfaceRef::new(properties.as_opaque()) }
        .ok_or_else(|| Unavailable::new("could not make a shared surface"))
}
