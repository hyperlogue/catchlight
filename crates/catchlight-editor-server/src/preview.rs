//! Headless preview: render an already-posed puppet to a PNG.
//!
//! A render cache's slots name GPU state inside the one warm renderer, so only
//! one session's cache is live; switching the previewed session re-prepares it.

use catchlight_core::{Model, NodeId, Puppet};
use catchlight_editor_protocol::SessionId;
use catchlight_wgpu::{
    Background, Framing, PrepareOptions, RenderCache, RenderContext, RendererError, collect,
};

#[derive(Debug, thiserror::Error)]
pub enum PreviewError {
    #[error("gpu init: {0}")]
    GpuInit(#[source] RendererError),
    #[error("prepare: {0}")]
    Prepare(#[source] RendererError),
    #[error("refresh: {0}")]
    Refresh(#[source] RendererError),
    #[error("render: {0}")]
    Render(#[source] RendererError),
    #[error("png encode: {0}")]
    Encode(#[source] image::ImageError),
    #[error("puppet build failed")]
    PuppetBuild,
    #[error("renderer unavailable")]
    RendererUnavailable,
    #[error("render cache unavailable")]
    CacheUnavailable,
}

type Result<T> = std::result::Result<T, PreviewError>;

pub struct PreviewRenderer {
    ctx: RenderContext,
    cache: Option<(SessionId, RenderCache)>,
}

impl PreviewRenderer {
    /// Expensive (a device and every pipeline); create once and reuse.
    pub(super) fn new() -> Result<Self> {
        // Resized on first preview; this size only has to be legal.
        let ctx = pollster::block_on(RenderContext::new(1, 1)).map_err(PreviewError::GpuInit)?;
        Ok(Self { ctx, cache: None })
    }

    pub(super) fn max_texture_dimension(&self) -> u32 {
        self.ctx.renderer.max_texture_dimension()
    }

    /// `puppet` is posed and ticked against `model`.
    #[expect(
        clippy::too_many_arguments,
        reason = "the inputs are independent, with no type that groups them"
    )]
    pub(super) fn render_png(
        &mut self,
        session: SessionId,
        model: &Model,
        puppet: &Puppet,
        look: &Look,
        width: u32,
        height: u32,
        camera: Framing,
    ) -> Result<Vec<u8>> {
        let (pixels, w, h) =
            self.render_rgba(session, model, puppet, look, width, height, camera)?;
        let mut png = Vec::new();
        image::write_buffer_with_format(
            &mut std::io::Cursor::new(&mut png),
            &pixels,
            w,
            h,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )
        .map_err(PreviewError::Encode)?;
        Ok(png)
    }

    /// Tightly-packed straight-alpha RGBA8.
    #[expect(
        clippy::too_many_arguments,
        reason = "the inputs are independent, with no type that groups them"
    )]
    pub(super) fn render_rgba(
        &mut self,
        session: SessionId,
        model: &Model,
        puppet: &Puppet,
        look: &Look,
        width: u32,
        height: u32,
        camera: Framing,
    ) -> Result<(Vec<u8>, u32, u32)> {
        let width = width.max(1);
        let height = height.max(1);

        // A session's saved versions are models of their own.
        if !matches!(&self.cache, Some((held, cache))
            if *held == session && cache.model_identity() == model.identity())
        {
            let cache =
                RenderCache::prepare(&mut self.ctx.renderer, model, PrepareOptions::default())
                    .map_err(PreviewError::Prepare)?;
            self.cache = Some((session, cache));
        }
        let Some((_, cache)) = self.cache.as_mut() else {
            return Err(PreviewError::CacheUnavailable);
        };

        cache
            .refresh(&mut self.ctx.renderer, model, puppet)
            .map_err(PreviewError::Refresh)?;
        let mut render_list = collect(cache, puppet);
        if let Some(keep) = &look.keep {
            cache.retain_part_colors(&mut render_list, |id| keep.contains(id));
        }

        let pixels = self
            .ctx
            .render_straight_rgba(&render_list, camera, width, height, look.background)
            .map_err(PreviewError::Render)?;
        Ok((pixels, width, height))
    }
}

/// How a preview draws its puppet.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub background: Background,
    /// Draw only these parts; masks still clip them.
    pub keep: Option<Vec<NodeId>>,
}
