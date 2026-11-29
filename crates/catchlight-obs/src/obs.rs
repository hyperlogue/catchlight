//! The few parts of libobs this plugin uses, declared by hand, and safe
//! wrappers over them.
//!
//! Symbols are left undefined and bound to the running OBS when it loads
//! the plugin. Layouts and constants match libobs 30.0 and later, which
//! only ever append to them.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::marker::PhantomData;
use std::ptr::NonNull;

#[repr(C)]
pub struct ObsSource {
    _opaque: [u8; 0],
}
#[repr(C)]
pub struct ObsData {
    _opaque: [u8; 0],
}
#[repr(C)]
pub struct ObsModule {
    _opaque: [u8; 0],
}
#[repr(C)]
pub struct GsTexture {
    _opaque: [u8; 0],
}
#[repr(C)]
pub struct GsEffect {
    _opaque: [u8; 0],
}
#[repr(C)]
pub struct GsEffectParam {
    _opaque: [u8; 0],
}

/// `MAKE_SEMANTIC_VERSION(30, 0, 0)`: the oldest libobs whose API this
/// plugin is written against.
pub const API_VERSION: u32 = 30 << 24;

pub const SOURCE_TYPE_INPUT: c_int = 0;
pub const SOURCE_VIDEO: u32 = 1 << 0;
pub const SOURCE_CUSTOM_DRAW: u32 = 1 << 3;
pub const SOURCE_SRGB: u32 = 1 << 15;

const LOG_ERROR: c_int = 100;
const LOG_WARNING: c_int = 200;
const LOG_INFO: c_int = 300;

#[cfg(target_os = "linux")]
const GS_RGBA: c_int = 3;
#[cfg(target_os = "macos")]
const GS_DEVICE_OPENGL: c_int = 1;
const GS_BLEND_ONE: c_int = 1;
const GS_BLEND_INVSRCALPHA: c_int = 5;
#[cfg(target_os = "linux")]
const GS_DMABUF_FLAG_IMPLICIT_MODIFIERS_SUPPORTED: c_int = 1 << 0;

pub type GetName = unsafe extern "C" fn(*mut c_void) -> *const c_char;
pub type Create = unsafe extern "C" fn(*mut ObsData, *mut ObsSource) -> *mut c_void;
pub type Destroy = unsafe extern "C" fn(*mut c_void);
pub type GetSize = unsafe extern "C" fn(*mut c_void) -> u32;
pub type VideoTick = unsafe extern "C" fn(*mut c_void, f32);
pub type VideoRender = unsafe extern "C" fn(*mut c_void, *mut GsEffect);

/// The leading part of `struct obs_source_info`, through `version`.
/// libobs reads `version` whatever size it is told, so the struct must
/// reach it; everything this plugin leaves unset in between is null.
#[repr(C)]
pub struct SourceInfo {
    pub id: *const c_char,
    pub kind: c_int,
    pub output_flags: u32,
    pub get_name: Option<GetName>,
    pub create: Option<Create>,
    pub destroy: Option<Destroy>,
    pub get_width: Option<GetSize>,
    pub get_height: Option<GetSize>,
    pub get_defaults: *const c_void,
    pub get_properties: *const c_void,
    pub update: *const c_void,
    pub activate: *const c_void,
    pub deactivate: *const c_void,
    pub show: *const c_void,
    pub hide: *const c_void,
    pub video_tick: Option<VideoTick>,
    pub video_render: Option<VideoRender>,
    /// `filter_video` through `media_get_state`.
    pub unused: [*const c_void; 30],
    pub version: u32,
}

// Offsets measured from libobs 32.2.1's own header with `offsetof`; the
// fields have not moved since 30.0. Pointers are 8 bytes on every target
// OBS ships for.
const _: () = {
    assert!(size_of::<usize>() == 8);
    assert!(std::mem::offset_of!(SourceInfo, video_render) == 120);
    assert!(std::mem::offset_of!(SourceInfo, version) == 368);
};

