//! A second GPU device that imports shared buffers and reads them back,
//! standing in for another process.

use std::path::{Path, PathBuf};

use catchlight_frame_share::Opened;

#[cfg(target_os = "macos")]
mod surface;
#[cfg(target_os = "linux")]
mod vulkan;
#[cfg(target_os = "macos")]
pub use surface::Importer;
#[cfg(target_os = "linux")]
pub use vulkan::Importer;

#[cfg(target_os = "linux")]
const BACKENDS: wgpu::Backends = wgpu::Backends::VULKAN;
#[cfg(target_os = "macos")]
const BACKENDS: wgpu::Backends = wgpu::Backends::METAL;

/// Where a test sender listens: a socket in `dir`, or on macOS a service
/// name of its own.
#[cfg(target_os = "linux")]
pub fn address(dir: &Path) -> PathBuf {
    dir.join("stage.sock")
}

#[cfg(target_os = "macos")]
pub fn address(_dir: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    PathBuf::from(format!(
        "dev.catchlight.test.{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Opens a sharing device on the preferred adapter of a fresh instance, or
/// says why the test cannot run here.
pub fn open() -> Result<Opened, String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: BACKENDS,
        flags: wgpu::InstanceFlags::empty(),
        memory_budget_thresholds: Default::default(),
        backend_options: Default::default(),
        display: None,
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .map_err(|error| format!("no adapter: {error}"))?;
    let desc = wgpu::DeviceDescriptor {
        label: None,
        required_features: wgpu::Features::empty(),
        required_limits: adapter.limits(),
        memory_hints: Default::default(),
        trace: wgpu::Trace::Off,
        experimental_features: wgpu::ExperimentalFeatures::default(),
    };
    let info = adapter.get_info();
    eprintln!("adapter: {} ({})", info.name, info.driver);
    pollster::block_on(catchlight_frame_share::request_device(&adapter, &desc))
        .map_err(|error| format!("no device: {error}"))
}

/// Skips the calling test, saying why.
#[macro_export]
macro_rules! skip {
    ($($why:tt)*) => {{
        eprintln!("SKIPPED: {}", format!($($why)*));
        return;
    }};
}

/// An RGBA8 sRGB texture holding `pixels`, which the sender can copy from.
pub fn frame(opened: &Opened, width: u32, height: u32, pixels: &[u8]) -> wgpu::Texture {
    let texture = opened.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test frame"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    write(opened, &texture, pixels);
    texture
}

pub fn write(opened: &Opened, texture: &wgpu::Texture, pixels: &[u8]) {
    opened.queue.write_texture(
        texture.as_image_copy(),
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(texture.width() * 4),
            rows_per_image: None,
        },
        texture.size(),
    );
}

/// Distinct in every pixel and row, with partial alpha and different top
/// and bottom halves, so a flip, a swizzle or lost alpha all show.
pub fn pattern(width: u32, height: u32, salt: u8) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let top = y < height / 2;
            let alpha = if top { 255 } else { 64 + (x % 128) as u8 };
            // Premultiplied: no channel above alpha.
            let r = ((x * 3) as u8).wrapping_add(salt).min(alpha);
            let g = ((y * 5) as u8).min(alpha);
            let b = if top { 200u8.min(alpha) } else { 10 };
            pixels.extend_from_slice(&[r, g, b, alpha]);
        }
    }
    pixels
}
