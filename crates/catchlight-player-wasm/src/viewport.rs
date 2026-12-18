//! One canvas drawing one scene, and the frame loops that drive them.
//!
//! The loop is Rust's `requestAnimationFrame`, so a frame is never a React
//! render behind. On WebGPU each viewport schedules its own; on WebGL2 one
//! [`GlStage`] loop drives every viewport, because GL canvases share one
//! surface: an extra renders to a texture, borrows the main surface to
//! present, copies onto its own element, and the main view redraws last in
//! the same callback so only its picture is composited.
//!
//! [`Viewport::invalidate`] requests at most one frame; a clean viewport skips
//! the GPU, and a frame stays dirty while either the puppet or the camera
//! is moving. Sizes arrive in device pixels from the
//! page. Frames pass the animation timestamp, not a `dt`, so two viewports on
//! one scene do not double its tick.
//!
//! A transparent viewport renders to a texture first: frames are premultiplied
//! in linear light, and a page composites canvases premultiplied in sRGB
//! bytes, so the pass onto the surface converts between the two.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use catchlight_wgpu::{
    Acquired, CameraEasing, CameraMotion, CameraTransition, FrameTargets, Framing, RenderList,
    RenderTarget, RendererError, SurfaceContext, create_orthographic_camera_at,
};
use wasm_bindgen::prelude::*;

use crate::player::SharedScene;
use crate::{Gpu, Player};

/// Opaque graphite (#171d22, linear RGB), matching the editor's `--cl-bg`,
/// until [`Viewport::set_background`].
const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.008568,
    g: 0.012286,
    b: 0.015996,
    a: 1.0,
};

/// Kept alive while the loop can run: dropping it would free the closure out
/// from under a scheduled call.
type FrameClosure = RefCell<Option<Closure<dyn FnMut(f64)>>>;

type FrameCallback = Rc<FrameClosure>;

/// The WebGL2 tier: one surface, one canvas, one frame loop for every
/// viewport. Held by the [`Gpu`]: dropping the element would take
/// the device.
pub struct GlStage {
    canvas: web_sys::HtmlCanvasElement,
    surface: RefCell<SurfaceContext>,
    blit: Rc<SurfaceBlit>,
    /// Started viewports in join order; the main one is drawn last regardless.
    members: RefCell<Vec<Member>>,
    /// Whether an extra has drawn into the surface since the main view last had it.
    clobbered: Cell<bool>,
    tick: FrameClosure,
    pending: Cell<Option<i32>>,
}

struct Member {
    inner: Weak<RefCell<Inner>>,
    main: bool,
}

impl Drop for GlStage {
    /// A browser keeps a canvas's context until the element is collected,
    /// and wgpu never gives one back; a page holding too many has its oldest
    /// taken, which may be one still drawing.
    fn drop(&mut self) {
        let lose = Self::canvas_context(&self.canvas)
            .and_then(|context| context.get_extension("WEBGL_lose_context").ok().flatten());
        if let Some(lose) = lose {
            lose.unchecked_into::<web_sys::WebglLoseContext>()
                .lose_context();
        }
    }
}

impl GlStage {
    pub(crate) fn canvas_context(
        canvas: &web_sys::HtmlCanvasElement,
    ) -> Option<web_sys::WebGl2RenderingContext> {
        canvas.get_context("webgl2").ok()??.dyn_into().ok()
    }

    pub(crate) fn new(
        canvas: web_sys::HtmlCanvasElement,
        surface: SurfaceContext,
        device: &wgpu::Device,
    ) -> Self {
        let blit = Rc::new(SurfaceBlit::new(device, surface.render_format));
        Self {
            canvas,
            surface: RefCell::new(surface),
            blit,
            members: RefCell::new(Vec::new()),
            clobbered: Cell::new(false),
            tick: RefCell::new(None),
            pending: Cell::new(None),
        }
    }

    /// Matched by JavaScript identity to find the main viewport.
    pub(crate) fn is_device_canvas(&self, canvas: &web_sys::HtmlCanvasElement) -> bool {
        js_sys::Object::is(self.canvas.as_ref(), canvas.as_ref())
    }

    pub(crate) fn render_format(&self) -> wgpu::TextureFormat {
        self.surface.borrow().render_format
    }

    pub(crate) fn blit(&self) -> Rc<SurfaceBlit> {
        self.blit.clone()
    }

    /// Also the main canvas's backing store and the ceiling on an extra.
    fn size(&self) -> (u32, u32) {
        let surface = self.surface.borrow();
        (surface.config.width, surface.config.height)
    }

    fn drawable(&self) -> bool {
        self.canvas.width() > 0 && self.canvas.height() > 0
    }

