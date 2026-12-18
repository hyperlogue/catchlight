use crate::config::{Config, Frame, FramePuppet, ModelSpec, Thresholds, default_models};
use crate::diff::{Metrics, diff_images};
use crate::render::{
    CLEAR_COLOR, CachedModel, RenderContext, camera_matrix, prepare_puppet, render_one_to_rgba,
};
use crate::{baseline_path, baselines_root, failures_root, repo_root};
use anyhow::{Context, Result, anyhow};
use catchlight_wgpu::{
    FrameTargets, GpuContext, PipelineOptions, Pipelines, RenderTarget, StencilMode, WgpuRenderer,
    read_texture_to_rgba,
};
use image::RgbaImage;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// One device per process, never destroyed: NVIDIA's Vulkan driver can hang
/// in `vkDestroyDevice` while other threads are inside the driver.
pub fn shared_context() -> Result<(wgpu::Device, wgpu::Queue)> {
    static CONTEXT: Mutex<Option<(wgpu::Device, wgpu::Queue)>> = Mutex::new(None);
    let mut context = CONTEXT
        .lock()
        .map_err(|_| anyhow!("shared context lock poisoned"))?;
    if let Some(context) = context.as_ref() {
        return Ok(context.clone());
    }
    let gpu =
        pollster::block_on(GpuContext::headless()).map_err(|e| anyhow!("no headless GPU: {e}"))?;
    Ok(context.insert((gpu.device, gpu.queue)).clone())
}

/// `CATCHLIGHT_DISABLE_STENCIL=1` renders the matrix through the alpha-discard
/// mask path that GL devices take.
fn pipeline_options() -> PipelineOptions {
    let stencil_off = std::env::var("CATCHLIGHT_DISABLE_STENCIL")
        .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    PipelineOptions {
        stencil: if stencil_off {
            StencilMode::Off
        } else {
            StencilMode::Auto
        },
    }
}

/// Renders are serialized through `inner`: `WgpuRenderer`'s per-frame
/// instance/uniform buffers alias under concurrent renders.
pub struct SharedHarness {
    inner: Mutex<HarnessInner>,
}

impl std::fmt::Debug for SharedHarness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedHarness").finish_non_exhaustive()
    }
}

const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

struct HarnessInner {
    pipelines: Arc<Pipelines>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// One renderer per puppet so render caches and instance buffers never
    /// overwrite each other. Keyed by model stem, plus frame position for
    /// multi-puppet frames.
    contexts: HashMap<String, ContextSlot>,
    scene: Option<crate::scene::Fixture>,
    models: HashMap<String, ModelSpec>,
    thresholds: Thresholds,
}

struct ContextSlot {
    spec: ModelSpec,
    ctx: RenderContext,
    cached: CachedModel,
}

impl SharedHarness {
    pub fn new() -> Result<Self> {
        let root = repo_root();
        let models = default_models(&root);
        Self::with_models(models)
    }

    pub fn with_models(models: Vec<ModelSpec>) -> Result<Self> {
        let (device, queue) = shared_context()?;
        let thresholds = if device.adapter_info().device_type == wgpu::DeviceType::Cpu {
            Thresholds::default()
        } else {
            Thresholds::hardware()
        };
        let pipelines = Arc::new(Pipelines::new(&device, TARGET_FORMAT, pipeline_options()));
        let mut models_map = HashMap::new();
        for m in models {
            models_map.insert(m.stem.clone(), m);
        }
        Ok(Self {
            inner: Mutex::new(HarnessInner {
                pipelines,
                device,
                queue,
                contexts: HashMap::new(),
                scene: None,
                models: models_map,
                thresholds,
            }),
        })
    }

    pub fn set_thresholds(&self, t: Thresholds) -> Result<()> {
        let mut inner = self.lock()?;
        inner.thresholds = t;
        Ok(())
    }

    pub fn thresholds(&self) -> Result<Thresholds> {
        let inner = self.lock()?;
        Ok(inner.thresholds)
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, HarnessInner>> {
        self.inner
            .lock()
            .map_err(|e| anyhow!("harness mutex poisoned: {e}"))
    }
}

impl HarnessInner {
    fn renderer(&self) -> WgpuRenderer {
        WgpuRenderer::from_pipelines(
            self.device.clone(),
            self.queue.clone(),
            self.pipelines.clone(),
        )
    }