#[cfg_attr(windows, link(name = "obs", kind = "raw-dylib"))]
unsafe extern "C" {
    fn obs_register_source_s(info: *const SourceInfo, size: usize);
    fn blog(level: c_int, format: *const c_char, ...);
    fn bfree(ptr: *mut c_void);
    fn obs_enter_graphics();
    fn obs_leave_graphics();

    fn gs_effect_create(
        source: *const c_char,
        name: *const c_char,
        error: *mut *mut c_char,
    ) -> *mut GsEffect;
    fn gs_effect_destroy(effect: *mut GsEffect);
    fn gs_effect_get_param_by_name(
        effect: *const GsEffect,
        name: *const c_char,
    ) -> *mut GsEffectParam;
    fn gs_effect_set_texture(param: *mut GsEffectParam, texture: *mut GsTexture);
    fn gs_effect_loop(effect: *mut GsEffect, technique: *const c_char) -> bool;
    fn gs_draw_sprite(texture: *mut GsTexture, flip: u32, width: u32, height: u32);
    fn gs_blend_state_push();
    fn gs_blend_state_pop();
    fn gs_blend_function(source: c_int, destination: c_int);
    fn gs_enable_framebuffer_srgb(enable: bool);
    fn gs_framebuffer_srgb_enabled() -> bool;
    fn gs_get_linear_srgb() -> bool;
    fn gs_texture_destroy(texture: *mut GsTexture);
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn gs_get_device_type() -> c_int;
    fn gs_texture_create_from_iosurface(surface: *mut c_void) -> *mut GsTexture;
}

#[cfg(target_os = "macos")]
#[link(name = "IOSurface", kind = "framework")]
unsafe extern "C" {
    fn IOSurfaceLookupFromMachPort(port: u32) -> *mut c_void;
}

#[cfg(target_os = "macos")]
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *const c_void);
}

#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn gs_texture_create_from_dmabuf(
        width: u32,
        height: u32,
        fourcc: u32,
        format: c_int,
        planes: u32,
        fds: *const c_int,
        strides: *const u32,
        offsets: *const u32,
        modifiers: *const u64,
    ) -> *mut GsTexture;
    fn gs_query_dmabuf_capabilities(
        flags: *mut c_int,
        formats: *mut *mut u32,
        count: *mut usize,
    ) -> bool;
    fn gs_query_dmabuf_modifiers_for_format(
        fourcc: u32,
        modifiers: *mut *mut u64,
        count: *mut usize,
    ) -> bool;
}

/// Registers a source type. Only valid inside `obs_module_load`, which is
/// the only caller.
pub fn register_source(info: &SourceInfo) {
    // SAFETY: `info` is a complete, correctly laid out prefix of
    // `obs_source_info` (checked above) of exactly the size passed; libobs
    // copies it and duplicates `id`, keeping only the `'static` name string
    // and the callbacks, which live as long as the plugin.
    unsafe { obs_register_source_s(info, size_of::<SourceInfo>()) };
}

pub fn info(message: &str) {
    log(LOG_INFO, message);
}

pub fn warn(message: &str) {
    log(LOG_WARNING, message);
}

pub fn error(message: &str) {
    log(LOG_ERROR, message);
}

fn log(level: c_int, message: &str) {
    let text = format!("[catchlight] {message}").replace('\0', " ");
    let Ok(text) = CString::new(text) else {
        return;
    };
    // SAFETY: a constant "%s" format with one NUL-terminated string
    // argument, as `blog`'s printf contract requires.
    unsafe { blog(level, c"%s".as_ptr(), text.as_ptr()) };
}

/// Proof that this thread is inside OBS's graphics context, which every
/// `gs_` call requires.
pub struct Graphics<'a> {
    entered: bool,
    _context: PhantomData<&'a ()>,
    /// Graphics contexts belong to one thread.
    _not_send: PhantomData<*const ()>,
}