    fn context(&self) -> std::cell::Ref<'_, SurfaceContext> {
        self.surface.borrow()
    }

    /// Also sets the element's backing store. Only the main view calls this.
    fn resize(&self, device: &wgpu::Device, (width, height): (u32, u32)) {
        let mut surface = self.surface.borrow_mut();
        if (surface.config.width, surface.config.height) == (width, height) {
            return;
        }
        surface.resize(device, width, height);
    }

    fn clobber(&self) {
        self.clobbered.set(true);
    }

    /// Through a scratch 2D canvas: this element holds a WebGL2 context, and a GL
    /// surface takes no copy usage.
    fn read_canvas(&self, width: u32, height: u32) -> Result<Vec<u8>, String> {
        let scratch = scratch_context(width, height)?;
        scratch
            .draw_image_with_html_canvas_element(&self.canvas, 0.0, 0.0)
            .map_err(|e| format!("copying the canvas for a readback failed ({e:?})"))?;
        pixels_of(&scratch, width, height)
    }

    /// Joining twice is joining once: React calls `start` on every remount.
    fn join(self: &Rc<Self>, inner: &Rc<RefCell<Inner>>, main: bool) {
        {
            let mut members = self.members.borrow_mut();
            let already = members.iter().any(|member| {
                member
                    .inner
                    .upgrade()
                    .is_some_and(|held| Rc::ptr_eq(&held, inner))
            });
            if !already {
                members.push(Member {
                    inner: Rc::downgrade(inner),
                    main,
                });
            }
        }
        self.run();
    }

    fn leave(&self, inner: &Rc<RefCell<Inner>>) {
        self.members.borrow_mut().retain(|member| {
            member
                .inner
                .upgrade()
                .is_some_and(|held| !Rc::ptr_eq(&held, inner))
        });
        if self.members.borrow().is_empty() {
            self.halt();
        }
    }

    fn run(self: &Rc<Self>) {
        if self.pending.get().is_some() {
            return;
        }
        let stage = self.clone();
        let closure = Closure::<dyn FnMut(f64)>::new(move |now_ms: f64| {
            // Cleared first: a `stop` from inside the frame has to win over
            // the reschedule below.
            stage.pending.set(None);
            stage.frame(now_ms);
            if stage.tick.borrow().is_some() {
                stage.pending.set(request_frame_from(&stage.tick));
            }
        });
        self.pending.set(request_frame(&closure));
        *self.tick.borrow_mut() = Some(closure);
    }

    fn halt(&self) {
        if let Some(handle) = self.pending.take()
            && let Some(window) = web_sys::window()
        {
            window.cancel_animation_frame(handle).ok();
        }
        // Taken out before it drops: the closure holds an `Rc` to this stage,
        // so leaving it in place would be a cycle nothing ever breaks.
        let callback = self.tick.borrow_mut().take();
        drop(callback);
    }

    /// Every extra, then the main view, so the main view's present is the one the
    /// browser composites.
    fn frame(&self, now_ms: f64) {
        let members: Vec<(Rc<RefCell<Inner>>, bool)> = self
            .members
            .borrow()
            .iter()
            .filter_map(|member| Some((member.inner.upgrade()?, member.main)))
            .collect();

        for (inner, _) in members.iter().filter(|(_, main)| !main) {
            Self::frame_one(inner, now_ms, false);
        }
        // Taken only when a main view is in the loop, or a returning main view would
        // not know an extra's picture is on its surface.
        let owed = if members.iter().any(|(_, main)| *main) {
            self.clobbered.replace(false)
        } else {
            false
        };
        for (inner, _) in members.iter().filter(|(_, main)| *main) {
            Self::frame_one(inner, now_ms, owed);
        }

        // A viewport that was freed leaves a dead weak handle behind; drop it
        // rather than upgrading it again every frame for the life of the tab.
        self.members
            .borrow_mut()
            .retain(|member| member.inner.strong_count() > 0);
    }

    fn frame_one(inner: &Rc<RefCell<Inner>>, now_ms: f64, owed: bool) {
        let Ok(mut borrowed) = inner.try_borrow_mut() else {
            return;
        };
        if owed {
            borrowed.dirty = true;
        }
        if let Err(message) = borrowed.frame(now_ms) {
            web_sys::console::error_1(&JsValue::from_str(&message));
        }
    }
}

