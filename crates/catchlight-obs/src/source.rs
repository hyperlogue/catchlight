//! The "Catchlight Stage" source: follows Stage's newest frame and draws
//! it.

use std::ffi::{CString, c_char, c_void};
#[cfg(target_os = "linux")]
use std::os::fd::AsFd;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use catchlight_frame_share::FOURCC_ABGR8888;
use catchlight_frame_share::{Frame, Pool, Receiver, SharedBuffer};

use crate::gl::{Fence, Fences};
use crate::in_flight::InFlight;
#[cfg(target_os = "linux")]
use crate::obs::Import;
use crate::obs::{self, Effect, Graphics, ObsData, ObsSource, SourceInfo, Texture};
use shared::Source;

/// How often to look for Stage while it is not there.
const RETRY: Duration = Duration::from_secs(1);

/// Shared buffers hold sRGB-encoded bytes with alpha premultiplied in
/// linear light, imported as plain RGBA8, so sampling returns the encoded
/// values: the shader decodes them. With the framebuffer encoding (OBS's
/// default, linear blending) the decoded colour is drawn as is; with
/// linear blending off, it is re-premultiplied in encoded space, which is
/// what OBS then blends in.
///
/// `IMAGE_TYPE` and `CHANNELS` are filled in per platform: see [`IMAGE`].
const EFFECT: &str = "
uniform float4x4 ViewProj;
uniform IMAGE_TYPE image;

sampler_state frame_sampler {
    Filter   = Linear;
    AddressU = Clamp;
    AddressV = Clamp;
};

struct VertInOut {
    float4 pos : POSITION;
    float2 uv  : TEXCOORD0;
};

VertInOut VSDraw(VertInOut vert_in)
{
    VertInOut vert_out;
    vert_out.pos = mul(float4(vert_in.pos.xyz, 1.0), ViewProj);
    vert_out.uv = vert_in.uv;
    return vert_out;
}

float decode_channel(float u)
{
    return (u <= 0.04045) ? (u / 12.92) : pow((u + 0.055) / 1.055, 2.4);
}

float encode_channel(float u)
{
    return (u <= 0.0031308) ? (12.92 * u) : (1.055 * pow(u, 1.0 / 2.4) - 0.055);
}

float3 decode(float3 v)
{
    return float3(decode_channel(v.r), decode_channel(v.g), decode_channel(v.b));
}

float3 encode(float3 v)
{
    return float3(encode_channel(v.r), encode_channel(v.g), encode_channel(v.b));
}

float4 PSLinear(VertInOut vert_in) : TARGET
{
    float4 rgba = image.Sample(frame_sampler, vert_in.uv).CHANNELS;
    return float4(decode(rgba.rgb), rgba.a);
}

float4 PSNonlinear(VertInOut vert_in) : TARGET
{
    float4 rgba = image.Sample(frame_sampler, vert_in.uv).CHANNELS;
    float3 straight = decode(rgba.rgb) / max(rgba.a, 0.0001);
    return float4(encode(straight) * rgba.a, rgba.a);
}

technique DrawLinear
{
    pass
    {
        vertex_shader = VSDraw(vert_in);
        pixel_shader  = PSLinear(vert_in);
    }
}

technique DrawNonlinear
{
    pass
    {
        vertex_shader = VSDraw(vert_in);
        pixel_shader  = PSNonlinear(vert_in);
    }
}
";

/// The imported texture's type, and the swizzle that reads R, G, B, A
/// from it.
#[cfg(target_os = "linux")]
const IMAGE: (&str, &str) = ("texture2d", "rgba");
/// OBS imports a surface on OpenGL as a rectangle texture, and as `BGRA`
/// though it holds R, G, B, A bytes.
#[cfg(target_os = "macos")]
const IMAGE: (&str, &str) = ("texture_rect", "bgra");

fn effect_source() -> CString {
    let text = EFFECT
        .replace("IMAGE_TYPE", IMAGE.0)
        .replace("CHANNELS", IMAGE.1);
    CString::new(text).unwrap_or_default()
}

pub fn info() -> SourceInfo {
    SourceInfo {
        id: c"catchlight_stage".as_ptr(),
        kind: obs::SOURCE_TYPE_INPUT,
        output_flags: obs::SOURCE_VIDEO | obs::SOURCE_CUSTOM_DRAW | obs::SOURCE_SRGB,
        get_name: Some(get_name),
        create: Some(create),
        destroy: Some(destroy),
        get_width: Some(get_width),
        get_height: Some(get_height),
        get_defaults: std::ptr::null(),
        get_properties: std::ptr::null(),
        update: std::ptr::null(),
        activate: std::ptr::null(),
        deactivate: std::ptr::null(),
        show: std::ptr::null(),
        hide: std::ptr::null(),
        video_tick: Some(video_tick),
        video_render: Some(video_render),
        unused: [std::ptr::null(); 30],
        version: 0,
    }
}

