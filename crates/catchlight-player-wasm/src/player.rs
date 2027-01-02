//! What JavaScript plays and a viewport draws: [`Player`].

use std::cell::RefCell;
use std::rc::Rc;

use catchlight_core::geometry::Bounds2;
use catchlight_core::{ParamId, PreppedTexture};
use catchlight_extension_expressions::{LIP_SYNC_VISEMES, LipSync, ShapeReader};
use catchlight_wgpu::{PrepareOptions, RenderCache, RenderList, WgpuRenderer};
use serde::Serialize;
use wasm_bindgen::prelude::*;

use crate::{Gpu, Playback, Viewport};

mod cast;
pub use cast::CastPlayer;

fn shape_reader(name: Option<&str>) -> Option<ShapeReader> {
    match name {
        None => Some(ShapeReader::default()),
        Some("fitted") => Some(ShapeReader::Fitted),
        Some("formants") => Some(ShapeReader::Formants),
        Some(_) => None,
    }
}

fn voice_latency(sample_rate: f32) -> f32 {
    LipSync::latency(sample_rate.round().clamp(1.0, u32::MAX as f32) as u32)
}

struct Render {
    composition: Option<cast::Active>,
    renderer: WgpuRenderer,
    cache: Option<RenderCache>,
}

/// Something to draw: playback, alone or under an editor's replica.
pub trait Scene: 'static {
    fn playback(&self) -> &Playback;
    fn playback_mut(&mut self) -> &mut Playback;

    /// Advances the puppet to `now_ms`; whether it is still moving.
    fn frame(&mut self, now_ms: f64) -> bool {
        self.playback_mut().frame(now_ms)
    }
}

impl Scene for Playback {
    fn playback(&self) -> &Playback {
        self
    }

    fn playback_mut(&mut self) -> &mut Playback {
        self
    }
}

/// `Rc<RefCell<_>>`, not a lock: the browser runs the frame callback and the
/// JS-facing methods on one thread with no overlap.
pub type SharedScene = Rc<RefCell<Drawn<dyn Scene>>>;

/// A scene with the GPU half attached.
///
/// Built with no GPU: pipelines need a surface format, so the first
/// `Viewport::new` hands it the device, and the first frame builds the cache.
pub struct Drawn<S: ?Sized> {
    render: Option<Render>,
    pub scene: S,
}

impl<S: Scene> Drawn<S> {
    pub const fn new(scene: S) -> Self {
        Self {
            render: None,
            scene,
        }
    }
}

impl<S: Scene + ?Sized> std::fmt::Debug for Drawn<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Drawn")
            .field("playback", self.scene.playback())
            .finish_non_exhaustive()
    }
}

impl<S: Scene + ?Sized> Drawn<S> {
    pub(crate) fn composed(&self) -> bool {
        self.render
            .as_ref()
            .is_some_and(|r| r.composition.is_some())
    }

    pub(crate) fn compose(
        &mut self,
        target: catchlight_wgpu::RenderTarget<'_>,
        height: u32,
        background: wgpu::Color,
    ) -> Result<bool, String> {
        if let Some(active) = self.render.as_mut().and_then(|r| r.composition.as_mut()) {
            active
                .cast
                .render(&mut active.renderer, target, height, background)
                .map_err(|e| e.to_string())?;
            return Ok(true);
        }
        Ok(false)
    }

    pub(crate) fn renderer_mut(&mut self) -> Option<&mut WgpuRenderer> {
        self.render.as_mut().map(|r| &mut r.renderer)
    }

    /// See [`RenderCache::load_texture`].
    fn load_texture(
        &mut self,
        gpu: &Gpu,
        index: usize,
        prepped: Option<PreppedTexture>,
    ) -> Result<(), String> {
        let format = gpu.render_format().ok_or("the canvas has no surface")?;
        self.ensure_renderer(gpu, format)?;
        let render = self.render.as_mut().ok_or("it has no renderer")?;
        if render
            .cache
            .as_ref()
            .is_some_and(|cache| cache.stats().rebuilds > 0)
        {
            return Err("it is being drawn already".to_string());
        }
        let model = self.scene.playback().model();
        render
            .cache
            .get_or_insert_with(|| RenderCache::new(model, PrepareOptions::default()))
            .load_texture(&mut render.renderer, model, index, prepped)
            .map_err(|e| e.to_string())
    }