/// The passes that put a rendered frame on a surface, as it is or converted
/// for the page. Render passes, not copies: a GL surface advertises only
/// `COLOR_TARGET`.
pub struct SurfaceBlit {
    pipeline: wgpu::RenderPipeline,
    /// As `pipeline`, converting to what a page composites.
    page: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

impl SurfaceBlit {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("catchlight surface blit"),
            source: wgpu::ShaderSource::Wgsl(BLIT_WGSL.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("catchlight surface blit"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("catchlight surface blit"),
            immediate_size: 0,
            bind_group_layouts: &[Some(&layout)],
        });
        let fullscreen = |label: &str, entry_point: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry_point),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = fullscreen("catchlight surface blit", "fs_main");
        let page = fullscreen("catchlight page blit", "fs_page");
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("catchlight surface blit"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline,
            page,
            layout,
            sampler,
        }
    }

    fn bind(&self, device: &wgpu::Device, view: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("catchlight surface blit"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    /// An extra passes `Load`, not a clear: outside the rectangle is the main
    /// view's last frame, about to be redrawn. `for_page` converts a transparent
    /// frame to what the page composites.
    fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        bind: &wgpu::BindGroup,
        (width, height): (u32, u32),
        for_page: bool,
        load: wgpu::LoadOp<wgpu::Color>,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("catchlight surface blit"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
        pass.set_pipeline(if for_page { &self.page } else { &self.pipeline });
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

const BLIT_WGSL: &str = r#"
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    let x = f32((vertex_index & 1u) << 1u);
    let y = f32(vertex_index & 2u);
    var out: VertexOutput;
    out.position = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return textureSample(source, source_sampler, in.uv);
}

fn srgb_encode(linear: vec3<f32>) -> vec3<f32> {
    let low = linear * 12.92;
    let high = 1.055 * pow(linear, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, linear <= vec3<f32>(0.0031308));
}

fn srgb_decode(encoded: vec3<f32>) -> vec3<f32> {
    let low = encoded / 12.92;
    let high = pow((encoded + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, encoded <= vec3<f32>(0.04045));
}

// The frame is premultiplied in linear light; a page wants sRGB bytes
// premultiplied as bytes. The target's sRGB view encodes what is returned, so
// the product is decoded once to land as `srgb_encode(straight) * alpha`.
@fragment
fn fs_page(in: VertexOutput) -> @location(0) vec4<f32> {
    let texel = textureSample(source, source_sampler, in.uv);
    if texel.a <= 0.0 {
        return vec4<f32>(0.0);
    }
    let straight = clamp(texel.rgb / texel.a, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(srgb_decode(srgb_encode(straight) * texel.a), texel.a);
}
"#;

/// Behind one `RefCell`: the animation callback and JS-facing methods share it
/// on one thread with no overlap.
struct Inner {
    scene: SharedScene,
    target: Target,
    targets: FrameTargets,
    list: RenderList,
    camera: CameraMotion,
    /// Only consecutive animation frames count. A stopped or idle view can
    /// be hours away from its last draw.
    camera_ms: Option<f64>,
    background: wgpu::Color,
    size: (u32, u32),
    /// The device's `max_texture_dimension_2d`, which `size` never exceeds.
    max_dimension: u32,
    dirty: bool,
    /// The last frame's timestamp, so a readback redraws without advancing.
    last_ms: f64,

    device: wgpu::Device,
    blit: Rc<SurfaceBlit>,
    format: wgpu::TextureFormat,
    /// What the surface was configured with, for leaving transparency.
    opaque_alpha: wgpu::CompositeAlphaMode,
    /// Transparent frames need alpha conversion. WebGL2 surfaces also lack
    /// `COPY_SRC` for blends that read the destination.
    offscreen: Option<Offscreen>,
}

struct Offscreen {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind: wgpu::BindGroup,
    size: (u32, u32),
}

enum Target {
    Own(SurfaceContext),
    Main(Rc<GlStage>),
    Extra(Extra),
}

/// A WebGL2 viewport that is not the device's canvas; see the module doc.
struct Extra {
    stage: Rc<GlStage>,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind: wgpu::BindGroup,
    /// This canvas's size, capped to the surface it borrows.
    rendered: (u32, u32),
    context: web_sys::CanvasRenderingContext2d,
}

impl Extra {
    fn new(
        stage: Rc<GlStage>,
        device: &wgpu::Device,
        canvas: &web_sys::HtmlCanvasElement,
        size: (u32, u32),
    ) -> Result<Self, String> {
        let context = context_2d(canvas)?;
        let rendered = capped(size, stage.size());
        let (texture, view) = colour_target(device, stage.render_format(), rendered);
        let bind = stage.blit.bind(device, &view);
        Ok(Self {
            stage,
            texture,
            view,
            bind,
            rendered,
            context,
        })
    }

    /// A texture cannot be resized, so a size change rebuilds it and its binding.
    fn ensure(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        if self.rendered == size {
            return;
        }
        let (texture, view) = colour_target(device, self.stage.render_format(), size);
        self.bind = self.stage.blit.bind(device, &view);
        self.texture = texture;
        self.view = view;
        self.rendered = size;
    }

    /// Copies the rectangle just presented onto this canvas, scaled up when the
    /// cap applied.
    fn take_frame(&self, from: (u32, u32), to: (u32, u32)) -> Result<(), String> {
        // Replacing, not painting over: a transparent frame must not show the
        // one before it through itself. Set per frame, because resizing a
        // canvas resets its context.
        self.context
            .set_global_composite_operation("copy")
            .map_err(|e| format!("this canvas cannot replace its picture ({e:?})"))?;
        self.context
            .draw_image_with_html_canvas_element_and_sw_and_sh_and_dx_and_dy_and_dw_and_dh(
                &self.stage.canvas,
                0.0,
                0.0,
                f64::from(from.0),
                f64::from(from.1),
                0.0,
                0.0,
                f64::from(to.0),
                f64::from(to.1),
            )
            .map_err(|e| format!("copying the frame onto the canvas failed ({e:?})"))
    }
}

impl Inner {
    /// Renders one frame if anything is stale. Returns whether it drew.
    fn frame(&mut self, now_ms: f64) -> Result<bool, String> {
        if !self.dirty {
            return Ok(false);
        }
        // Cleared before the work, not after: a command that lands while this
        // frame is in flight must leave the viewport stale again.
        let dt = self.camera_ms.map_or(0.0, |last| (now_ms - last) / 1000.0);
        self.dirty = self.camera.advance(dt);
        self.camera_ms = self.dirty.then_some(now_ms);
        self.last_ms = now_ms;

        match self.render(now_ms, Copy::No)? {
            // Both stay stale so the next frame retries.
            Drawn::NoTexture | Drawn::Skipped => {
                self.dirty = true;
                Ok(false)
            }
            Drawn::Rendered(_) => Ok(true),
        }
    }

    /// At the loop's last timestamp, so nothing is advanced.
    fn capture(&mut self) -> Result<Readback, String> {
        let (width, height) = self.size;
        match (self.render(self.last_ms, Copy::Yes)?, &self.target) {
            (Drawn::Rendered(Some(capture)), _) => Ok(Readback::Mapping(capture)),
            (Drawn::Rendered(None), Target::Main(stage)) => Ok(Readback::Pixels(
                stage.read_canvas(width, height)?,
                width,
                height,
            )),
            (Drawn::Rendered(None), Target::Extra(extra)) => Ok(Readback::Pixels(
                pixels_of(&extra.context, width, height)?,
                width,
                height,
            )),
            _ => Err("the surface handed over no texture to read back; \
                 the canvas was resized, or the tab is hidden"
                .to_string()),
        }
    }

    const fn transparent(&self) -> bool {
        self.background.a < 1.0
    }

    /// Clears to `colour`; an alpha below one makes the viewport transparent.
    fn clear_to(&mut self, colour: wgpu::Color) {
        let was = self.transparent();
        self.background = colour;
        self.dirty = true;
        let transparent = self.transparent();
        if transparent == was {
            return;
        }
        // WebGPU only. A WebGL2 canvas always composites by its alpha, which
        // an opaque clear leaves at one.
        let opaque_alpha = self.opaque_alpha;
        if let Target::Own(surface) = &mut self.target {
            surface.config.alpha_mode = if transparent {
                wgpu::CompositeAlphaMode::PreMultiplied
            } else {
                opaque_alpha
            };
            surface.reconfigure(&self.device);
        }
    }

    fn render(&mut self, now_ms: f64, copy: Copy) -> Result<Drawn, String> {
        let transparent = self.transparent();
        let (width, height) = self.size;
        let rendered = match &self.target {
            Target::Extra(extra) => {
                if !extra.stage.drawable() {
                    return Ok(Drawn::Skipped);
                }
                capped(self.size, extra.stage.size())
            }
            _ => self.size,
        };
        // The element's aspect, not the rendered one: the cap scales both axes
        // by the same factor, so the picture is the same shape either way.
        let aspect = width as f32 / height.max(1) as f32;
        let camera = self.camera.framing();
        let view_proj = create_orthographic_camera_at(camera.height, aspect, camera.center);

        let mut scene = self
            .scene
            .try_borrow_mut()
            .map_err(|_| "the scene is already borrowed on this frame".to_string())?;
        // The timestamp, not a `dt`: the scene derives the step, so a second canvas
        // in this animation frame advances nothing. Stale again while the puppet is
        // still moving.
        if scene.frame(now_ms, &mut self.list)? {
            self.dirty = true;
        }

        let needs_copy = matches!(self.target, Target::Main(_))
            && (scene.composed() || self.list.needs_copyable_target());
        match &mut self.target {
            Target::Extra(extra) => {
                extra.ensure(&self.device, rendered);
            }
            _ if transparent || needs_copy => {
                if self
                    .offscreen
                    .as_ref()
                    .is_none_or(|offscreen| offscreen.size != rendered)
                {
                    let (texture, view) = colour_target(&self.device, self.format, rendered);
                    let bind = self.blit.bind(&self.device, &view);
                    self.offscreen = Some(Offscreen {
                        texture,
                        view,
                        bind,
                        size: rendered,
                    });
                }
            }
            _ => self.offscreen = None,
        }

        let borrowed = match &self.target {
            Target::Own(_) => None,
            Target::Main(stage) => Some(stage.context()),
            Target::Extra(extra) => Some(extra.stage.context()),
        };
        let surface: &SurfaceContext = match (&self.target, &borrowed) {
            (Target::Own(context), _) => context,
            (_, Some(context)) => context,
            (_, None) => return Err("this viewport has no surface to present".to_string()),
        };
        let (frame, view) = match surface.acquire() {
            Acquired::Frame { frame, view } => (frame, view),
            Acquired::Skip => return Ok(Drawn::NoTexture),
            Acquired::Reconfigure => {
                if let Some(device) = scene.device() {
                    surface.reconfigure(device);
                }
                return Ok(Drawn::NoTexture);
            }
        };
        let target = match (&self.target, &self.offscreen) {
            (Target::Extra(extra), _) => RenderTarget::copyable(&extra.view),
            (_, Some(offscreen)) => RenderTarget::copyable(&offscreen.view),
            (Target::Own(_), None) => RenderTarget::copyable(&view),
            (Target::Main(_), None) => RenderTarget::new(&view),
        };

        let composed = scene.compose(target, rendered.1, self.background)?;
        let renderer = scene
            .renderer_mut()
            .ok_or("this viewport's player lost its renderer")?;

        // The device the capture below copies with: the frame holds the
        // renderer for as long as it owns the encoder.
        let device = renderer.device.clone();
        let queue = renderer.queue.clone();
        renderer.update_camera(view_proj);
        let mut done = if composed {
            renderer.frame().presentation()
        } else {
            renderer.frame().render(
                &[&self.list],
                target,
                &mut self.targets,
                Some(self.background),
            )
        };
        // The surface, written in the same submission as the frame that fills
        // it, so what is presented is this frame and not the last.
        match (&self.target, &self.offscreen) {
            (Target::Extra(extra), _) => {
                self.blit.draw(
                    done.encoder(),
                    &view,
                    &extra.bind,
                    rendered,
                    transparent,
                    wgpu::LoadOp::Load,
                );
            }
            (_, Some(offscreen)) => {
                // The surface texture is new this frame. Loading it makes wgpu
                // zero it in a pass of its own first; clearing here is the same
                // picture in one pass.
                self.blit.draw(
                    done.encoder(),
                    &view,
                    &offscreen.bind,
                    rendered,
                    transparent,
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                );
            }
            _ => {}
        }
        // Recorded into the same encoder as the pass above, so what is read
        // back is this frame and not the one before it. A transparent frame is
        // read before its conversion for the page, which costs it precision;
        // an opaque one on WebGL2 has only the canvas to read.
        let source = match (copy, &self.target, &self.offscreen) {
            (Copy::No, ..) => None,
            (_, Target::Extra(extra), _) if transparent => Some((&extra.texture, true)),
            (_, _, Some(offscreen)) if transparent => Some((&offscreen.texture, true)),
            (_, Target::Own(_), None) => Some((&frame.texture, false)),
            _ => None,
        };
        let capture = source.map(|(texture, premultiplied)| {
            Capture::record(&device, done.encoder(), texture, premultiplied)
        });
        done.submit();
        queue.present(frame);

        // The present above put an extra's picture on the tier's canvas. Take
        // it now, in this same task: the main view is about to draw over it,
        // and the browser must composite only that.
        if let Target::Extra(extra) = &self.target {
            // Told before the copy: the present clobbered the surface even if the copy
            // fails.
            extra.stage.clobber();
            extra.take_frame(rendered, (width, height))?;
        }
        Ok(Drawn::Rendered(capture))
    }
}

/// A requested backing store, at least one pixel and scaled down to fit a
/// surface this device will configure.
pub fn fit_device((width, height): (u32, u32), max_dimension: u32) -> (u32, u32) {
    capped(
        (width.max(1), height.max(1)),
        (max_dimension, max_dimension),
    )
}

/// `size` scaled down to fit `cap`, keeping its aspect.
fn capped((width, height): (u32, u32), (max_width, max_height): (u32, u32)) -> (u32, u32) {
    let scale = (max_width as f32 / width.max(1) as f32)
        .min(max_height as f32 / height.max(1) as f32)
        .min(1.0);
    if scale >= 1.0 {
        return (width, height);
    }
    (
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    )
}

#[derive(Clone, Copy)]
enum Copy {
    Yes,
    No,
}

enum Drawn {
    /// The surface refused a texture; it has been reconfigured.
    NoTexture,
    /// An extra whose main canvas has no backing store.
    Skipped,
    Rendered(Option<Capture>),
}

fn colour_target(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    (width, height): (u32, u32),
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("catchlight viewport target"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        // `COPY_SRC` for capturing a transparent frame.
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

/// The 2D context of `canvas`; fails if it already holds another kind.
fn context_2d(
    canvas: &web_sys::HtmlCanvasElement,
) -> Result<web_sys::CanvasRenderingContext2d, String> {
    canvas
        .get_context("2d")
        .map_err(|e| format!("this canvas refused a 2d context ({e:?})"))?
        .ok_or("this canvas has no 2d context; something else is already drawing it")?
        .dyn_into::<web_sys::CanvasRenderingContext2d>()
        .map_err(|_| "the canvas's 2d context is not one".to_string())
}

fn scratch_context(width: u32, height: u32) -> Result<web_sys::CanvasRenderingContext2d, String> {
    let canvas = web_sys::window()
        .and_then(|window| window.document())
        .ok_or("no document to make a canvas in")?
        .create_element("canvas")
        .map_err(|e| format!("no canvas element ({e:?})"))?
        .dyn_into::<web_sys::HtmlCanvasElement>()
        .map_err(|_| "the element made was not a canvas".to_string())?;
    canvas.set_width(width);
    canvas.set_height(height);
    context_2d(&canvas)
}

fn pixels_of(
    context: &web_sys::CanvasRenderingContext2d,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    let data = context
        .get_image_data(0.0, 0.0, f64::from(width), f64::from(height))
        .map_err(|e| format!("reading the canvas back failed ({e:?})"))?;
    Ok(data.data().0)
}

enum Readback {
    Mapping(Capture),
    Pixels(Vec<u8>, u32, u32),
}

fn frame_object(width: u32, height: u32, rgba: &[u8]) -> Result<JsValue, JsValue> {
    let frame = js_sys::Object::new();
    js_sys::Reflect::set(&frame, &"width".into(), &JsValue::from(width))?;
    js_sys::Reflect::set(&frame, &"height".into(), &JsValue::from(height))?;
    js_sys::Reflect::set(&frame, &"rgba".into(), &js_sys::Uint8Array::from(rgba))?;
    Ok(frame.into())
}

struct Capture {
    device: wgpu::Device,
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    /// The buffer's row stride, which `copyTextureToBuffer` rounds up to 256.
    bytes_per_row: u32,
    /// `bgra8unorm` on most GPUs, `rgba8unorm` on llvmpipe.
    swap_rb: bool,
    /// A transparent frame as rendered: premultiplied in linear light.
    premultiplied: bool,
}

impl Capture {
    /// The whole of `texture`.
    fn record(
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        premultiplied: bool,
    ) -> Self {
        let (width, height) = (texture.size().width, texture.size().height);
        let bytes_per_row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("catchlight viewport readback"),
            size: copied_bytes(bytes_per_row, (width, height)),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        Self {
            device: device.clone(),
            buffer,
            width,
            height,
            bytes_per_row,
            swap_rb: matches!(
                texture.format(),
                wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
            ),
            premultiplied,
        }
    }

    async fn finish(self) -> Result<JsValue, JsValue> {
        map_read(&self.device, &self.buffer).await?;
        let padded = self
            .buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|e| JsValue::from_str(&format!("reading the mapped buffer: {e}")))?;
        let row = self.width as usize * 4;
        let mut rgba = Vec::with_capacity(row * self.height as usize);
        for y in 0..self.height as usize {
            let at = y * self.bytes_per_row as usize;
            let Some(line) = padded.get(at..at + row) else {
                return Err(JsValue::from_str("the readback buffer is short of pixels"));
            };
            if self.swap_rb {
                for &[b, g, r, a] in line.as_chunks::<4>().0 {
                    rgba.extend_from_slice(&[r, g, b, a]);
                }
            } else {
                rgba.extend_from_slice(line);
            }
        }
        drop(padded);
        self.buffer.unmap();
        if self.premultiplied {
            catchlight_core::texture::unpremultiply_linear_from_srgb_inplace(&mut rgba);
        }

        frame_object(self.width, self.height, &rgba)
    }
}

/// The bytes a texture-to-buffer copy of `width` × `height` RGBA texels
/// writes: the last row carries no padding. A buffer of exactly this size is
/// wholly written by the copy; a larger one WebGL2 would have to zero first,
/// which Chromium reports as a discarded readback on every frame.
fn copied_bytes(bytes_per_row: u32, (width, height): (u32, u32)) -> u64 {
    u64::from(bytes_per_row) * u64::from(height.saturating_sub(1)) + u64::from(width) * 4
}

/// Milliseconds a mapping may take before it is given up. Measured in time,
/// not turns: a hidden tab runs timers about once a second, a busy one every
/// few milliseconds.
const MAP_TIMEOUT_MS: f64 = 2000.0;

/// `map_async` as a future: this crate has no executor. WebGPU settles a
/// mapping between tasks. WebGL2 settles it inside a poll once the GL fence
/// has signalled, which is never in the task that made it.
async fn map_read(device: &wgpu::Device, buffer: &wgpu::Buffer) -> Result<(), JsValue> {
    let settled = Rc::new(Cell::new(None));
    let settle = settled.clone();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| settle.set(Some(result)));
    let start = js_sys::Date::now();
    let mut turns = 0u32;
    loop {
        drop(device.poll(wgpu::PollType::Poll));
        if let Some(result) = settled.take() {
            return result.map_err(|e| {
                JsValue::from_str(&format!("mapping the readback buffer failed ({e})"))
            });
        }
        // Checked after a poll, so even a hidden tab polls past the deadline.
        let waited = js_sys::Date::now() - start;
        if waited >= MAP_TIMEOUT_MS {
            return Err(JsValue::from_str(&format!(
                "the GPU never handed the readback buffer over \
                 (waited {waited:.0} ms over {turns} turns)"
            )));
        }
        next_task().await?;
        turns += 1;
    }
}

/// Resolves in a later task, not a microtask: the browser settles nothing
/// before control returns to it.
async fn next_task() -> Result<(), JsValue> {
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        let scheduled = web_sys::window().and_then(|window| {
            window
                .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 4)
                .ok()
        });
        if scheduled.is_none() {
            drop(resolve.call0(&JsValue::NULL));
        }
    });
    wasm_bindgen_futures::JsFuture::from(promise).await?;
    Ok(())
}

#[wasm_bindgen]
pub struct Viewport {
    inner: Rc<RefCell<Inner>>,
    frames: Frames,
}

impl std::fmt::Debug for Viewport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct("Viewport");
        if let Ok(inner) = self.inner.try_borrow() {
            s.field("size", &inner.size).field("dirty", &inner.dirty);
        }
        s.finish_non_exhaustive()
    }
}

