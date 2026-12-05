//! Presenting the show's frames in the window's viewport, on a thread of
//! their own: a display that holds frames back never holds back the show,
//! whose frames also go to OBS on its own timing.

use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use catchlight_ui::viewport::{Acquired, ViewportSurface};

use crate::obs::Gpu;

/// How long the presenting thread sleeps without a new frame before it
/// looks whether the viewport changed size.
const IDLE: Duration = Duration::from_millis(100);
/// How long stopping waits for the presenting thread, which a driver can
/// hold in a present: fifo waits for the display, and a hidden window may
/// not take frames at all.
const STOP_TIMEOUT: Duration = Duration::from_secs(1);

/// Frames arrive premultiplied and linear, as a performance draws them.
/// gpui blends in sRGB-encoded values, so the frame is composed over the
/// window's background the same way, to sit in the window as gpui's own
/// content would.
const SHADER: &str = "
struct Params {
    background: vec3f,
    /// Nonzero when the target encodes to sRGB itself.
    srgb_target: u32,
}

@group(0) @binding(0) var frame: texture_2d<f32>;
@group(0) @binding(1) var frame_sampler: sampler;
@group(0) @binding(2) var<uniform> params: Params;

struct Corner {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> Corner {
    let corner = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
    return Corner(vec4f(corner * 2.0 - 1.0, 0.0, 1.0), vec2f(corner.x, 1.0 - corner.y));
}

fn encode(linear: vec3f) -> vec3f {
    let low = linear * 12.92;
    let high = 1.055 * pow(linear, vec3f(1.0 / 2.4)) - 0.055;
    return select(high, low, linear <= vec3f(0.0031308));
}

fn decode(encoded: vec3f) -> vec3f {
    let low = encoded / 12.92;
    let high = pow((encoded + 0.055) / 1.055, vec3f(2.4));
    return select(high, low, encoded <= vec3f(0.04045));
}

@fragment
fn fragment(corner: Corner) -> @location(0) vec4f {
    let color = textureSample(frame, frame_sampler, corner.uv);
    let straight = clamp(color.rgb / max(color.a, 0.0001), vec3f(0.0), vec3f(1.0));
    let shown = encode(straight) * color.a + params.background * (1.0 - color.a);
    if (params.srgb_target != 0u) {
        return vec4f(decode(shown), 1.0);
    }
    return vec4f(shown, 1.0);
}
";

/// Presents the show's frames to a viewport until dropped.
#[derive(Debug)]
pub struct Presenter {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
    finished: mpsc::Receiver<()>,
}

#[derive(Debug, Default)]
struct Shared {
    pending: Mutex<Pending>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct Pending {
    frame: Option<wgpu::Texture>,
    /// Whether anything changed since the last present.
    fresh: bool,
    /// sRGB-encoded.
    background: [f32; 3],
    stop: bool,
}

impl Presenter {
    /// Starts presenting to `surface` from `gpu`'s device. `background`, in
    /// sRGB-encoded values, shows around and through the frame.
    pub fn start(
        gpu: &Gpu,
        mut surface: ViewportSurface,
        background: [f32; 3],
    ) -> Result<Self, String> {
        surface
            .prepare(&gpu.adapter, &gpu.device)
            .map_err(|error| error.to_string())?;
        let format = surface
            .format()
            .ok_or_else(|| "the viewport offers no format".to_owned())?;
        if let Some(mode) = surface.present_mode() {
            eprintln!(
                "catchlight-stage: previewing in a viewport, presenting {format:?} with {mode:?}"
            );
        }
        let drawing = Drawing::new(&gpu.device, &gpu.queue, format);
        let shared = Arc::new(Shared {
            pending: Mutex::new(Pending {
                fresh: true,
                background,
                ..Pending::default()
            }),
            changed: Condvar::new(),
        });
        // While the show is still, the window still asks for the frame again
        // when its own content over the viewport changes.
        surface.on_stale({
            let shared = Arc::clone(&shared);
            move || shared.update(|_| ())
        });
        let (done, finished) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("catchlight-preview".into())
            .spawn({
                let shared = Arc::clone(&shared);
                move || {
                    present(&shared, surface, &drawing);
                    done.send(()).ok();
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            shared,
            thread: Some(thread),
            finished,
        })
    }

    /// Presents `frame`, a performance's target, as soon as the viewport
    /// takes a frame. Never waits for the display.
    pub fn show(&self, frame: &wgpu::Texture) {
        self.shared
            .update(|pending| pending.frame = Some(frame.clone()));
    }

    pub fn set_background(&self, background: [f32; 3]) {
        self.shared
            .update(|pending| pending.background = background);
    }
}

impl Shared {
    fn update(&self, change: impl FnOnce(&mut Pending)) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut pending);
        pending.fresh = true;
        drop(pending);
        self.changed.notify_one();
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        self.shared.update(|pending| pending.stop = true);
        // A thread stuck in the driver is left behind rather than waited on.
        if self.finished.recv_timeout(STOP_TIMEOUT).is_ok()
            && let Some(thread) = self.thread.take()
        {
            thread.join().ok();
        }
    }
}

/// The presenting thread's loop.
fn present(shared: &Shared, mut surface: ViewportSurface, drawing: &Drawing) {
    // A frame the surface could not take, as while the window is occluded,
    // is tried again each `IDLE` until one is shown.
    let mut missed = false;
    loop {
        let (frame, background) = {
            let mut pending = shared
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !pending.fresh && !pending.stop {
                pending = shared
                    .changed
                    .wait_timeout(pending, IDLE)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            if pending.stop {
                return;
            }
            if !pending.fresh && !missed && !surface.is_stale() {
                continue;
            }
            pending.fresh = false;
            (pending.frame.clone(), pending.background)
        };
        if surface.is_closed() {
            return;
        }
        let target = surface.acquire(&drawing.device);
        missed = !matches!(target, Acquired::Frame(_));
        if let Acquired::Frame(target) = target {
            drawing.draw(&target.texture, frame.as_ref(), background);
            drawing.queue.present(target);
        }
    }
}

/// What the presenting thread draws with.
#[derive(Debug)]
struct Drawing {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    srgb_target: bool,
}

impl Drawing {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stage viewport"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stage viewport"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stage viewport"),
            immediate_size: 0,
            bind_group_layouts: &[Some(&layout)],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("stage viewport"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                targets: &[Some(format.into())],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("stage viewport"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage viewport"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            device: device.clone(),
            queue: queue.clone(),
            pipeline,
            layout,
            sampler,
            params,
            srgb_target: format.is_srgb(),
        }
    }

    /// Fills `target` with the background, and `frame` scaled to fit inside
    /// it, centred.
    fn draw(&self, target: &wgpu::Texture, frame: Option<&wgpu::Texture>, background: [f32; 3]) {
        let params: Vec<u8> = background
            .iter()
            .flat_map(|value| value.to_ne_bytes())
            .chain(u32::from(self.srgb_target).to_ne_bytes())
            .collect();
        self.queue.write_buffer(&self.params, 0, &params);

        let clear = background.map(|value| {
            let value = f64::from(value);
            if self.srgb_target {
                decode(value)
            } else {
                value
            }
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("stage viewport"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("stage viewport"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: clear[0],
                            g: clear[1],
                            b: clear[2],
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some(frame) = frame {
                let (x, y, width, height) = fit(
                    (frame.width(), frame.height()),
                    (target.width(), target.height()),
                );
                let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("stage viewport"),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(
                                &frame.create_view(&wgpu::TextureViewDescriptor::default()),
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: self.params.as_entire_binding(),
                        },
                    ],
                });
                pass.set_viewport(x, y, width, height, 0.0, 1.0);
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.queue.submit(std::iter::once(encoder.finish()));
    }
}

/// The largest rectangle with `frame`'s shape inside `room`, centred in it,
/// as x, y, width and height.
fn fit(frame: (u32, u32), room: (u32, u32)) -> (f32, f32, f32, f32) {
    let (frame_width, frame_height) = (frame.0.max(1) as f32, frame.1.max(1) as f32);
    let (room_width, room_height) = (room.0 as f32, room.1 as f32);
    let scale = (room_width / frame_width).min(room_height / frame_height);
    let (width, height) = (frame_width * scale, frame_height * scale);
    (
        (room_width - width) / 2.0,
        (room_height - height) / 2.0,
        width,
        height,
    )
}

fn decode(encoded: f64) -> f64 {
    if encoded <= 0.04045 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::fit;

    #[test]
    fn a_frame_fits_its_room_centred() {
        assert_eq!(fit((1920, 1080), (960, 1080)), (0.0, 270.0, 960.0, 540.0));
        assert_eq!(fit((1080, 1920), (1000, 960)), (230.0, 0.0, 540.0, 960.0));
        assert_eq!(fit((100, 100), (400, 200)), (100.0, 0.0, 200.0, 200.0));
    }
}
