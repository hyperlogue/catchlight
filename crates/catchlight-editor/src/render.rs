//! The window's render thread: it owns the device, the frame renderer and
//! the viewport's surface, and draws whichever scene the UI thread shows.
//!
//! It shares two things with the UI thread: the scene handles, whose lock
//! it holds only for [`FrameRenderer::prepare`], and [`Shown`], which says
//! what to draw and wakes it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use catchlight_editor_frame::{FrameRenderer, Target};
use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::SceneHandle;
use catchlight_ui::viewport::{ViewportSurface, ViewportTarget};
use catchlight_wgpu::GpuContext;

use crate::export::{self, Wanted};
use crate::schedule::{Asked, Next, Pacing};
use crate::timings::Timings;

/// How long closing the window waits for the thread, which a driver can
/// hold in a present.
const STOP_TIMEOUT: Duration = Duration::from_secs(1);

/// What the render thread tells the UI thread.
#[derive(Debug)]
pub enum Report {
    /// The first frame was presented.
    Presenting {
        format: wgpu::TextureFormat,
        present_mode: wgpu::PresentMode,
        adapter: String,
    },
    /// The first frame with a model in it was presented.
    ModelPresented,
    /// No hardware adapter can present to the viewport, for this reason, so
    /// a CPU one draws.
    OnCpu(String),
    /// The viewport cannot be drawn to, for this reason; the thread ended.
    Unavailable(String),
    /// A frame was drawn while the puppet moves, or one changed what the UI
    /// shows; its results are published on the scene.
    Drawn,
    /// The frame [`RenderThread::export`] asked for, as straight-alpha RGBA
    /// rows, or why there is none.
    Exported {
        session: SessionId,
        size: [u32; 2],
        rgba: Result<Vec<u8>, String>,
    },
}

/// What the UI thread asks the render thread to draw.
#[derive(Debug, Default)]
struct Shown {
    scene: Option<SceneHandle>,
    /// Counts changes of `scene`.
    generation: u64,
    /// Counts pokes, so one that comes before the thread sleeps wakes it.
    pokes: u64,
    export: Option<Wanted>,
    stop: bool,
}

#[derive(Debug, Default)]
struct Shared {
    shown: Mutex<Shown>,
    poked: Condvar,
    /// A [`Report::Drawn`] waits for the UI thread, which takes the newest
    /// frame results when it hears it, so another would say nothing more.
    drawn_waiting: AtomicBool,
}

impl Shared {
    fn update(&self, change: impl FnOnce(&mut Shown)) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut shown);
        shown.pokes += 1;
        drop(shown);
        self.poked.notify_one();
    }
}

/// The UI thread's handle on a window's render thread, which stops when
/// this is dropped.
#[derive(Debug)]
pub struct RenderThread {
    shared: Arc<Shared>,
    finished: mpsc::Receiver<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl RenderThread {
    /// Starts drawing into `target`, with `background` (sRGB-encoded)
    /// shown while no scene is. Reports go to `reports`.
    pub fn start(
        target: ViewportTarget,
        background: [f64; 3],
        reports: async_channel::Sender<Report>,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared::default());
        let (done, finished) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("catchlight-editor-render".into())
            .spawn({
                let shared = Arc::clone(&shared);
                move || {
                    if let Err(why) = run(&shared, &target, background, &reports) {
                        reports.try_send(Report::Unavailable(why)).ok();
                    }
                    done.send(()).ok();
                }
            })?;
        Ok(Self {
            shared,
            finished,
            thread: Some(thread),
        })
    }

    /// Draws `scene` from now on, or the background alone.
    pub fn show(&self, scene: Option<SceneHandle>) {
        self.shared.update(|shown| {
            shown.scene = scene;
            shown.generation += 1;
        });
    }

    /// Draws `wanted` once, without the overlay, and reports it as
    /// [`Report::Exported`].
    pub fn export(&self, wanted: Wanted) {
        self.shared.update(|shown| shown.export = Some(wanted));
    }