    pub(crate) fn device(&self) -> Option<&wgpu::Device> {
        self.render.as_ref().map(|r| &r.renderer.device)
    }

    /// The renderer for a surface of `format` on `gpu`. Errs when a later
    /// viewport brings a different device or format, which its pipelines and
    /// cache slots would not fit.
    pub(crate) fn ensure_renderer(
        &mut self,
        gpu: &Gpu,
        format: wgpu::TextureFormat,
    ) -> Result<(), String> {
        let render = self.render.get_or_insert_with(|| {
            let pipelines = gpu.pipelines(format);
            // Before its textures, so that the browser compiles them meanwhile.
            pipelines.build_for_model(self.scene.playback().model());
            Render {
                renderer: WgpuRenderer::from_pipelines(
                    gpu.context.device.clone(),
                    gpu.context.queue.clone(),
                    pipelines,
                ),
                cache: None,
                composition: None,
            }
        });
        if render.renderer.device != gpu.context.device {
            return Err("this player is already drawing on another device; \
                 one page holds one Gpu and every viewport shares it"
                .to_string());
        }
        if render.renderer.pipelines().surface_format != format {
            return Err(format!(
                "this player's renderer draws {:?} and the canvas wants {format:?}; \
                 one tab shares one device and one swapchain format",
                render.renderer.pipelines().surface_format,
            ));
        }
        Ok(())
    }

    /// Advance to `now_ms` (at most one tick per timestamp) and fill this
    /// viewport's `list`. Returns whether the puppet is still moving.
    pub(crate) fn frame(&mut self, now_ms: f64, list: &mut RenderList) -> Result<bool, String> {
        if let Some(active) = self.render.as_mut().and_then(|r| r.composition.as_mut()) {
            let elapsed = active
                .last_ms
                .replace(now_ms)
                .map_or(0., |ms| (now_ms - ms).max(0.) / 1000.);
            let moving = active.cast.frame_at(now_ms, elapsed);
            if !moving {
                active.last_ms = None;
            }
            return Ok(moving);
        }
        let moving = self.scene.frame(now_ms);
        let render = self
            .render
            .as_mut()
            .ok_or("this player has no renderer; a viewport builds one")?;
        let (model, puppet) = self.scene.playback().model_and_puppet();
        let cache = render
            .cache
            .get_or_insert_with(|| RenderCache::new(model, PrepareOptions::default()));
        // Rebuilds itself when the model moved, keeping every texture payload it
        // already holds.
        cache
            .refresh(&mut render.renderer, model, puppet)
            .map_err(|e| e.to_string())?;
        cache.collect_into(puppet, list);
        Ok(moving)
    }
}

/// A handle: every player made from one scene poses and draws the same puppet.
#[wasm_bindgen]
pub struct Player {
    scene: SharedScene,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct("Player");
        if let Ok(scene) = self.scene.try_borrow() {
            s.field("scene", &&*scene);
        }
        s.finish_non_exhaustive()
    }
}

impl Player {
    #[must_use]
    pub fn of(scene: SharedScene) -> Self {
        Self { scene }
    }

    pub(crate) fn scene(&self) -> SharedScene {
        self.scene.clone()
    }
}

#[wasm_bindgen]
impl Player {
    /// Plays the model in a `.clm` file's bytes; throws a string when they
    /// cannot be read.
    #[wasm_bindgen(constructor)]
    pub fn new(clm: &[u8]) -> Result<Self, JsValue> {
        console_error_panic_hook::set_once();
        let playback = Playback::from_clm(clm).map_err(|e| JsValue::from_str(&e.to_string()))?;
        Ok(Self::of(Rc::new(RefCell::new(Drawn::new(playback)))))
    }

    /// Which textures of the file the first frame needs, by their places in
    /// it. Hidden parts have theirs loaded when they are first shown.
    #[must_use]
    #[wasm_bindgen(js_name = texturesToLoad)]
    pub fn textures_to_load(&self) -> Vec<u32> {
        let scene = self.scene.borrow();
        let (model, puppet) = scene.scene.playback().model_and_puppet();
        RenderCache::textures_for(model, puppet)
            .map(|index| index as u32)
            .collect()
    }