impl Graphics<'_> {
    /// Enters the graphics context until the returned value is dropped.
    pub fn enter() -> Self {
        // SAFETY: may be called from any thread; it blocks until the
        // context is free, and only nests on a thread already inside it.
        unsafe { obs_enter_graphics() };
        Self {
            entered: true,
            _context: PhantomData,
            _not_send: PhantomData,
        }
    }

    /// The context OBS has already entered for a `video_render` callback.
    ///
    /// # Safety
    ///
    /// Only inside a `video_render` callback, for the length of the call.
    pub const unsafe fn current() -> Self {
        Self {
            entered: false,
            _context: PhantomData,
            _not_send: PhantomData,
        }
    }

    /// Whether OBS draws through OpenGL, the only renderer whose fences
    /// this plugin can poll. Linux has no other.
    #[cfg(target_os = "macos")]
    pub fn is_opengl(&self) -> bool {
        // SAFETY: inside the graphics context.
        unsafe { gs_get_device_type() == GS_DEVICE_OPENGL }
    }

    /// Imports the `IOSurface` behind `port`, a send right the caller
    /// holds, as a texture. OBS takes it for `BGRA` whatever its contents,
    /// and on OpenGL as a rectangle texture, sampled in pixels.
    #[cfg(target_os = "macos")]
    pub fn import_surface(&self, port: u32) -> Option<Texture> {
        // SAFETY: looking a port up has no preconditions; the surface comes
        // back retained, or null.
        let surface = NonNull::new(unsafe { IOSurfaceLookupFromMachPort(port) })?;
        // SAFETY: inside the graphics context, with a live surface. The
        // texture does not take the reference, so `Texture` keeps it.
        let texture = unsafe { gs_texture_create_from_iosurface(surface.as_ptr()) };
        match NonNull::new(texture) {
            Some(texture) => Some(Texture { texture, surface }),
            None => {
                // SAFETY: releases the lookup's reference, used by nothing.
                unsafe { CFRelease(surface.as_ptr()) };
                None
            }
        }
    }

    /// Whether OBS can import DMA-BUFs here, and the modifiers it can
    /// import `fourcc` with. An empty list with `true` means it imports
    /// only buffers without an explicit modifier.
    #[cfg(target_os = "linux")]
    pub fn dmabuf_modifiers(&self, fourcc: u32) -> Option<Vec<u64>> {
        let mut flags: c_int = 0;
        let mut formats: *mut u32 = std::ptr::null_mut();
        let mut format_count: usize = 0;
        // SAFETY: inside the graphics context; the out-pointers are valid
        // for writes, and the list libobs allocates is freed with `bfree`.
        let capable = unsafe {
            let capable = gs_query_dmabuf_capabilities(
                &raw mut flags,
                &raw mut formats,
                &raw mut format_count,
            );
            bfree(formats.cast());
            capable
        };
        if !capable && flags & GS_DMABUF_FLAG_IMPLICIT_MODIFIERS_SUPPORTED == 0 {
            return None;
        }
        let mut list: *mut u64 = std::ptr::null_mut();
        let mut count: usize = 0;
        // SAFETY: as above.
        let queried =
            unsafe { gs_query_dmabuf_modifiers_for_format(fourcc, &raw mut list, &raw mut count) };
        let modifiers = if queried && !list.is_null() {
            // SAFETY: libobs filled `list` with `count` modifiers.
            unsafe { std::slice::from_raw_parts(list, count) }.to_vec()
        } else {
            Vec::new()
        };
        // SAFETY: `list` is null or was allocated by libobs for the caller.
        unsafe { bfree(list.cast()) };
        Some(modifiers)
    }

    /// Imports a single-plane DMA-BUF of RGBA bytes as a texture.
    #[cfg(target_os = "linux")]
    pub fn import(&self, buffer: &Import<'_>) -> Option<Texture> {
        use std::os::fd::AsRawFd;
        let fd = buffer.fd.as_raw_fd();
        let modifier = buffer.modifier;
        // SAFETY: inside the graphics context; each array holds one entry
        // for the single plane, `fd` is open for the duration (the caller
        // borrows it) and EGL takes its own reference rather than the
        // descriptor. A null modifier pointer asks for the implicit layout.
        let texture = unsafe {
            gs_texture_create_from_dmabuf(
                buffer.width,
                buffer.height,
                buffer.fourcc,
                GS_RGBA,
                1,
                &raw const fd,
                &raw const buffer.stride,
                &raw const buffer.offset,
                modifier
                    .as_ref()
                    .map_or(std::ptr::null(), std::ptr::from_ref),
            )
        };
        NonNull::new(texture).map(|texture| Texture { texture })
    }

    pub fn create_effect(&self, source: &CStr, name: &CStr) -> Result<Effect, String> {
        let mut error: *mut c_char = std::ptr::null_mut();
        // SAFETY: inside the graphics context, with NUL-terminated strings
        // and a valid out-pointer; libobs allocates any error message.
        let effect = unsafe { gs_effect_create(source.as_ptr(), name.as_ptr(), &raw mut error) };
        let message = if error.is_null() {
            String::new()
        } else {
            // SAFETY: libobs returns a NUL-terminated string it allocated,
            // freed here with its own allocator.
            let text = unsafe { CStr::from_ptr(error) }
                .to_string_lossy()
                .into_owned();
            // SAFETY: as above.
            unsafe { bfree(error.cast()) };
            text
        };
        NonNull::new(effect).map(Effect).ok_or(message)
    }

    pub fn destroy_texture(&self, texture: Texture) {
        // SAFETY: inside the graphics context; `Texture` is only made from a
        // texture libobs created and is consumed here, so it is destroyed
        // once.
        unsafe { gs_texture_destroy(texture.texture.as_ptr()) };
        // SAFETY: the surface's one reference, released once, after the
        // texture that read it.
        #[cfg(target_os = "macos")]
        unsafe {
            CFRelease(texture.surface.as_ptr());
        }
    }

    pub fn destroy_effect(&self, effect: Effect) {
        // SAFETY: as for textures.
        unsafe { gs_effect_destroy(effect.0.as_ptr()) };
    }

    /// Whether this draw blends in linear light: true unless the scene
    /// item's blending is set to "SRGB Off" or a filter without sRGB
    /// support is drawing the source.
    pub fn linear_srgb(&self) -> bool {
        // SAFETY: inside the graphics context.
        unsafe { gs_get_linear_srgb() }
    }

    /// Draws `texture` at `width` x `height` through `technique` of
    /// `effect`, blending premultiplied alpha over what is already there,
    /// with the framebuffer encoding to sRGB when `linear` is set.
    pub fn draw(
        &self,
        effect: &Effect,
        technique: &CStr,
        texture: &Texture,
        width: u32,
        height: u32,
        linear: bool,
    ) {
        // SAFETY: inside the graphics context, with live objects; every
        // state pushed or changed here is restored before returning.
        unsafe {
            let previous = gs_framebuffer_srgb_enabled();
            gs_enable_framebuffer_srgb(linear);
            gs_blend_state_push();
            gs_blend_function(GS_BLEND_ONE, GS_BLEND_INVSRCALPHA);
            let image = gs_effect_get_param_by_name(effect.0.as_ptr(), c"image".as_ptr());
            if !image.is_null() {
                gs_effect_set_texture(image, texture.texture.as_ptr());
                while gs_effect_loop(effect.0.as_ptr(), technique.as_ptr()) {
                    gs_draw_sprite(texture.texture.as_ptr(), 0, width, height);
                }
            }
            gs_blend_state_pop();
            gs_enable_framebuffer_srgb(previous);
        }
    }
}

impl Drop for Graphics<'_> {
    fn drop(&mut self) {
        if self.entered {
            // SAFETY: balances the `obs_enter_graphics` of `enter`, on the
            // same thread (`Graphics` is not `Send`).
            unsafe { obs_leave_graphics() };
        }
    }
}

/// What to import a shared buffer as.
#[cfg(target_os = "linux")]
pub struct Import<'a> {
    pub fd: std::os::fd::BorrowedFd<'a>,
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub stride: u32,
    pub offset: u32,
    /// `None` for the implicit layout.
    pub modifier: Option<u64>,
}

/// A libobs texture. Only destroyed through [`Graphics::destroy_texture`].
#[derive(Debug)]
pub struct Texture {
    texture: NonNull<GsTexture>,
    /// The `IOSurface` the texture shows, held until it is destroyed.
    #[cfg(target_os = "macos")]
    surface: NonNull<c_void>,
}

/// A libobs effect. Only destroyed through [`Graphics::destroy_effect`].
#[derive(Debug)]
pub struct Effect(NonNull<GsEffect>);
