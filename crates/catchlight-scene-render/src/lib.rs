//! The GPU boundary of a resolved cast. Playback and editor views remain CPU-only.
use catchlight_extension_scene::Error;
use catchlight_player::composition::Composition;
type Result<T> = std::result::Result<T, Error>;

pub trait RenderComposition {
    fn sources(&self) -> Vec<catchlight_wgpu::SceneInstance<'_>>;
    fn prepare(&self, renderer: &mut catchlight_wgpu::SceneRenderer) -> Result<()>;
    fn render(
        &self,
        renderer: &mut catchlight_wgpu::SceneRenderer,
        target: catchlight_wgpu::RenderTarget<'_>,
        height: u32,
        clear: wgpu::Color,
    ) -> Result<catchlight_wgpu::SceneStats>;
}

impl RenderComposition for Composition {
    fn sources(&self) -> Vec<catchlight_wgpu::SceneInstance<'_>> {
        self.instances()
            .map(|(p, routes)| catchlight_wgpu::SceneInstance {
                model: p.model(),
                puppet: p.puppet(),
                routes,
            })
            .collect()
    }
    fn prepare(&self, renderer: &mut catchlight_wgpu::SceneRenderer) -> Result<()> {
        renderer
            .prepare(&self.sources())
            .map_err(|e| Error(e.to_string()))
    }
    fn render(
        &self,
        renderer: &mut catchlight_wgpu::SceneRenderer,
        target: catchlight_wgpu::RenderTarget<'_>,
        height: u32,
        clear: wgpu::Color,
    ) -> Result<catchlight_wgpu::SceneStats> {
        let camera = self.view.camera();
        let items = self
            .contributions()
            .iter()
            .map(|c| {
                let effect = self.effects(c.plane, height as f32)?;
                Ok(catchlight_wgpu::SceneItem {
                    plane: c.plane,
                    offset: effect.offset,
                    // The shared view already includes the reference magnification.
                    scale: effect.scale / (1. + camera.dolly),
                    sigma: effect.sigma,
                    blend_mode: c.blend_mode,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        renderer
            .render(
                &self.sources(),
                &items,
                catchlight_wgpu::Framing {
                    center: camera.center,
                    height: camera.effective_height(),
                },
                target,
                clear,
            )
            .map_err(|e| Error(e.to_string()))
    }
}
