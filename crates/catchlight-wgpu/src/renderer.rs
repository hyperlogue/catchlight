//! Draws a `RenderList` into a frame the renderer owns, or into a
//! caller-supplied command encoder.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;

mod blend;
mod bounds;
mod deform;
mod frame;
mod geometry;
mod paint;
mod pass;
mod pipelines;
mod plan;
mod scene;
mod table;
mod targets;
#[cfg(test)]
mod tests;
mod textures;

use bounds::{Aabb2, ScreenBounds, ScreenRect};
use deform::Deforms;
use geometry::Geometry;
use plan::Plan;
use table::Tables;
pub use {
    deform::DeformSet,
    frame::{Frame, Recorded, Submission},
    geometry::MeshSource,
    pipelines::{PipelineOptions, Pipelines, StencilMode},
    scene::{BlurMode, BlurTier, SceneInstance, SceneItem, SceneRenderer, SceneStats},
    targets::{FrameTargets, RenderTarget},
    textures::Upload,
};

/// A mesh the renderer refuses. A model's own meshes are validated on load,
/// so a rebuild meeting one skips the part rather than failing.
#[derive(Debug, Clone, Copy, Error)]
pub enum MeshError {
    #[error("mesh {mesh_id}: vertices.len() ({vertices}) != uvs.len() ({uvs})")]
    VertexUvMismatch {
        mesh_id: u32,
        vertices: usize,
        uvs: usize,
    },

    #[error("mesh {mesh_id}: index {index} out of bounds ({vertices} vertices)")]
    IndexOutOfBounds {
        mesh_id: u32,
        index: u32,
        vertices: usize,
    },
}

#[derive(Debug, Error)]
pub enum RendererError {
    #[error("invalid scene pass: {0}")]
    Scene(String),
    #[error("texture dimensions {width}x{height} are outside the supported range 1..={limit}")]
    TextureDimensionsOutOfRange { width: u32, height: u32, limit: u32 },

    #[error("texture {width}x{height} RGBA8 byte length overflows the host address space")]
    TextureByteLengthOverflow { width: u32, height: u32 },

    #[error(
        "texture {width}x{height} RGBA8 byte length mismatch: expected {expected}, got {actual}"
    )]
    TextureByteLengthMismatch {
        width: u32,
        height: u32,
        expected: usize,
        actual: usize,
    },

    #[error("this submission token was made by a different renderer")]
    ForeignSubmission,

    #[error("this deform set was issued by a different renderer")]
    ForeignDeformSet,

    #[error("preparing a model's textures: {0}")]
    Texture(catchlight_core::TextureError),

    #[error("preparing a model's textures: {0}")]
    LoadLimit(catchlight_core::LoadLimitError),

    #[error("the surface has no format or alpha mode in common with the adapter")]
    SurfaceUnsupported,

    #[error("no usable GPU adapter: {0}")]
    Adapter(wgpu::RequestAdapterError),

    #[error("requesting the GPU device: {0}")]
    Device(wgpu::RequestDeviceError),

    #[error("a {width}x{height} texture cannot be read back")]
    ReadbackSize { width: u32, height: u32 },

    #[error("a {0:?} texture cannot be read back as RGBA8")]
    ReadbackFormat(wgpu::TextureFormat),

    #[error("mapping the readback buffer: {0}")]
    ReadbackMap(wgpu::BufferAsyncError),

    #[error("reading the mapped readback buffer: {0}")]
    ReadbackRange(wgpu::MapRangeError),

    #[error("the device dropped the readback before it completed")]
    ReadbackAbandoned,

    #[error("waiting for the GPU: {0}")]
    Poll(wgpu::PollError),
}

// By hand rather than `#[from]`, which would also report the wrapped error
// as the source that the message already prints.
macro_rules! from_wrapped {
    ($($source:ty => $variant:ident),* $(,)?) => {
        $(impl From<$source> for RendererError {
            fn from(error: $source) -> Self {
                Self::$variant(error)
            }
        })*
    };
}

from_wrapped! {
    catchlight_core::TextureError => Texture,
    catchlight_core::LoadLimitError => LoadLimit,
    wgpu::RequestAdapterError => Adapter,
    wgpu::RequestDeviceError => Device,
    wgpu::BufferAsyncError => ReadbackMap,
    wgpu::MapRangeError => ReadbackRange,
    wgpu::PollError => Poll,
}