    /// The UI thread heard a [`Report::Drawn`]: the next frame tells it
    /// again.
    pub fn drawn_heard(&self) {
        self.shared.drawn_waiting.store(false, Ordering::Release);
    }

    /// Wakes the thread to look whether the scene asked for a frame.
    pub fn poke(&self) {
        self.shared.update(|_| {});
    }
}

impl Drop for RenderThread {
    fn drop(&mut self) {
        self.shared.update(|shown| shown.stop = true);
        // A thread stuck in the driver is left behind rather than waited on.
        if self.finished.recv_timeout(STOP_TIMEOUT).is_ok()
            && let Some(thread) = self.thread.take()
        {
            thread.join().ok();
        }
    }
}

/// The device, opened on an adapter that can present to the viewport.
struct Gpu {
    context: GpuContext,
    surface: ViewportSurface,
    /// Why drawing fell to a CPU adapter, when it did.
    on_cpu: Option<String>,
}

fn open(target: &ViewportTarget) -> Result<Gpu, String> {
    let (instance, adapter) =
        pollster::block_on(GpuContext::headless_adapter()).map_err(|error| error.to_string())?;
    let surface = target
        .create_surface(&instance)
        .map_err(|error| error.to_string())?;
    // A viewport may take only one backend, or only some drivers: then any
    // adapter that presents to it draws, the CPU's last.
    let mut on_cpu = None;
    let adapter = if adapter.is_surface_supported(surface.surface()) {
        adapter
    } else {
        let presenting = |force_fallback_adapter| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(surface.surface()),
                force_fallback_adapter,
                apply_limit_buckets: false,
            }))
        };
        let presenting = presenting(false)
            .or_else(|_| presenting(true))
            .map_err(|_| {
                format!(
                    "no adapter can present to this window; {} cannot",
                    name(&adapter)
                )
            })?;
        if cpu(&presenting) && !cpu(&adapter) {
            on_cpu = Some(format!("{} cannot present to this window", name(&adapter)));
        }
        presenting
    };
    let context = pollster::block_on(GpuContext::from_adapter(instance, adapter))
        .map_err(|error| error.to_string())?;
    Ok(Gpu {
        context,
        surface,
        on_cpu,
    })
}

fn cpu(adapter: &wgpu::Adapter) -> bool {
    adapter.get_info().device_type == wgpu::DeviceType::Cpu
}

fn name(adapter: &wgpu::Adapter) -> String {
    adapter.get_info().name
}