    /// Puts texture `index` of the file where the first frame finds it:
    /// `prepared`, if [`crate::prepare_texture`] has decoded it, or else from
    /// the file. Before the first frame, which loads what was not. No viewport
    /// is needed yet: one clears its canvas.
    #[wasm_bindgen(js_name = loadTexture)]
    pub fn load_texture(
        &self,
        gpu: &Gpu,
        index: usize,
        prepared: Option<Vec<u8>>,
    ) -> Result<(), JsValue> {
        self.scene
            .borrow_mut()
            .load_texture(gpu, index, prepared.and_then(PreppedTexture::from_bytes))
            .map_err(|e| JsValue::from_str(&e))
    }

    /// What reading an older file changed to open it.
    #[must_use]
    #[wasm_bindgen(js_name = loadWarnings)]
    pub fn load_warnings(&self) -> Vec<String> {
        let scene = self.scene.borrow();
        let warnings = scene.scene.playback().model().migration_warnings();
        warnings.iter().map(ToString::to_string).collect()
    }

    #[must_use]
    pub fn clips(&self) -> Vec<String> {
        self.scene.borrow().scene.playback().clips()
    }

    #[must_use]
    pub fn expressions(&self) -> Vec<String> {
        self.scene.borrow().scene.playback().expressions()
    }

    #[must_use]
    pub fn visemes(&self) -> Vec<String> {
        self.scene.borrow().scene.playback().visemes()
    }

    #[must_use]
    pub fn controls(&self) -> Vec<String> {
        self.scene.borrow().scene.playback().controls()
    }

    /// As JSON `[{ id, name, min, max, default }]`.
    #[must_use]
    pub fn params(&self) -> String {
        let params = self.scene.borrow().scene.playback().params();
        serde_json::to_string(&params).unwrap_or_else(|_| "[]".to_string())
    }

    /// Counts source textures at their original dimensions, before GPU cropping.
    #[must_use]
    #[wasm_bindgen(js_name = modelStats)]
    pub fn model_stats(&self) -> String {
        #[derive(Serialize)]
        struct Stats {
            nodes: usize,
            textures: usize,
            texels: u64,
        }

        let scene = self.scene.borrow();
        let model = scene.scene.playback().model();
        let textures = model.texture_ids();
        let texels: u64 = textures
            .iter()
            .filter_map(|id| model.texture(id))
            .filter_map(|texture| {
                catchlight_core::texture::EncodedTexture::from(texture)
                    .dimensions()
                    .ok()
            })
            .map(|(w, h)| u64::from(w) * u64::from(h))
            .sum();
        let stats = Stats {
            nodes: model.node_count(),
            textures: textures.len(),
            texels,
        };
        serde_json::to_string(&stats).unwrap_or_else(|_| "{}".to_string())
    }

    #[must_use]
    pub fn zones(&self) -> Vec<String> {
        self.scene.borrow().scene.playback().zones()
    }

    /// `[min_x, min_y, max_x, max_y]` in world units, Y-up; `undefined` when
    /// the zone is unmarked or draws nothing.
    #[must_use]
    #[wasm_bindgen(js_name = zoneBounds)]
    pub fn zone_bounds(&self, zone: &str) -> Option<Vec<f32>> {
        let scene = self.scene.borrow();
        scene.scene.playback().zone_bounds(zone).map(flat_bounds)
    }

    #[wasm_bindgen(js_name = setParam)]
    #[must_use]
    pub fn set_param(&self, id: &str, value: f32) -> bool {
        let Ok(id) = id.parse::<ParamId>() else {
            return false;
        };
        self.scene
            .borrow_mut()
            .scene
            .playback_mut()
            .set_param(&id, value)
    }

    #[wasm_bindgen(js_name = paramValue)]
    #[must_use]
    pub fn param_value(&self, id: &str) -> Option<f32> {
        let id = id.parse::<ParamId>().ok()?;
        self.scene.borrow().scene.playback().param_value(&id)
    }

    /// `undefined` clears the control's live value.
    #[wasm_bindgen(js_name = setControl)]
    pub fn set_control(&self, name: &str, value: Option<f32>) {
        self.scene
            .borrow_mut()
            .scene
            .playback_mut()
            .set_control(name, value);
    }