enum Frames {
    Own {
        tick: FrameCallback,
        pending: Rc<Cell<Option<i32>>>,
    },
    Tier {
        stage: Rc<GlStage>,
        main: bool,
    },
}

impl Viewport {
    /// The world point at the canvas's centre and the world size of the
    /// canvas, Y-up; `None` while a frame holds the viewport.
    pub(crate) fn world(&self) -> Option<(glam::Vec2, glam::Vec2)> {
        let inner = self.inner.try_borrow().ok()?;
        let (width, height) = inner.size;
        let aspect = width as f32 / height.max(1) as f32;
        let camera = inner.camera.framing();
        let extent = glam::Vec2::new(camera.height * aspect, camera.height);
        Some((camera.center, extent))
    }
}

#[wasm_bindgen]
impl Viewport {
    /// The world point `[x, y]`, Y-up, drawn at `(x, y)` on the canvas,
    /// fractions of it from its top-left, which may lie outside 0..1.
    /// `undefined` while a frame holds the viewport.
    #[must_use]
    #[wasm_bindgen(js_name = worldAt)]
    pub fn world_at(&self, x: f32, y: f32) -> Option<Vec<f32>> {
        let (center, extent) = self.world()?;
        let at = center + glam::Vec2::new(x - 0.5, 0.5 - y) * extent;
        Some(vec![at.x, at.y])
    }