/// What this OBS can do with shared buffers.
struct Support {
    /// What to ask Stage for.
    modifiers: Vec<u64>,
    /// Whether OBS takes a modifier when importing. Without, it imports
    /// only the implicit layout, so Stage is asked for linear buffers.
    explicit: bool,
    fences: Fences,
}

/// A shared buffer as this source has it.
enum Imported {
    NotYet,
    Ready(Texture),
    Failed,
}

struct State {
    support: Result<Support, String>,
    receiver: Option<Receiver>,
    retry_at: Instant,
    /// The pool generation `imported` belongs to.
    generation: Option<u32>,
    imported: Vec<Imported>,
    /// Textures of a pool that is gone, to destroy in the graphics context.
    stale: Vec<Texture>,
    effect: Option<Result<Effect, ()>>,
    in_flight: InFlight<Fence>,
    newest: Option<Frame>,
    /// Draws since the last tick; a tick without any settles fences itself.
    rendered: bool,
    /// The last status logged, so each change is logged once.
    said: String,
}

/// The one way to reach a source's [`State`].
///
/// Every render holds the graphics context and then needs the state, and
/// OBS renders sources on threads of its own as well as its graphics
/// thread (screenshots, obs-websocket). So the graphics context is always
/// entered before the state is locked: [`Source::state`] takes the proof
/// of being inside it, and the guard cannot outlive that proof. Entering
/// the context again while holding the guard only nests, on the same
/// thread, so it cannot wait on anyone.
mod shared {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use super::State;
    use crate::obs::Graphics;

    pub struct Source {
        pub width: AtomicU32,
        pub height: AtomicU32,
        state: Mutex<State>,
    }

    impl Source {
        pub const fn new(state: State) -> Self {
            Self {
                width: AtomicU32::new(0),
                height: AtomicU32::new(0),
                state: Mutex::new(state),
            }
        }

        pub fn state<'g>(&'g self, _graphics: &'g Graphics<'_>) -> MutexGuard<'g, State> {
            self.state.lock().unwrap_or_else(PoisonError::into_inner)
        }

        pub fn set_size(&self, width: u32, height: u32) {
            self.width.store(width, Ordering::Relaxed);
            self.height.store(height, Ordering::Relaxed);
        }
    }
}

impl State {
    fn say(&mut self, message: String, problem: bool) {
        if message != self.said {
            if problem {
                obs::warn(&message);
            } else {
                obs::info(&message);
            }
            self.said = message;
        }
    }

    /// Lets go of Stage and every texture of its pool.
    fn disconnect(&mut self, source: &Source) {
        self.receiver = None;
        self.retire_pool();
        self.newest = None;
        self.generation = None;
        self.retry_at = Instant::now() + RETRY;
        source.set_size(0, 0);
    }

    fn retire_pool(&mut self) {
        for imported in self.imported.drain(..) {
            if let Imported::Ready(texture) = imported {
                self.stale.push(texture);
            }
        }
    }

    /// Connects, or reads what Stage sent. Never waits.
    fn follow(&mut self, source: &Source) {
        let Ok(support) = &self.support else {
            return;
        };
        if self.receiver.is_none() {
            if Instant::now() < self.retry_at {
                return;
            }
            self.retry_at = Instant::now() + RETRY;
            match Receiver::connect(&support.modifiers) {
                Ok(receiver) => {
                    self.receiver = Some(receiver);
                    self.say("connected to Catchlight Stage".into(), false);
                }
                Err(error) => {
                    self.say(format!("waiting for Catchlight Stage ({error})"), false);
                    return;
                }
            }
        }
        let Some(receiver) = &mut self.receiver else {
            return;
        };
        match receiver.receive() {
            Ok(received) => {
                if received.new_pool
                    && let Some(pool) = receiver.pool()
                {
                    let (generation, width, height, count) =
                        (pool.generation, pool.width, pool.height, pool.buffers.len());
                    self.retire_pool();
                    self.imported = (0..count).map(|_| Imported::NotYet).collect();
                    self.generation = Some(generation);
                    source.set_size(width, height);
                }
                self.newest = received.newest;
            }
            Err(error) => {
                self.say(format!("lost Catchlight Stage: {error}"), true);
                self.disconnect(source);
            }
        }
    }

