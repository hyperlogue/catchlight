//! The GPU a page draws on: [`Gpu`], one device shared by every canvas and
//! player in the tab, since GPU resources do not cross devices.
//!
//! WebGL2 is tried from a *second* `Instance`, of a backend of our own. There
//! the adapter *is* the first canvas's context, so that canvas is held for the
//! tab's life.

use std::cell::OnceCell;
use std::rc::Rc;
use std::sync::Arc;

use catchlight_wgpu::{GpuContext, PipelineOptions, Pipelines};
use wasm_bindgen::prelude::*;

use crate::viewport::{GlStage, SurfaceBlit};

/// Shown verbatim when a tab cannot draw; the browser smoke test asserts it.
pub const NEEDS_WEBGPU_OR_WEBGL2: &str = "catchlight needs WebGPU or WebGL2 to draw and this browser \
     offered neither; use a current Chrome, Edge, Safari or Firefox";

#[wasm_bindgen]
pub struct Gpu {
    pub(crate) context: GpuContext,
    /// The device's canvas, surface and frame loop on WebGL2; `None` on WebGPU.
    /// Held for the tab's life: dropping the element would take the device.
    pub(crate) gl: Option<Rc<GlStage>>,
    /// WebGPU's, made with the first viewport; the WebGL2 tier holds its own.
    blit: OnceCell<Rc<SurfaceBlit>>,
    /// For every player of the tab.
    pipelines: OnceCell<Arc<Pipelines>>,
}

impl std::fmt::Debug for Gpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gpu")
            .field("webgl2", &self.gl.is_some())
            .finish_non_exhaustive()
    }
}

#[wasm_bindgen]
impl Gpu {
    /// Request an adapter and device: WebGPU first, then WebGL2 from a second
    /// instance. `canvas` is the first viewport's; WebGL2 needs it because its
    /// adapter is that canvas's context.
    pub async fn acquire(canvas: web_sys::HtmlCanvasElement) -> Result<Self, JsValue> {
        console_error_panic_hook::set_once();

        let webgpu = match Self::request_webgpu(&canvas).await {
            Ok(gpu) => return Ok(gpu),
            Err(message) => message,
        };
        Self::request_gl(canvas, &webgpu).await
    }

    /// `"webgpu"` or `"webgl2"`, for status lines and bug reports; nothing above
    /// this crate may branch on it.
    #[must_use]
    pub fn tier(&self) -> String {
        match self.gl {
            Some(_) => "webgl2".to_string(),
            None => "webgpu".to_string(),
        }
    }

    /// The largest surface this device will configure, in device pixels per
    /// axis. A canvas above it goes black with no other symptom.
    #[wasm_bindgen(js_name = maxSize)]
    #[must_use]
    pub fn max_size(&self) -> u32 {
        self.context.device.limits().max_texture_dimension_2d
    }
}

impl Gpu {
    async fn request_webgpu(canvas: &web_sys::HtmlCanvasElement) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = request_adapter(&instance, None).await?;
        let context = request_device(instance, adapter).await?;
        let gpu = Self::of(context, None);
        // Only to learn the format. A canvas that refuses a surface does so
        // again when it is drawn on, and is told of then.
        if let Ok(surface) = gpu.surface_for(canvas.clone())
            && let Some(format) = gpu.context.render_format(&surface)
        {
            gpu.pipelines(format);
        }
        Ok(gpu)
    }

    const fn of(context: GpuContext, gl: Option<Rc<GlStage>>) -> Self {
        Self {
            context,
            gl,
            blit: OnceCell::new(),
            pipelines: OnceCell::new(),
        }
    }

    /// Phase two: WebGL2, whose adapter is `canvas`'s context, so the surface
    /// exists before the adapter and is the only one this device presents to.
    async fn request_gl(canvas: web_sys::HtmlCanvasElement, webgpu: &str) -> Result<Self, JsValue> {
        let unavailable = |gl: String| {
            JsValue::from_str(&format!(
                "{NEEDS_WEBGPU_OR_WEBGL2} (WebGPU: {webgpu}. WebGL2: {gl})"
            ))
        };
        let instance = catchlight_webgl::instance(canvas.clone()).map_err(unavailable)?;
        // A disposed canvas still returns its lost context.
        if GlStage::canvas_context(&canvas).is_some_and(|gl| gl.is_context_lost()) {
            return Err("WebGL2 context lost. Create the player with a fresh canvas".into());
        }
        let surface = canvas_surface(&instance, canvas.clone()).map_err(unavailable)?;
        let adapter = request_adapter(&instance, Some(&surface))
            .await
            .map_err(unavailable)?;
        let context = request_device(instance, adapter)
            .await
            .map_err(unavailable)?;
        let (width, height) = crate::viewport::fit_device(
            (canvas.width(), canvas.height()),
            context.device.limits().max_texture_dimension_2d,
        );
        let surface = context
            .configure_surface(surface, width, height)
            .map_err(|e| unavailable(e.to_string()))?;
        let stage = GlStage::new(canvas, surface, &context.device);
        let format = stage.render_format();
        let gpu = Self::of(context, Some(Rc::new(stage)));
        gpu.pipelines(format);
        Ok(gpu)
    }

    /// Made while the device is acquired, so that the browser compiles the
    /// usual ones while the page reads a model.
    pub(crate) fn pipelines(&self, format: wgpu::TextureFormat) -> Arc<Pipelines> {
        // `Arc` because that is what a renderer shares pipelines through; on
        // wasm there is one thread and nothing to send, exactly as in
        // `WgpuRenderer::new`.
        #[allow(
            clippy::arc_with_non_send_sync,
            reason = "fires only on wasm32, where wgpu types are not Send"
        )]
        let build = || {
            let options = PipelineOptions::default();
            let pipelines = Pipelines::new(&self.context.device, format, options);
            pipelines.build_usual();
            Arc::new(pipelines)
        };
        self.pipelines.get_or_init(build).clone()
    }

    /// What canvases are rendered in, known once the first was asked. `None`
    /// when it refused.
    pub(crate) fn render_format(&self) -> Option<wgpu::TextureFormat> {
        Some(self.pipelines.get()?.surface_format)
    }

    /// The passes that read a frame rendered in `format`, which every canvas
    /// of the tab shares.
    pub(crate) fn blit(&self, format: wgpu::TextureFormat) -> Rc<SurfaceBlit> {
        match &self.gl {
            Some(stage) => stage.blit(),
            None => self
                .blit
                .get_or_init(|| Rc::new(SurfaceBlit::new(&self.context.device, format)))
                .clone(),
        }
    }

    /// A surface for `canvas`. **WebGPU only**: the GL tier's one surface is made
    /// during acquisition.
    pub(crate) fn surface_for(
        &self,
        canvas: web_sys::HtmlCanvasElement,
    ) -> Result<wgpu::Surface<'static>, String> {
        canvas_surface(&self.context.instance, canvas)
    }
}