    /// Where the world point `(x, y)`, Y-up, is drawn: `[x, y]` in fractions of
    /// the canvas from its top-left, which may lie outside 0..1. `undefined`
    /// while a frame holds the viewport.
    #[must_use]
    #[wasm_bindgen(js_name = canvasAt)]
    pub fn canvas_at(&self, x: f32, y: f32) -> Option<Vec<f32>> {
        let (center, extent) = self.world()?;
        let at = (glam::Vec2::new(x, y) - center) / extent;
        Some(vec![at.x + 0.5, 0.5 - at.y])
    }

    /// Draws `player` on `canvas` until [`Viewport::stop`]. The canvas's current
    /// `width`/`height` are the initial backing store.
    #[wasm_bindgen(constructor)]
    pub fn new(
        gpu: &Gpu,
        player: &Player,
        canvas: web_sys::HtmlCanvasElement,
    ) -> Result<Self, JsValue> {
        let max_dimension = gpu.context.device.limits().max_texture_dimension_2d;
        let size = fit_device((canvas.width(), canvas.height()), max_dimension);

        let (target, frames) = match &gpu.gl {
            // WebGL2, on the device's own canvas. The surface was configured
            // when the device was acquired, to whatever this canvas measured
            // then; a viewport built on it later may find it another size, and
            // a stencil sized to the canvas cannot be attached beside a
            // surface sized to the past.
            Some(stage) if stage.is_device_canvas(&canvas) => {
                stage.resize(&gpu.context.device, size);
                (
                    Target::Main(stage.clone()),
                    Frames::Tier {
                        stage: stage.clone(),
                        main: true,
                    },
                )
            }
            // WebGL2, on any other canvas: no surface is possible, so render to a texture
            // and borrow the main canvas's surface to present it.
            Some(stage) => {
                let extra = Extra::new(stage.clone(), &gpu.context.device, &canvas, size)
                    .map_err(|e| JsValue::from_str(&e))?;
                (
                    Target::Extra(extra),
                    Frames::Tier {
                        stage: stage.clone(),
                        main: false,
                    },
                )
            }
            None => {
                let surface = gpu.surface_for(canvas).map_err(|e| JsValue::from_str(&e))?;
                let mut surface = gpu
                    .context
                    .configure_surface(surface, size.0, size.1)
                    .map_err(|e| match e {
                        RendererError::SurfaceUnsupported => JsValue::from_str(
                            "this canvas has no surface format in common with the adapter",
                        ),
                        other => JsValue::from_str(&other.to_string()),
                    })?;
                // `COPY_SRC` lets `readback` copy an opaque frame. WebGPU only: a GL
                // surface refuses any usage but `RENDER_ATTACHMENT`.
                surface.config.usage |= wgpu::TextureUsages::COPY_SRC;
                surface.reconfigure(&gpu.context.device);
                (
                    Target::Own(surface),
                    Frames::Own {
                        tick: Rc::new(RefCell::new(None)),
                        pending: Rc::new(Cell::new(None)),
                    },
                )
            }
        };
        // One format for the tab, whichever tier chose it: a GL viewport takes
        // the tier's, and on WebGPU every canvas of one adapter agrees.
        let render_format = match &target {
            Target::Own(surface) => surface.render_format,
            Target::Main(stage) => stage.render_format(),
            Target::Extra(extra) => extra.stage.render_format(),
        };

        let opaque_alpha = match &target {
            Target::Own(surface) => surface.config.alpha_mode,
            _ => wgpu::CompositeAlphaMode::Opaque,
        };

        let shared = player.scene();
        shared
            .try_borrow_mut()
            .map_err(|_| JsValue::from_str("this player is busy drawing another canvas"))?
            .ensure_renderer(gpu, render_format)
            .map_err(|e| JsValue::from_str(&e))?;

        Ok(Self {
            inner: Rc::new(RefCell::new(Inner {
                scene: shared,
                target,
                targets: FrameTargets::new(),
                list: RenderList::default(),
                // Until `set_camera`, frame the origin at a height that suits a rig.
                camera: CameraMotion::new(Framing::centered(2.0)),
                camera_ms: None,
                background: CLEAR,
                size,
                max_dimension,
                dirty: true,
                last_ms: 0.0,
                device: gpu.context.device.clone(),
                blit: gpu.blit(render_format),
                format: render_format,
                opaque_alpha,
                offscreen: None,
            })),
            frames,
        })
    }