    #[wasm_bindgen(js_name = setExpressionWeight)]
    pub fn set_expression_weight(&self, name: &str, weight: Option<f32>) {
        self.scene
            .borrow_mut()
            .scene
            .playback_mut()
            .set_expression_weight(name, weight);
    }

    #[wasm_bindgen(js_name = setVisemeWeight)]
    pub fn set_viseme_weight(&self, name: &str, weight: Option<f32>) {
        self.scene
            .borrow_mut()
            .scene
            .playback_mut()
            .set_viseme_weight(name, weight);
    }

    #[wasm_bindgen(js_name = clearInputs)]
    pub fn clear_inputs(&self) {
        self.scene.borrow_mut().scene.playback_mut().clear_inputs();
    }

    /// A mono voice's next samples, which the mouth follows, its shapes
    /// read by `"fitted"` (the default) or `"formants"`; any other reader
    /// is ignored.
    #[wasm_bindgen(js_name = pushVoice)]
    pub fn push_voice(&self, samples: &[f32], sample_rate: f32, reader: Option<String>) {
        let Some(reader) = shape_reader(reader.as_deref()) else {
            return;
        };
        self.scene
            .borrow_mut()
            .scene
            .playback_mut()
            .push_voice(samples, sample_rate, reader);
    }

    /// How far, in seconds, the mouth runs behind a voice at
    /// `sample_rate` Hz.
    #[must_use]
    #[wasm_bindgen(js_name = voiceLatency)]
    pub fn voice_latency(&self, sample_rate: f32) -> f32 {
        voice_latency(sample_rate)
    }

    /// The visemes a voice drives; lip sync leaves every other at zero.
    #[must_use]
    #[wasm_bindgen(js_name = lipSyncVisemes)]
    pub fn lip_sync_visemes(&self) -> Vec<String> {
        LIP_SYNC_VISEMES.map(String::from).to_vec()
    }

    /// As JSON `{ level, visemes }`; `undefined` with no voice.
    #[must_use]
    pub fn voice(&self) -> Option<String> {
        let voice = self.scene.borrow().scene.playback().voice()?;
        serde_json::to_string(&voice).ok()
    }

    #[wasm_bindgen(js_name = clearVoice)]
    pub fn clear_voice(&self) {
        self.scene.borrow_mut().scene.playback_mut().clear_voice();
    }

    /// Shows expression `name`, eased over `seconds` to `weight` as the one
    /// shown before eases out, and out again after `hold` seconds when
    /// given; `undefined` eases out whatever is shown. `false` when the model
    /// has no such expression.
    #[must_use]
    pub fn express(
        &self,
        name: Option<String>,
        weight: f32,
        seconds: f32,
        hold: Option<f32>,
    ) -> bool {
        self.scene
            .borrow_mut()
            .scene
            .playback_mut()
            .express(name.as_deref(), weight, seconds, hold)
    }

    /// Turns the eyes and the head toward a world point; with either
    /// coordinate `undefined`, ahead again.
    #[wasm_bindgen(js_name = lookAt)]
    pub fn look_at(&self, x: Option<f32>, y: Option<f32>) {
        let point = x.zip(y).map(|(x, y)| glam::Vec2::new(x, y));
        self.scene.borrow_mut().scene.playback_mut().look_at(point);
    }

    /// How far the head turns after the eyes in a look, against how far it
    /// turns by itself.
    #[wasm_bindgen(js_name = setHeadTurn)]
    pub fn set_head_turn(&self, amount: f32) {
        self.scene
            .borrow_mut()
            .scene
            .playback_mut()
            .set_head_turn(amount);
    }

    #[wasm_bindgen(js_name = setBlinking)]
    pub fn set_blinking(&self, blinking: bool) {
        self.scene
            .borrow_mut()
            .scene
            .playback_mut()
            .set_blinking(blinking);
    }

    #[must_use]
    pub fn blinking(&self) -> bool {
        self.scene.borrow().scene.playback().blinking()
    }

    /// As JSON `{ controls, expressions, visemes }`, each a map of name to
    /// value.
    #[must_use]
    pub fn inputs(&self) -> String {
        serde_json::to_string(&self.scene.borrow().scene.playback().inputs())
            .unwrap_or_else(|_| "{}".to_string())
    }