fn canvas_surface(
    instance: &wgpu::Instance,
    canvas: web_sys::HtmlCanvasElement,
) -> Result<wgpu::Surface<'static>, String> {
    instance
        .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
        .map_err(|e| format!("no surface for the canvas ({e})"))
}

async fn request_adapter(
    instance: &wgpu::Instance,
    compatible_surface: Option<&wgpu::Surface<'static>>,
) -> Result<wgpu::Adapter, String> {
    instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            compatible_surface,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        })
        .await
        .map_err(|e| format!("no adapter ({e})"))
}

async fn request_device(
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
) -> Result<GpuContext, String> {
    let context = GpuContext::from_adapter(instance, adapter)
        .await
        .map_err(|e| format!("adapter gave no device ({e})"))?;
    // wgpu sets `onuncapturederror`, which iOS Safari never calls; only
    // listeners hear the event there. wgpu's handler also panics on a
    // `GPUInternalError`.
    if let Some(device) = context.device.as_webgpu() {
        log_uncaptured_errors(device);
    }
    // A lost device raises no error: every call after it silently does nothing.
    context.device.set_device_lost_callback(|reason, message| {
        if reason == wgpu::DeviceLostReason::Destroyed {
            return;
        }
        web_sys::console::error_1(&JsValue::from_str(&format!(
            "catchlight: the GPU device was lost ({reason:?}): {message}"
        )));
    });
    Ok(context)
}

/// Logs every error the device raises outside an error scope, of any class,
/// with the class named: a pipeline that fails to build only invalidates the
/// frames that use it, so this is the one place the cause appears. Each
/// message is logged once by its first line, which names the failure; the
/// lines after it vary: a broken pipeline repeats its error every frame.
fn log_uncaptured_errors(device: &wgpu::webgpu::GpuDevice) {
    let mut logged = Vec::new();
    let log = Closure::<dyn FnMut(JsValue)>::new(move |event: JsValue| {
        let error = js_sys::Reflect::get(&event, &"error".into()).unwrap_or(event);
        let class = js_sys::Reflect::get(&error, &"constructor".into())
            .and_then(|c| js_sys::Reflect::get(&c, &"name".into()))
            .ok()
            .and_then(|n| n.as_string())
            .unwrap_or_else(|| "GPUError".to_string());
        let message = js_sys::Reflect::get(&error, &"message".into())
            .ok()
            .and_then(|m| m.as_string())
            .unwrap_or_default();
        let line = format!("{class}: {}", message.lines().next().unwrap_or_default());
        if logged.len() >= 64 || logged.contains(&line) {
            return;
        }
        logged.push(line);
        web_sys::console::error_1(&JsValue::from_str(&format!(
            "catchlight: WebGPU {class}: {message}"
        )));
    });
    let target: &web_sys::EventTarget = device.unchecked_ref();
    // The device lives for the tab, so the listener does too.
    let _ =
        target.add_event_listener_with_callback("uncapturederror", log.as_ref().unchecked_ref());
    log.forget();
}
