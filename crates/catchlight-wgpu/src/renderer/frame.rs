//! Frames, and the submits they belong to.

use super::blend::reads_behind;
use super::paint::Painter;
use super::{
    FrameStats, FrameTargets, RenderStats, RenderTarget, RendererError, RendererResult,
    WgpuRenderer,
};
use crate::collect::RenderList;
use glam::Vec2;

impl RenderList {
    /// Whether any blend needs a [copyable target](RenderTarget::copyable)
    /// to read the pixels behind it.
    #[must_use]
    pub fn needs_copyable_target(&self) -> bool {
        self.drawables().any(|d| reads_behind(d.blend_mode()))
    }
}

/// One host-owned submit's worth of views for [`WgpuRenderer::render_into`].
/// Uploads land before the whole submit, so each view keeps clear of what the
/// earlier ones uploaded. Make a fresh one per submit: two over one submit
/// overwrite each other (hence not `Clone`).
#[derive(Debug)]
pub struct Submission {
    /// A token spent on another renderer is refused.
    renderer: u64,
    views: u32,
}

impl Submission {
    #[doc(hidden)]
    #[must_use]
    pub const fn views_issued(&self) -> u32 {
        self.views
    }
}

/// A frame the renderer owns end to end: it made the encoder, and it will
/// make the submit.
///
/// Recording is the one thing a `Frame` does, and it does it once:
/// [`Self::render`] takes `self` by value and hands back a [`Recorded`].
#[must_use = "a frame draws nothing until render() records it"]
#[derive(Debug)]
pub struct Frame<'r> {
    renderer: &'r mut WgpuRenderer,
    encoder: wgpu::CommandEncoder,
}

impl<'r> Frame<'r> {
    /// Record a presentation blit or readback after a separately submitted scene.
    pub fn presentation(self) -> Recorded<'r> {
        Recorded {
            renderer: self.renderer,
            encoder: Some(self.encoder),
            stats: RenderStats::default(),
        }
    }

    pub fn render(
        mut self,
        lists: &[&RenderList],
        target: RenderTarget<'_>,
        targets: &mut FrameTargets,
        clear_color: Option<wgpu::Color>,
    ) -> Recorded<'r> {
        let encoder = &mut self.encoder;
        let stats = self
            .renderer
            .record_frame(true, lists, encoder, target, targets, clear_color);
        Recorded {
            renderer: self.renderer,
            encoder: Some(self.encoder),
            stats,
        }
    }
}

/// A recorded frame, waiting for its submit. Add caller work through
/// [`Self::encoder`].
#[must_use = "a recorded frame reaches the queue only through submit()"]
#[derive(Debug)]
pub struct Recorded<'r> {
    renderer: &'r mut WgpuRenderer,
    encoder: Option<wgpu::CommandEncoder>,
    stats: RenderStats,
}

impl Recorded<'_> {
    pub fn encoder(&mut self) -> &mut wgpu::CommandEncoder {
        // A live `Recorded` always has one; the fallback only satisfies the type.
        self.encoder.get_or_insert_with(|| {
            self.renderer
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("catchlight frame"),
                })
        })
    }

    #[must_use]
    pub const fn stats(&self) -> RenderStats {
        self.stats
    }

    /// Resolves timer queries into this encoder before submitting, then closes
    /// the profiler frame.
    pub fn submit(mut self) -> wgpu::SubmissionIndex {
        let mut encoder = self.encoder.take();
        if let Some(encoder) = encoder.as_mut() {
            self.renderer.resolve_gpu_queries(encoder);
        }
        let index = self
            .renderer
            .queue
            .submit(encoder.map(wgpu::CommandEncoder::finish));
        self.renderer.end_gpu_frame();
        index
    }
}

impl Drop for Recorded<'_> {
    fn drop(&mut self) {
        if self.encoder.is_some() {
            // Once per process: a caller that drops one frame drops every frame.
            static DROPPED_WARNED: std::sync::Once = std::sync::Once::new();
            DROPPED_WARNED.call_once(|| {
                tracing::warn!(
                    "a recorded catchlight frame was dropped without submit(); \
                     nothing it drew reached the queue",
                );
            });
        }
    }
}