    fn ensure_slot(&mut self, slot_key: &str, model_stem: &str) -> Result<&mut ContextSlot> {
        if !self.contexts.contains_key(slot_key) {
            let spec = self
                .models
                .get(model_stem)
                .cloned()
                .ok_or_else(|| anyhow!("unknown model '{model_stem}'"))?;
            let cached = CachedModel::load(&spec.path, spec.texture_halvings)?;
            let renderer = self.renderer();
            let ctx = RenderContext::with_renderer(renderer, spec.width, spec.height);
            self.contexts
                .insert(slot_key.to_string(), ContextSlot { spec, ctx, cached });
        }
        self.contexts
            .get_mut(slot_key)
            .ok_or_else(|| anyhow!("slot disappeared for '{slot_key}'"))
    }

    fn render_pixels(&mut self, config: &Config) -> Result<(Vec<u8>, u32, u32)> {
        match &config.frame {
            Frame::Single => {
                let slot = self.ensure_slot(&config.model_stem, &config.model_stem)?;
                let pixels = render_one_to_rgba(&mut slot.ctx, &mut slot.cached, config)?;
                Ok((pixels, slot.spec.width, slot.spec.height))
            }
            Frame::Stack(puppets) => self.render_pixels_multi(config, puppets),
            Frame::Scene(case) => {
                let fixture = match &mut self.scene {
                    Some(fixture) => fixture,
                    None => {
                        let fixture = crate::scene::Fixture::new(self.renderer(), &self.models)?;
                        self.scene.insert(fixture)
                    }
                };
                fixture.render(*case, config.camera)
            }
        }
    }

