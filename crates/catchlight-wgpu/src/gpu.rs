//! Finding a GPU: [`GpuContext`] holds the instance, adapter, device and
//! queue together, so a host can configure further surfaces on the same
//! device.

use crate::{RendererError, RendererResult};

/// Features requested only where the adapter has them.
const OPTIONAL_FEATURES: wgpu::Features = wgpu::Features::ADDRESS_MODE_CLAMP_TO_BORDER;

#[derive(Debug, Clone)]
pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl GpuContext {
    /// `Backends::PRIMARY`, not `all()`: the workspace-unified `webgl`
    /// feature enables GL, which panics initializing EGL headless.
    pub async fn headless() -> RendererResult<Self> {
        let (instance, adapter) = Self::headless_adapter().await?;
        Self::from_adapter(instance, adapter).await
    }

    /// The instance and adapter [`Self::headless`] opens its device on, for
    /// a host that opens the device itself with
    /// [`Self::device_descriptor`].
    pub async fn headless_adapter() -> RendererResult<(wgpu::Instance, wgpu::Adapter)> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            flags: Default::default(),
            memory_budget_thresholds: Default::default(),
            backend_options: Default::default(),
            display: None,
        });
        // `HighPerformance` makes a hardware adapter win over lavapipe when
        // both are present.
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await?;
        Ok((instance, adapter))
    }

    /// An adapter that can present to `surface`, with `surface` configured on
    /// its device.
    pub async fn with_surface(
        instance: wgpu::Instance,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) -> RendererResult<(Self, SurfaceContext)> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::default(),
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await?;
        let gpu = Self::from_adapter(instance, adapter).await?;
        let surface = gpu.configure_surface(surface, width, height)?;
        Ok((gpu, surface))
    }

    /// Opens a device on an adapter the host chose itself.
    pub async fn from_adapter(
        instance: wgpu::Instance,
        adapter: wgpu::Adapter,
    ) -> RendererResult<Self> {
        let (device, queue) = adapter
            .request_device(&Self::device_descriptor(&adapter))
            .await?;
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
        })
    }

    /// What the renderer needs of a device on `adapter`.
    #[must_use]
    pub fn device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
        wgpu::DeviceDescriptor {
            label: None,
            required_features: adapter.features() & OPTIONAL_FEATURES,
            // Mobile Safari reports no compute limits, so
            // `Limits::default()` fails.
            required_limits: adapter.limits(),
            memory_hints: Default::default(),
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::default(),
        }
    }

    /// Renders through an sRGB view: shaders work in linear space, so a
    /// non-sRGB target would skip the gamma encode on present. Every canvas
    /// of a host goes through one context; a device per canvas could not
    /// share textures.
    pub fn configure_surface(
        &self,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) -> RendererResult<SurfaceContext> {
        let caps = surface.get_capabilities(&self.adapter);
        let (Some(surface_format), Some(&first_alpha)) =
            (preferred_format(&caps), caps.alpha_modes.first())
        else {
            return Err(RendererError::SurfaceUnsupported);
        };
        let render_format = surface_format.add_srgb_suffix();
        let view_formats = if render_format == surface_format {
            Vec::new()
        } else {
            vec![render_format]
        };

        // The frame clear writes alpha 1.0, so Opaque lets the compositor skip
        // blending against the page.
        let alpha_mode = caps
            .alpha_modes
            .iter()
            .copied()
            .find(|m| *m == wgpu::CompositeAlphaMode::Opaque)
            .unwrap_or(first_alpha);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: width.max(1),
            height: height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode,
            view_formats,
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&self.device, &config);

        Ok(SurfaceContext {
            surface,
            config,
            surface_format,
            render_format,
        })
    }

    /// What [`Self::configure_surface`] would have `surface` rendered in.
    #[must_use]
    pub fn render_format(&self, surface: &wgpu::Surface<'_>) -> Option<wgpu::TextureFormat> {
        let format = preferred_format(&surface.get_capabilities(&self.adapter))?;
        Some(format.add_srgb_suffix())
    }
}

/// An sRGB format, or one with an sRGB view: WebGPU canvases advertise only
/// non-sRGB formats.
fn preferred_format(caps: &wgpu::SurfaceCapabilities) -> Option<wgpu::TextureFormat> {
    let formats = || caps.formats.iter().copied();
    formats()
        .find(wgpu::TextureFormat::is_srgb)
        .or_else(|| formats().find(|f| f.add_srgb_suffix() != *f))
        .or_else(|| formats().next())
}

#[derive(Debug)]
pub struct SurfaceContext {
    pub surface: wgpu::Surface<'static>,
    pub config: wgpu::SurfaceConfiguration,
    pub surface_format: wgpu::TextureFormat,
    pub render_format: wgpu::TextureFormat,
}

impl SurfaceContext {
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.config.width = width.max(1);
        self.config.height = height.max(1);
        self.surface.configure(device, &self.config);
    }

    pub fn reconfigure(&self, device: &wgpu::Device) {
        self.surface.configure(device, &self.config);
    }

    pub fn acquire(&self) -> Acquired {
        use wgpu::CurrentSurfaceTexture as Current;
        match self.surface.get_current_texture() {
            Current::Success(frame) | Current::Suboptimal(frame) => {
                let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
                    format: Some(self.render_format),
                    ..Default::default()
                });
                Acquired::Frame { frame, view }
            }
            Current::Timeout | Current::Occluded | Current::Validation => Acquired::Skip,
            Current::Outdated | Current::Lost => Acquired::Reconfigure,
        }
    }
}

/// What [`SurfaceContext::acquire`] found.
#[derive(Debug)]
pub enum Acquired {
    /// Draw through `view` (in `render_format`), then present `frame`.
    Frame {
        frame: wgpu::SurfaceTexture,
        view: wgpu::TextureView,
    },
    /// The surface timed out or its window is hidden: draw nothing this
    /// frame and try again on the next.
    Skip,
    /// The surface no longer matches its window:
    /// [`SurfaceContext::reconfigure`] it before the next attempt.
    Reconfigure,
}