    /// Redraws the current frame at the last timestamp and answers it as
    /// `{ width, height, rgba }`: sRGB bytes in RGBA order with straight alpha,
    /// top row first. It is the frame as rendered, not as the page shows it.
    pub fn readback(&self) -> Result<js_sys::Promise, JsValue> {
        let readback = self
            .inner
            .try_borrow_mut()
            .map_err(|_| JsValue::from_str("this viewport is in the middle of a frame"))?
            .capture()
            .map_err(|e| JsValue::from_str(&e))?;
        Ok(match readback {
            Readback::Mapping(capture) => wasm_bindgen_futures::future_to_promise(capture.finish()),
            // Resolved rather than awaited: reading a canvas is synchronous,
            // and the caller is handed the same promise either way.
            Readback::Pixels(rgba, width, height) => {
                js_sys::Promise::resolve(&frame_object(width, height, &rgba)?)
            }
        })
    }

    /// Marks the picture stale; at most one frame follows.
    pub fn invalidate(&self) {
        self.inner.borrow_mut().dirty = true;
    }

    /// Reconfigures for a canvas whose backing store is now `width` × `height`
    /// **device** pixels. The caller sets `canvas.width`/`canvas.height` to the
    /// same two numbers.
    pub fn resize(&self, width: u32, height: u32) {
        let mut inner = self.inner.borrow_mut();
        let (width, height) = fit_device((width, height), inner.max_dimension);
        if inner.size == (width, height) {
            return;
        }
        inner.size = (width, height);
        inner.dirty = true;
        // Borrowed only for the handle: the target is this viewport's, the
        // device is the tab's, and the frame in flight may hold the scene.
        let Ok(scene) = inner.scene.try_borrow() else {
            return;
        };
        let device = scene.device().cloned();
        drop(scene);
        let Some(device) = device else {
            return;
        };
        match &mut inner.target {
            Target::Own(surface) => surface.resize(&device, width, height),
            Target::Main(stage) => stage.resize(&device, (width, height)),
            // Nothing here: an extra's texture is rebuilt by the next frame,
            // which is also where the cap is applied.
            Target::Extra(_) => {}
        }
    }