    /// The frame resources are shared deliberately so the baseline catches
    /// state bleeding between puppets through recycled pools.
    fn render_pixels_multi(
        &mut self,
        config: &Config,
        puppets: &[FramePuppet],
    ) -> Result<(Vec<u8>, u32, u32)> {
        let first = puppets
            .first()
            .ok_or_else(|| anyhow!("{}: no frame puppets", config.name))?;
        let (width, height) = {
            let spec = self
                .models
                .get(&first.model_stem)
                .ok_or_else(|| anyhow!("unknown model '{}'", first.model_stem))?;
            (spec.width, spec.height)
        };

        let mut targets = FrameTargets::new();
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("multi-puppet-frame-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TARGET_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let camera = camera_matrix(width, height, &config.camera);

        for (i, puppet) in puppets.iter().enumerate() {
            let world = glam::Mat4::from_translation(glam::Vec3::new(puppet.x, puppet.y, 0.0));
            let key = format!("{}#{i}", puppet.model_stem);
            let slot = self.ensure_slot(&key, &puppet.model_stem)?;
            let render_list = prepare_puppet(&mut slot.ctx, &mut slot.cached, &[], 0, world)?;
            slot.ctx.renderer.update_camera(camera);
            // Submission order determines stacking on the shared target.
            slot.ctx
                .renderer
                .frame()
                .render(
                    &[&render_list],
                    RenderTarget::copyable(&view),
                    &mut targets,
                    (i == 0).then_some(CLEAR_COLOR),
                )
                .submit();
        }

        let pixels = pollster::block_on(read_texture_to_rgba(&self.device, &self.queue, &target))
            .map_err(|error| anyhow!("read {}: {error}", config.name))?;
        Ok((pixels, width, height))
    }
}

#[derive(Debug)]
pub enum RunOutcome {
    Pass(Metrics),
    Fail {
        metrics: Metrics,
        expected: PathBuf,
        actual: PathBuf,
        diff: PathBuf,
        summary: PathBuf,
    },
}

pub fn run_one(harness: &SharedHarness, config: &Config) -> Result<RunOutcome> {
    let mut inner = harness.lock()?;
    let thresholds = inner.thresholds;
    let (pixels, width, height) = inner.render_pixels(config)?;
    drop(inner);

    let actual_img = RgbaImage::from_raw(width, height, pixels)
        .ok_or_else(|| anyhow!("RgbaImage::from_raw size mismatch"))?;

    let root = repo_root();
    let baseline = baseline_path(&baselines_root(&root), &config.model_stem, &config.name);
    if !baseline.exists() {
        return Err(anyhow!(
            "no baseline at {} — run `cargo run -p visual-tests --release -- update` first",
            baseline.display()
        ));
    }
    let expected_img = match image::open(&baseline) {
        Ok(image) => image.to_rgba8(),
        Err(_) if crate::lfs::is_pointer_file(&baseline) => {
            return Err(crate::lfs::pointer_error(&baseline));
        }
        Err(error) => {
            return Err(error).with_context(|| format!("loading baseline {}", baseline.display()));
        }
    };
    if expected_img.dimensions() != actual_img.dimensions() {
        let fail_dir = failures_root(&root).join(&config.name);
        std::fs::create_dir_all(&fail_dir)?;
        let actual_path = fail_dir.join("actual.png");
        actual_img.save(&actual_path)?;
        return Err(anyhow!(
            "size mismatch: baseline {:?}, actual {:?}; saved actual to {}",
            expected_img.dimensions(),
            actual_img.dimensions(),
            actual_path.display(),
        ));
    }

    let out = diff_images(&expected_img, &actual_img);
    let m = out.metrics;

    if metrics_within(&m, &thresholds) {
        return Ok(RunOutcome::Pass(m));
    }

    let fail_dir = failures_root(&root).join(&config.name);
    std::fs::create_dir_all(&fail_dir)?;
    let expected_out = fail_dir.join("expected.png");
    let actual_out = fail_dir.join("actual.png");
    let diff_out = fail_dir.join("diff.png");
    let summary_out = fail_dir.join("summary.txt");

    expected_img.save(&expected_out)?;
    actual_img.save(&actual_out)?;
    out.overlay.save(&diff_out)?;
    let summary = format!(
        "config: {}\nmodel: {}\nmean: {:.4}\np99: {}\nmax: {}\npct_above_threshold: {:.4}%\nthresholds: mean<={:.4}, p99<={}, max<={}, pct<={:.4}%\n",
        config.name,
        config.model_stem,
        m.mean,
        m.p99,
        m.max,
        m.pct_above_threshold,
        thresholds.mean,
        thresholds.p99,
        thresholds.max,
        thresholds.pct_above_threshold,
    );
    std::fs::write(&summary_out, summary)?;

    Ok(RunOutcome::Fail {
        metrics: m,
        expected: expected_out,
        actual: actual_out,
        diff: diff_out,
        summary: summary_out,
    })
}

fn metrics_within(m: &Metrics, t: &Thresholds) -> bool {
    m.mean <= t.mean
        && m.p99 <= t.p99
        && m.max <= t.max
        && m.pct_above_threshold <= t.pct_above_threshold
}

pub fn update_all(harness: &SharedHarness, configs: &[Config]) -> Result<()> {
    let root = repo_root();
    let baselines = baselines_root(&root);
    let total = configs.len();
    for (i, config) in configs.iter().enumerate() {
        let mut inner = harness.lock()?;
        let (pixels, width, height) = inner.render_pixels(config)?;
        drop(inner);

        let dest = baseline_path(&baselines, &config.model_stem, &config.name);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let img = RgbaImage::from_raw(width, height, pixels)
            .ok_or_else(|| anyhow!("RgbaImage::from_raw size mismatch"))?;
        img.save(&dest)
            .with_context(|| format!("writing {}", dest.display()))?;
        println!(
            "[{:>3}/{}] {} -> {}",
            i + 1,
            total,
            config.name,
            dest.display()
        );
    }
    Ok(())
}

pub fn list_configs(configs: &[Config]) {
    for c in configs {
        let cam = c.camera;
        let p_summary = if c.params.is_empty() {
            "default".into()
        } else {
            c.params
                .iter()
                .map(|p| format!("{}=({:.2},{:.2})", p.name, p.x, p.y))
                .collect::<Vec<_>>()
                .join(", ")
        };
        println!(
            "{:<60}  model={:<24}  cam=(x={:.1},y={:.1},zoom={:.3})  params={}",
            c.name, c.model_stem, cam.x, cam.y, cam.zoom, p_summary
        );
    }
}