impl WgpuRenderer {
    /// Hosts that own the submit use [`Self::render_into`].
    pub fn frame(&mut self) -> Frame<'_> {
        let encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("catchlight frame"),
            });
        Frame {
            renderer: self,
            encoder,
        }
    }

    /// Make a fresh one per submit; see [`Submission`].
    pub const fn submission(&self) -> Submission {
        Submission {
            renderer: self.id,
            views: 0,
        }
    }

    /// Record into a caller-owned encoder (catchlight-bevy's render graph).
    /// Errors without recording when `submission` came from another renderer.
    pub fn render_into(
        &mut self,
        submission: &mut Submission,
        lists: &[&RenderList],
        encoder: &mut wgpu::CommandEncoder,
        target: RenderTarget<'_>,
        targets: &mut FrameTargets,
        clear_color: Option<wgpu::Color>,
    ) -> RendererResult<RenderStats> {
        if submission.renderer != self.id {
            return Err(RendererError::ForeignSubmission);
        }
        let first = submission.views == 0;
        submission.views += 1;
        Ok(self.record_frame(first, lists, encoder, target, targets, clear_color))
    }

    /// Draws `lists` one over the other. `first` starts a submit; what later
    /// frames of it upload goes after what this one does.
    pub(super) fn record_frame(
        &mut self,
        first: bool,
        lists: &[&RenderList],
        encoder: &mut wgpu::CommandEncoder,
        target: RenderTarget<'_>,
        targets: &mut FrameTargets,
        clear_color: Option<wgpu::Color>,
    ) -> RenderStats {
        let span = tracing::trace_span!(
            "render_lists",
            puppets = lists.len(),
            drawn_parts = tracing::field::Empty
        );
        let _entered = span.enter();
        #[cfg(feature = "gpu-profiling")]
        let gpu_query = self
            .gpu_profiler
            .as_ref()
            .map(|p| p.begin_query("render_list", encoder));

        self.frame_stats = FrameStats::default();
        let mut stats = RenderStats::default();
        if first {
            self.tables.restart();
        }
        let mut canvas = targets.canvas(&self.shared, &self.device, target, clear_color);
        let viewport = canvas.viewport;
        let size = Vec2::new(viewport.width as f32, viewport.height as f32);
        let reads = canvas.texture.is_some();
        if !reads && lists.iter().any(|list| list.needs_copyable_target()) {
            // Once per process: such a host does so every frame.
            static FALLBACK_WARNED: std::sync::Once = std::sync::Once::new();
            FALLBACK_WARNED.call_once(|| {
                tracing::warn!(
                    "the render target cannot be copied; Overlay, ColorBurn and \
                     LinearBurn draw as Normal",
                );
            });
        }
        for list in lists {
            self.plan(list, size, reads, &mut stats);
            Painter::new(self, encoder, targets, &mut stats).paint_list(&mut canvas);
        }
        if matches!(canvas.load, wgpu::LoadOp::Clear(_)) {
            self.begin_pass(encoder, &mut stats, &mut canvas);
        }
        stats.composite_slots_used = targets.slots_used() as u32;

        #[cfg(feature = "gpu-profiling")]
        if let (Some(profiler), Some(query)) = (self.gpu_profiler.as_ref(), gpu_query) {
            profiler.end_query(encoder, query);
        }
        let (writes, bytes) = self.deforms.upload(&self.queue);
        stats.deform_bytes_uploaded = bytes;
        stats.table_bytes_uploaded = self.tables.upload(&self.queue);
        self.frame_stats.deform_buffer_writes = writes;
        self.frame_stats.queue_writes = writes + u32::from(stats.table_bytes_uploaded > 0);
        span.record("drawn_parts", stats.drawn_parts);
        stats
    }
}

#[cfg(feature = "gpu-profiling")]
impl WgpuRenderer {
    /// Must run while the encoder is open and before it is submitted; pair
    /// with `end_gpu_frame` after. [`Recorded::submit`] does both itself.
    pub fn resolve_gpu_queries(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(profiler) = self.gpu_profiler.as_mut() {
            profiler.resolve_queries(encoder);
        }
    }

    /// Must run after the submit carrying `resolve_gpu_queries`: it maps the
    /// read buffer, and a submit still writing a mapped buffer fails validation.
    pub fn end_gpu_frame(&mut self) {
        if let Some(profiler) = self.gpu_profiler.as_mut()
            && let Err(e) = profiler.end_frame()
        {
            tracing::warn!("wgpu_profiler::end_frame: {e}");
        }
    }

    /// `None` when timestamp queries are unsupported or no frame completed yet.
    pub fn process_gpu_frame(&mut self) -> Option<Vec<wgpu_profiler::GpuTimerQueryResult>> {
        let profiler = self.gpu_profiler.as_mut()?;
        let period = self.queue.get_timestamp_period();
        profiler.process_finished_frame(period)
    }
}

#[cfg(not(feature = "gpu-profiling"))]
impl WgpuRenderer {
    /// A host can use the same submit sequence with GPU profiling disabled.
    pub const fn resolve_gpu_queries(&mut self, _: &mut wgpu::CommandEncoder) {}

    /// Ends a frame without GPU queries.
    pub const fn end_gpu_frame(&mut self) {}
}