    /// Destroys retired textures and forgets draws the GPU has finished.
    fn settle(&mut self, graphics: &Graphics<'_>) {
        for texture in self.stale.drain(..) {
            graphics.destroy_texture(texture);
        }
        if let Ok(support) = &self.support {
            let fences = support.fences;
            self.in_flight.settle(
                |fence| fences.passed(graphics, fence),
                |fence| fences.delete(graphics, fence),
            );
        }
    }

    fn tick(&mut self, source: &Source, graphics: &Graphics<'_>) {
        self.follow(source);
        // A hidden source is not drawn, so nothing else settles its fences.
        if !self.rendered && (!self.stale.is_empty() || !self.in_flight.is_empty()) {
            self.settle(graphics);
        }
        self.rendered = false;
        let keep = self
            .in_flight
            .keep_from(self.newest.map(|frame| frame.sequence));
        if let (Some(receiver), Some(keep)) = (&mut self.receiver, keep)
            && let Err(error) = receiver.latch(keep)
        {
            self.say(format!("lost Catchlight Stage: {error}"), true);
            self.disconnect(source);
        }
    }

    fn render(&mut self, graphics: &Graphics<'_>) {
        self.rendered = true;
        self.settle(graphics);
        let (Some(frame), Some(receiver), Ok(support)) =
            (self.newest, &self.receiver, &self.support)
        else {
            return;
        };
        let Some(pool) = receiver.pool() else {
            return;
        };
        if self.generation != Some(frame.generation) {
            return;
        }
        if self.effect.is_none() {
            let made = graphics.create_effect(&effect_source(), c"catchlight-stage.effect");
            if let Err(error) = &made {
                obs::error(&format!("could not build the drawing effect: {error}"));
            }
            self.effect = Some(made.map_err(drop));
        }
        let Some(Ok(effect)) = &self.effect else {
            return;
        };
        let (Some(slot), Some(buffer)) = (
            self.imported.get_mut(frame.buffer),
            pool.buffers.get(frame.buffer),
        ) else {
            return;
        };
        if matches!(slot, Imported::NotYet) {
            let imported = import(graphics, support, pool, buffer);
            *slot = match imported {
                Some(texture) => Imported::Ready(texture),
                None => {
                    obs::error(&format!(
                        "could not import a shared buffer ({}x{}, modifier {:#x})",
                        pool.width, pool.height, pool.modifier
                    ));
                    Imported::Failed
                }
            };
        }
        let Imported::Ready(texture) = slot else {
            return;
        };
        let linear = graphics.linear_srgb();
        let technique = if linear {
            c"DrawLinear"
        } else {
            c"DrawNonlinear"
        };
        graphics.draw(effect, technique, texture, pool.width, pool.height, linear);
        let fence = support.fences.place(graphics);
        self.in_flight.push(frame.sequence, fence);
    }