fn run(
    shared: &Arc<Shared>,
    target: &ViewportTarget,
    background: [f64; 3],
    reports: &async_channel::Sender<Report>,
) -> Result<(), String> {
    let Gpu {
        context,
        mut surface,
        on_cpu,
    } = open(target)?;
    if let Some(why) = on_cpu {
        reports.try_send(Report::OnCpu(why)).ok();
    }
    surface
        .prepare(&context.adapter, &context.device)
        .map_err(|error| error.to_string())?;
    surface.on_stale({
        let shared = Arc::clone(shared);
        move || shared.update(|_| ())
    });
    let format = surface
        .format()
        .ok_or_else(|| "the viewport offers no format".to_owned())?;
    let mut renderer = FrameRenderer::new(&context.device, &context.queue);
    let started = Instant::now();
    let mut pacing = Pacing::default();
    let mut presented = false;
    let mut presented_model = false;
    let mut missed = false;
    let mut drawn_generation = None;
    let mut timings = Timings::new();
    let mut slept = Duration::ZERO;
    loop {
        let (scene, generation, pokes, wanted) = {
            let mut shown = shared.shown.lock().unwrap_or_else(PoisonError::into_inner);
            if shown.stop {
                return Ok(());
            }
            (
                shown.scene.clone(),
                shown.generation,
                shown.pokes,
                shown.export.take(),
            )
        };
        if let Some(wanted) = wanted {
            let rgba = export::render(&context, &mut renderer, &wanted, format);
            // Blocks rather than drop the frame on a full channel.
            reports
                .send_blocking(Report::Exported {
                    session: wanted.session,
                    size: wanted.size,
                    rgba,
                })
                .ok();
            // The viewport's next frame prepares its own scene again.
            drawn_generation = None;
            continue;
        }
        if surface.is_closed() {
            return Ok(());
        }
        let switched = drawn_generation != Some(generation);
        // A first frame the UI thread was not told of is drawn again.
        let untold = !presented || (scene.is_some() && !presented_model);
        let asked = Asked {
            scene: switched || untold || scene.as_ref().is_some_and(SceneHandle::frame_wanted),
            surface: missed || surface.is_stale(),
        };
        let now = Instant::now();
        if let Next::Wait(until) = pacing.next(asked, now) {
            let shown = shared.shown.lock().unwrap_or_else(PoisonError::into_inner);
            if shown.pokes == pokes {
                drop(
                    shared
                        .poked
                        .wait_timeout(shown, until.saturating_duration_since(now))
                        .unwrap_or_else(PoisonError::into_inner),
                );
            }
            slept += now.elapsed();
            continue;
        }

        timings.slept(std::mem::take(&mut slept));
        // Acquired before the scene is sampled, so a frame that waited for
        // the display shows the scene as it is after the wait.
        let acquiring = Instant::now();
        let frame = surface.acquire(&context.device);
        let acquired = acquiring.elapsed();
        missed = frame.is_none();

        let mut moving = false;
        let mut told = false;
        let mut scale = 1.0;
        if let Some(scene) = &scene {
            let locking = Instant::now();
            // Taken at once when the scene asked for a frame or moves.
            let (mut held, wanted) = match scene.wait_for_frame(Duration::ZERO) {
                Some(held) => {
                    let asked = !held.moving();
                    (held, asked)
                }
                None => (scene.lock(), false),
            };
            let locked = Instant::now();
            let waited = locked - locking;
            let prepared = renderer.prepare(&mut held, started.elapsed());
            moving = held.moving();
            scale = held.scale_factor();
            let results = held.frame_results();
            drop(held);
            told = scene.publish(results);
            timings.locked(waited, locked.elapsed(), wanted);
            if let Err(error) = prepared {
                tracing::warn!("preparing a frame: {error}");
            }
        }
        drawn_generation = Some(generation);

        if let Some(frame) = frame {
            let drawing = Instant::now();
            let view = frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            let (width, height) = surface.size();
            if scene.is_none() {
                clear(&context, &view, background);
            } else {
                let drawn = renderer.draw(&Target {
                    view: &view,
                    format,
                    size: [width, height],
                    scale,
                });
                if let Err(error) = drawn {
                    tracing::warn!("drawing a frame: {error}");
                }
            }
            context.queue.present(frame);
            timings.drawn(acquired, drawing.elapsed());
            // Each is told once; one that did not fit in the channel is
            // told with the next frame, which `untold` asks for.
            if !presented {
                let info = context.adapter.get_info();
                presented = reports
                    .try_send(Report::Presenting {
                        format,
                        present_mode: surface.present_mode().unwrap_or(wgpu::PresentMode::Fifo),
                        adapter: format!("{} ({:?})", info.name, info.backend),
                    })
                    .is_ok();
            }
            if !presented_model && scene.is_some() {
                presented_model = reports.try_send(Report::ModelPresented).is_ok();
            }
        }
        pacing.drawn(now, moving);
        if (pacing.continuous() || told)
            && !shared.drawn_waiting.swap(true, Ordering::AcqRel)
            && reports.try_send(Report::Drawn).is_err()
        {
            shared.drawn_waiting.store(false, Ordering::Release);
        }
    }
}

/// What the viewport shows while no scene is.
fn clear(context: &GpuContext, view: &wgpu::TextureView, [r, g, b]: [f64; 3]) {
    let mut encoder = context
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("editor viewport background"),
        });
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("editor viewport background"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    context.queue.submit(std::iter::once(encoder.finish()));
}