    /// Points the camera at `(center_x, center_y)` in world units, framing
    /// `height` world units vertically.
    #[wasm_bindgen(js_name = setCamera)]
    pub fn set_camera(&self, center_x: f32, center_y: f32, height: f32) {
        let mut inner = self.inner.borrow_mut();
        let to = Framing {
            center: glam::Vec2::new(center_x, center_y),
            height: height.max(f32::EPSILON),
        };
        if inner.camera.move_to(to, CameraTransition::CUT) {
            inner.camera_ms = None;
            inner.dirty = true;
        }
    }

    /// Duration is in seconds. Only this viewport moves.
    #[wasm_bindgen(js_name = moveCamera)]
    pub fn move_camera(
        &self,
        center_x: f32,
        center_y: f32,
        height: f32,
        duration: f64,
        easing: &str,
        fit: bool,
    ) -> Result<(), JsValue> {
        let transition = CameraTransition {
            duration: Duration::try_from_secs_f64(duration)
                .map_err(|_| JsValue::from_str("invalid camera move duration"))?,
            easing: match easing {
                "linear" => CameraEasing::Linear,
                "ease_in" => CameraEasing::EaseIn,
                "ease_out" => CameraEasing::EaseOut,
                "ease_in_out" => CameraEasing::EaseInOut,
                _ => return Err(JsValue::from_str("unknown camera easing")),
            },
        };
        let to = Framing {
            center: glam::Vec2::new(center_x, center_y),
            height,
        };
        let mut inner = self.inner.borrow_mut();
        let accepted = if fit {
            inner.camera.move_to_fit(to, transition)
        } else {
            inner.camera.move_to(to, transition)
        };
        if !accepted {
            return Err(JsValue::from_str("invalid camera destination"));
        }
        if !inner.camera.moving() {
            inner.camera_ms = None;
        }
        inner.dirty = true;
        Ok(())
    }