    #[must_use]
    pub fn play(&self, name: &str) -> bool {
        self.scene.borrow_mut().scene.playback_mut().play(name)
    }

    pub fn stop(&self) {
        self.scene.borrow_mut().scene.playback_mut().stop();
    }

    /// As JSON `{ name, time, frame }`; `undefined` when nothing plays.
    #[must_use]
    pub fn playing(&self) -> Option<String> {
        let playing = self.scene.borrow().scene.playback().playing()?;
        serde_json::to_string(&playing).ok()
    }

    #[wasm_bindgen(js_name = setMotionPaused)]
    pub fn set_motion_paused(&self, paused: bool) {
        self.scene
            .borrow_mut()
            .scene
            .playback_mut()
            .set_motion_paused(paused);
    }

    #[wasm_bindgen(js_name = motionPaused)]
    #[must_use]
    pub fn motion_paused(&self) -> bool {
        self.scene.borrow().scene.playback().motion_paused()
    }

    #[wasm_bindgen(js_name = motionRunning)]
    #[must_use]
    pub fn motion_running(&self) -> bool {
        self.scene.borrow().scene.playback().motion_running()
    }

    /// `[min_x, min_y, max_x, max_y]` in world units, Y-up; `undefined` when
    /// nothing is drawn.
    #[must_use]
    pub fn bounds(&self) -> Option<Vec<f32>> {
        self.scene
            .borrow()
            .scene
            .playback()
            .bounds()
            .map(flat_bounds)
    }

    /// The edges of every drawn part's mesh as posed now, the parts back to
    /// front: `x0, y0, x1, y1` per edge in fractions of `viewport`'s canvas,
    /// `(0, 0)` its top-left and `(1, 1)` its bottom-right. An edge wholly
    /// off the canvas is left out. `undefined` while a frame is being drawn.
    #[must_use]
    #[wasm_bindgen(js_name = meshEdges)]
    pub fn mesh_edges(&self, viewport: &Viewport) -> Option<Vec<f32>> {
        let (center, extent) = viewport.world()?;
        let mut scene = self.scene.try_borrow_mut().ok()?;
        let world = scene.scene.playback_mut().mesh_edges();
        let mut edges = Vec::with_capacity(world.len());
        for &[x0, y0, x1, y1] in world.as_chunks::<4>().0 {
            let from = on_canvas(glam::Vec2::new(x0, y0), center, extent);
            let to = on_canvas(glam::Vec2::new(x1, y1), center, extent);
            // False for an edge that is nowhere, too.
            let reaches = |from: f32, to: f32| from.max(to) >= 0.0 && from.min(to) <= 1.0;
            if reaches(from.x, to.x) && reaches(from.y, to.y) {
                edges.extend_from_slice(&[from.x, from.y, to.x, to.y]);
            }
        }
        Some(edges)
    }

    /// The model's motion responses as posed now, in the order they are
    /// evaluated: JSON `[{ id, parent, lag, output, origin, anchor }]`, as
    /// [`catchlight_player::MotionResponseSample`] has them, with `origin`
    /// and `anchor` each `[x, y]` in fractions of `viewport`'s canvas as
    /// [`Self::mesh_edges`] gives them. `undefined` while a frame is being
    /// drawn.
    #[must_use]
    #[wasm_bindgen(js_name = motionResponses)]
    pub fn motion_responses(&self, viewport: &Viewport) -> Option<String> {
        let (center, extent) = viewport.world()?;
        let mut scene = self.scene.try_borrow_mut().ok()?;
        let mut responses = scene.scene.playback_mut().motion_responses();
        for response in &mut responses {
            for at in [&mut response.origin, &mut response.anchor] {
                *at = at.map(|at| on_canvas(at, center, extent));
            }
        }
        serde_json::to_string(&responses).ok()
    }
}

/// Where a world point is drawn on a canvas whose centre shows `center` and
/// which spans `extent`: fractions of it from its top-left.
fn on_canvas(world: glam::Vec2, center: glam::Vec2, extent: glam::Vec2) -> glam::Vec2 {
    let at = (world - center) / extent;
    glam::Vec2::new(at.x + 0.5, 0.5 - at.y)
}

fn flat_bounds(bounds: Bounds2) -> Vec<f32> {
    vec![bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y]
}
