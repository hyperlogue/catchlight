//! A workbench over model fixtures, a shared headless GPU, and off-screen
//! targets read back as RGBA.

#![expect(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "each test binary uses its own share of these helpers, and a test aborts on a broken fixture"
)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use catchlight_editor_frame::{FrameRenderer, Target};
use catchlight_editor_protocol::SessionId;
use catchlight_editor_server::{Editor, GrantedStorage, NoKeptStore};
use catchlight_editor_workbench::{Primitive, Scene, SceneHandle, SystemClock, Workbench};
use catchlight_wgpu::GpuContext;

/// What the native viewport presents.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

pub fn gpu() -> &'static GpuContext {
    static GPU: OnceLock<GpuContext> = OnceLock::new();
    GPU.get_or_init(|| {
        let gpu = pollster::block_on(GpuContext::headless()).expect("a headless GPU");
        eprintln!("adapter: {}", gpu.adapter.get_info().name);
        gpu
    })
}

pub fn renderer() -> FrameRenderer {
    let gpu = gpu();
    FrameRenderer::new(&gpu.device, &gpu.queue)
}

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/models")
        .join(name)
}

pub struct Bench {
    pub workbench: Workbench,
}

impl Bench {
    pub fn new() -> Self {
        let storage = Arc::new(GrantedStorage::unrooted());
        let host = Editor::with_storage(storage.clone()).with_kept_store(Arc::new(NoKeptStore));
        let workbench = Workbench::new(
            Arc::new(host),
            storage,
            Arc::new(SystemClock),
            Arc::new(|| {}),
        );
        Self { workbench }
    }

    /// Opens a fixture in a tab of its own and waits for it.
    pub fn open(&mut self, name: &str) -> (SessionId, SceneHandle) {
        let path = fixture(name);
        let head = std::fs::read(&path).unwrap();
        assert!(
            !head.starts_with(b"version https://git-lfs"),
            "{name} is a Git LFS pointer; run `git lfs pull`"
        );
        self.workbench.open_file(&path).unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            self.workbench.pump();
            if self.workbench.jobs().is_empty() {
                break;
            }
            assert!(Instant::now() < deadline, "opening {name} never finished");
            std::thread::sleep(Duration::from_millis(5));
        }
        let session = self.workbench.active().expect("the opened model's tab");
        let scene = self.workbench.replica(session).unwrap().scene().clone();
        (session, scene)
    }
}

/// An off-screen colour target, cleared to magenta so undrawn pixels show.
pub struct Offscreen {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub size: [u32; 2],
}

impl Offscreen {
    pub fn new(size: [u32; 2]) -> Self {
        let device = &gpu().device;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test target"),
            size: wgpu::Extent3d {
                width: size[0].max(1),
                height: size[1].max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let target = Self {
            texture,
            view,
            size,
        };
        target.clear([255, 0, 255, 255]);
        target
    }

    pub fn clear(&self, rgba: [u8; 4]) {
        let gpu = gpu();
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let [r, g, b, a] = rgba.map(|c| f64::from(c) / 255.0);
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        gpu.queue.submit(Some(encoder.finish()));
    }

    pub const fn target(&self, scale: f32) -> Target<'_> {
        Target {
            view: &self.view,
            format: FORMAT,
            size: self.size,
            scale,
        }
    }

    pub fn read(&self) -> Pixels {
        read_texture(&self.texture)
    }
}

pub fn read_texture(texture: &wgpu::Texture) -> Pixels {
    let gpu = gpu();
    let (width, height) = (texture.width(), texture.height());
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test readback"),
        size: u64::from(row * height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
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
    gpu.queue.submit(Some(encoder.finish()));
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| result.unwrap());
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let mapped = slice.get_mapped_range().unwrap();
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let start = (y * row) as usize;
        rgba.extend_from_slice(&mapped[start..start + (width * 4) as usize]);
    }
    Pixels {
        width,
        height,
        rgba,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Pixels {
    pub fn at(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(
            x < self.width && y < self.height,
            "({x}, {y}) is off the frame"
        );
        let i = ((y * self.width + x) * 4) as usize;
        self.rgba[i..i + 4].try_into().unwrap()
    }

    pub fn save(&self, path: &Path) {
        image::save_buffer(
            path,
            &self.rgba,
            self.width,
            self.height,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
    }
}

/// One frame of `scene` at `now`, with `overlay` in place of its own.
pub fn frame_with(
    renderer: &mut FrameRenderer,
    scene: &SceneHandle,
    target: &Offscreen,
    scale: f32,
    now: Duration,
    overlay: impl FnOnce(&Scene, &mut Vec<Primitive>),
) -> Pixels {
    {
        let mut scene = scene.lock();
        renderer.prepare_with(&mut scene, now, overlay).unwrap();
    }
    renderer.draw(&target.target(scale)).unwrap();
    target.read()
}

pub fn frame(
    renderer: &mut FrameRenderer,
    scene: &SceneHandle,
    target: &Offscreen,
    scale: f32,
) -> Pixels {
    frame_with(renderer, scene, target, scale, Duration::ZERO, |_, _| {})
}

/// Each channel within `tolerance` of `expected`.
#[track_caller]
pub fn assert_near(actual: [u8; 4], expected: [u8; 4], tolerance: u8, what: &str) {
    let close = actual
        .iter()
        .zip(expected)
        .all(|(a, e)| a.abs_diff(e) <= tolerance);
    assert!(close, "{what}: got {actual:?}, expected {expected:?}");
}

/// `over` at `alpha` over `under`, in sRGB-encoded values.
pub fn blend(under: [u8; 3], over: [u8; 3], alpha: f32) -> [u8; 4] {
    let mix = |u: u8, o: u8| (f32::from(o) * alpha + f32::from(u) * (1.0 - alpha)).round() as u8;
    [
        mix(under[0], over[0]),
        mix(under[1], over[1]),
        mix(under[2], over[2]),
        255,
    ]
}