pub type RendererResult<T> = Result<T, RendererError>;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RenderStats {
    pub drawn_parts: u32,
    pub drawn_composites: u32,
    pub skipped_missing_mesh: u32,
    /// Counts visible parts only; offscreen parts are culled first.
    pub skipped_missing_texture: u32,
    pub skipped_missing_mask_mesh: u32,
    pub skipped_missing_mask_texture: u32,
    pub texture_binds: u32,
    pub pipeline_swaps: u32,
    /// Includes passes that only write masks or clear.
    pub render_passes: u32,
    /// Neighbouring parts that share a texture and blend draw together.
    pub total_draw_calls: u32,
    pub table_bytes_uploaded: u64,
    /// Zero when every resident deform generation already matched.
    pub deform_bytes_uploaded: u64,
    /// The most composites drawn into textures of their own at once.
    pub composite_slots_used: u32,
}

/// What a frame asked of the device beside drawing, reset at every frame
/// entry.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FrameStats {
    /// Excludes [`Recorded::submit`]. One per batch of texture uploads that
    /// generated mips, so a rebuild adds at most one.
    pub queue_submits: u32,
    pub queue_writes: u32,
    /// Coalesced runs of changed meshes used by this view.
    pub deform_buffer_writes: u32,
    /// Buffers replaced by larger ones.
    pub buffer_reallocs: u32,
}

static NEXT_RENDERER_ID: AtomicU64 = AtomicU64::new(0);

pub struct WgpuRenderer {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    shared: Arc<Pipelines>,
    id: u64,
    geometry: Geometry,
    deforms: Deforms,
    /// By slot, bound with the sampler.
    textures: Vec<Option<wgpu::BindGroup>>,
    tables: Tables,
    /// Of the list recorded last.
    plan: Plan,
    view_proj: glam::Mat4,
    frame_stats: FrameStats,
    /// None without `Features::TIMESTAMP_QUERY`; CPU `tracing` spans only.
    #[cfg(feature = "gpu-profiling")]
    gpu_profiler: Option<wgpu_profiler::GpuProfiler>,
}

impl std::fmt::Debug for WgpuRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WgpuRenderer")
            .field("id", &self.id)
            .field("surface_format", &self.shared.surface_format)
            .field("meshes", &self.live_mesh_slots())
            .field("textures", &self.live_texture_slots())
            .finish_non_exhaustive()
    }
}

impl WgpuRenderer {
    /// Builds default-option pipelines. Prefer `from_pipelines` to share
    /// pipelines across renderers; each `Pipelines::new` compiles every
    /// pipeline again.
    #[must_use]
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        // `Arc`, not `Rc`: catchlight-bevy needs `Pipelines` Send + Sync, which it
        // lacks only on wasm32 with wgpu's `webgl` feature.
        #[allow(
            clippy::arc_with_non_send_sync,
            reason = "fires only on wasm32, where wgpu types are not Send"
        )]
        let shared = Arc::new(Pipelines::new(
            &device,
            surface_format,
            PipelineOptions::default(),
        ));
        Self::from_pipelines(device, queue, shared)
    }

    pub fn from_pipelines(
        device: wgpu::Device,
        queue: wgpu::Queue,
        shared: Arc<Pipelines>,
    ) -> Self {
        #[cfg(feature = "gpu-profiling")]
        let gpu_profiler = if device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            wgpu_profiler::GpuProfiler::new(&device, wgpu_profiler::GpuProfilerSettings::default())
                .map_err(|e| {
                    tracing::warn!("GpuProfiler::new failed: {e}; GPU timestamps disabled");
                    e
                })
                .ok()
        } else {
            None
        };

        Self {
            id: NEXT_RENDERER_ID.fetch_add(1, Ordering::Relaxed),
            geometry: Geometry::empty(&device),
            deforms: Deforms::new(&device),
            textures: Vec::new(),
            tables: Tables::new(&device, &shared, 2),
            plan: Plan::default(),
            view_proj: glam::Mat4::IDENTITY,
            frame_stats: FrameStats::default(),
            #[cfg(feature = "gpu-profiling")]
            gpu_profiler,
            device,
            queue,
            shared,
        }
    }

    pub const fn pipelines(&self) -> &Arc<Pipelines> {
        &self.shared
    }

    /// Reset at each frame entry; read it after the render call returns.
    pub const fn frame_stats(&self) -> FrameStats {
        self.frame_stats
    }

    /// Of the frames recorded from now on.
    pub const fn update_camera(&mut self, view_proj: glam::Mat4) {
        self.view_proj = view_proj;
    }
}