    /// Clears to an opaque sRGB colour, each channel 0..1.
    #[wasm_bindgen(js_name = setBackground)]
    pub fn set_background(&self, red: f32, green: f32, blue: f32) {
        self.inner.borrow_mut().clear_to(wgpu::Color {
            r: linear(red),
            g: linear(green),
            b: linear(blue),
            a: 1.0,
        });
    }

    /// Clears to nothing, so the page shows wherever the model does not draw,
    /// until [`Viewport::set_background`].
    #[wasm_bindgen(js_name = setTransparent)]
    pub fn set_transparent(&self) {
        self.inner.borrow_mut().clear_to(wgpu::Color::TRANSPARENT);
    }

    /// Starts the frame loop; idempotent.
    pub fn start(&self) {
        match &self.frames {
            Frames::Own { tick, pending } => {
                if pending.get().is_some() {
                    return;
                }
                let inner = self.inner.clone();
                let tick_for_closure = tick.clone();
                let pending_for_closure = pending.clone();
                let closure = Closure::<dyn FnMut(f64)>::new(move |now_ms: f64| {
                    // Cleared first: a `stop` from inside the frame (an error
                    // handler, a React unmount racing the callback) has to win
                    // over the reschedule below.
                    pending_for_closure.set(None);
                    if let Ok(mut borrowed) = inner.try_borrow_mut()
                        && let Err(message) = borrowed.frame(now_ms)
                    {
                        web_sys::console::error_1(&JsValue::from_str(&message));
                    }
                    if let Some(closure) = tick_for_closure.borrow().as_ref() {
                        pending_for_closure.set(request_frame(closure));
                    }
                });
                pending.set(request_frame(&closure));
                *tick.borrow_mut() = Some(closure);
            }
            Frames::Tier { stage, main } => stage.join(&self.inner, *main),
        }
    }

    /// Stops the frame loop; idempotent.
    pub fn stop(&self) {
        if let Ok(mut inner) = self.inner.try_borrow_mut() {
            inner.camera_ms = None;
        }
        match &self.frames {
            Frames::Own { tick, pending } => {
                if let Some(handle) = pending.take()
                    && let Some(window) = web_sys::window()
                {
                    window.cancel_animation_frame(handle).ok();
                }
                // Taken out before it drops: the browser is no longer holding
                // a call to it, and the closure captures this same cell, so
                // leaving it in place would be a cycle that keeps the GPU
                // resources alive forever.
                let callback = tick.borrow_mut().take();
                drop(callback);
            }
            Frames::Tier { stage, .. } => stage.leave(&self.inner),
        }
    }
}

/// `free()` from JavaScript lands here. Stopping first is what makes it safe:
/// a scheduled frame holding a freed closure is a trap in wasm, not an error,
/// and on the GL tier a stopped viewport is also one the tier stops driving.
impl Drop for Viewport {
    fn drop(&mut self) {
        self.stop();
    }
}

fn linear(srgb: f32) -> f64 {
    let srgb = f64::from(srgb).clamp(0.0, 1.0);
    if srgb <= 0.04045 {
        srgb / 12.92
    } else {
        ((srgb + 0.055) / 1.055).powf(2.4)
    }
}

fn request_frame(closure: &Closure<dyn FnMut(f64)>) -> Option<i32> {
    web_sys::window()?
        .request_animation_frame(closure.as_ref().unchecked_ref())
        .ok()
}

fn request_frame_from(tick: &FrameClosure) -> Option<i32> {
    request_frame(tick.borrow().as_ref()?)
}