    fn release_all(&mut self, graphics: &Graphics<'_>) {
        self.retire_pool();
        for texture in self.stale.drain(..) {
            graphics.destroy_texture(texture);
        }
        if let Some(Ok(effect)) = self.effect.take() {
            graphics.destroy_effect(effect);
        }
        if let Ok(support) = &self.support {
            let fences = support.fences;
            for fence in self.in_flight.drain() {
                fences.delete(graphics, fence);
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn import(
    graphics: &Graphics<'_>,
    support: &Support,
    pool: &Pool,
    buffer: &SharedBuffer,
) -> Option<Texture> {
    let plane = buffer.planes.first()?;
    graphics.import(&Import {
        fd: plane.handle.as_fd(),
        width: pool.width,
        height: pool.height,
        fourcc: FOURCC_ABGR8888,
        stride: plane.stride,
        offset: plane.offset,
        modifier: support.explicit.then_some(pool.modifier),
    })
}

/// A surface carries its own size and layout, so only its port is needed.
#[cfg(target_os = "macos")]
fn import(
    graphics: &Graphics<'_>,
    _support: &Support,
    _pool: &Pool,
    buffer: &SharedBuffer,
) -> Option<Texture> {
    let plane = buffer.planes.first()?;
    graphics.import_surface(plane.handle.as_raw())
}

#[cfg(target_os = "macos")]
fn support() -> Result<Support, String> {
    let graphics = Graphics::enter();
    if !graphics.is_opengl() {
        return Err("OBS is drawing with Metal; choose OpenGL as the renderer \
             in Settings → Advanced and restart OBS"
            .into());
    }
    let fences = Fences::load()?;
    drop(graphics);
    Ok(Support {
        modifiers: vec![catchlight_frame_share::MODIFIER_LINEAR],
        explicit: false,
        fences,
    })
}

#[cfg(target_os = "linux")]
fn support() -> Result<Support, String> {
    let fences = Fences::load()?;
    let graphics = Graphics::enter();
    let modifiers = graphics
        .dmabuf_modifiers(FOURCC_ABGR8888)
        .ok_or("this OBS cannot import DMA-BUFs")?;
    drop(graphics);
    let explicit = !modifiers.is_empty();
    let modifiers = if explicit {
        modifiers
    } else {
        vec![catchlight_frame_share::MODIFIER_LINEAR]
    };
    Ok(Support {
        modifiers,
        explicit,
        fences,
    })
}

/// Runs a callback body, turning a panic into `fallback`: a panic must not
/// unwind into OBS.
fn guard<T>(fallback: T, body: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|_| {
        obs::error("a Catchlight Stage source callback panicked");
        fallback
    })
}

/// The source behind OBS's `data` pointer, if it is one.
///
/// # Safety
///
/// `data` must be null or a pointer `create` returned that `destroy` has
/// not yet been called with.
const unsafe fn source<'a>(data: *mut c_void) -> Option<&'a Source> {
    // SAFETY: per the contract, a non-null `data` points to a live `Source`
    // that OBS only frees through `destroy`.
    unsafe { data.cast::<Source>().as_ref() }
}

const unsafe extern "C" fn get_name(_: *mut c_void) -> *const c_char {
    c"Catchlight Stage".as_ptr()
}

unsafe extern "C" fn create(_: *mut ObsData, _: *mut ObsSource) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        let support = support();
        let mut state = State {
            support,
            receiver: None,
            retry_at: Instant::now(),
            generation: None,
            imported: Vec::new(),
            stale: Vec::new(),
            effect: None,
            in_flight: InFlight::default(),
            newest: None,
            rendered: false,
            said: String::new(),
        };
        match &state.support {
            Ok(support) if support.explicit => obs::info(&format!(
                "OBS can import {} buffer layouts",
                support.modifiers.len()
            )),
            Ok(_) if cfg!(target_os = "macos") => obs::info("ready to show IOSurfaces"),
            Ok(_) => obs::info("OBS imports only implicit buffer layouts; asking for linear ones"),
            Err(why) => {
                let why = why.clone();
                state.say(format!("cannot show Catchlight Stage here: {why}"), true);
            }
        }
        Box::into_raw(Box::new(Source::new(state))).cast()
    })
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    guard((), || {
        if data.is_null() {
            return;
        }
        // SAFETY: OBS calls `destroy` once, with a pointer `create`
        // returned, after its last other callback for this source.
        let source = unsafe { Box::from_raw(data.cast::<Source>()) };
        let graphics = Graphics::enter();
        source.state(&graphics).release_all(&graphics);
    });
}

unsafe extern "C" fn get_width(data: *mut c_void) -> u32 {
    guard(0, || {
        // SAFETY: OBS passes the pointer `create` returned.
        unsafe { source(data) }.map_or(0, |source| source.width.load(Ordering::Relaxed))
    })
}

unsafe extern "C" fn get_height(data: *mut c_void) -> u32 {
    guard(0, || {
        // SAFETY: OBS passes the pointer `create` returned.
        unsafe { source(data) }.map_or(0, |source| source.height.load(Ordering::Relaxed))
    })
}

unsafe extern "C" fn video_tick(data: *mut c_void, _seconds: f32) {
    guard((), || {
        // SAFETY: OBS passes the pointer `create` returned.
        if let Some(source) = unsafe { source(data) } {
            // Ticks run on the graphics thread, just outside the context.
            let graphics = Graphics::enter();
            source.state(&graphics).tick(source, &graphics);
        }
    });
}

unsafe extern "C" fn video_render(data: *mut c_void, _effect: *mut obs::GsEffect) {
    guard((), || {
        // SAFETY: OBS passes the pointer `create` returned.
        if let Some(source) = unsafe { source(data) } {
            // SAFETY: this is a `video_render` callback, which OBS makes
            // inside its graphics context.
            let graphics = unsafe { Graphics::current() };
            source.state(&graphics).render(&graphics);
        }
    });
}
