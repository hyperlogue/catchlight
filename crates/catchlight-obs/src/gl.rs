//! GL fences in OBS's own context, to learn when the GPU has finished
//! reading a shared buffer. libobs offers no fence it can poll without
//! waiting, so the entry points come from the GL library OBS has loaded:
//! through EGL on Linux, straight from the OpenGL framework on macOS.

#[cfg(target_os = "linux")]
use std::ffi::c_char;
use std::ffi::{CStr, c_void};

use crate::obs::Graphics;

const GL_SYNC_GPU_COMMANDS_COMPLETE: u32 = 0x9117;
const GL_SYNC_FLUSH_COMMANDS_BIT: u32 = 0x0000_0001;
const GL_ALREADY_SIGNALED: u32 = 0x911A;
const GL_CONDITION_SATISFIED: u32 = 0x911C;
const GL_WAIT_FAILED: u32 = 0x911D;

type FenceSync = unsafe extern "C" fn(condition: u32, flags: u32) -> *const c_void;
type ClientWaitSync = unsafe extern "C" fn(sync: *const c_void, flags: u32, timeout: u64) -> u32;
type DeleteSync = unsafe extern "C" fn(sync: *const c_void);
#[cfg(target_os = "linux")]
type GetProcAddress = unsafe extern "C" fn(name: *const c_char) -> *mut c_void;

/// The three fence entry points of OBS's GL context.
#[derive(Debug, Clone, Copy)]
pub struct Fences {
    fence_sync: FenceSync,
    client_wait_sync: ClientWaitSync,
    delete_sync: DeleteSync,
}

/// A fence placed after a draw.
#[derive(Debug)]
pub struct Fence(*const c_void);

impl Fences {
    /// Finds the entry points, or says why they are missing.
    pub fn load() -> Result<Self, String> {
        let find = finder()?;
        let (fence_sync, client_wait_sync, delete_sync) = (
            find(c"glFenceSync")?,
            find(c"glClientWaitSync")?,
            find(c"glDeleteSync")?,
        );
        // SAFETY: each pointer is the GL 3.2 entry point of that name, whose
        // C signature these types spell out.
        unsafe {
            Ok(Self {
                fence_sync: std::mem::transmute::<*mut c_void, FenceSync>(fence_sync),
                client_wait_sync: std::mem::transmute::<*mut c_void, ClientWaitSync>(
                    client_wait_sync,
                ),
                delete_sync: std::mem::transmute::<*mut c_void, DeleteSync>(delete_sync),
            })
        }
    }

    /// A fence after every GL command issued so far in this context.
    pub fn place(&self, _graphics: &Graphics<'_>) -> Option<Fence> {
        // SAFETY: inside OBS's graphics context (the token proves it), with
        // the only condition and flags GL defines for this call.
        let sync = unsafe { (self.fence_sync)(GL_SYNC_GPU_COMMANDS_COMPLETE, 0) };
        (!sync.is_null()).then_some(Fence(sync))
    }

    /// Whether the GPU has passed `fence`, without waiting. A fence GL
    /// cannot wait on counts as passed, so a broken fence cannot hold a
    /// buffer forever.
    pub fn passed(&self, _graphics: &Graphics<'_>, fence: &Fence) -> bool {
        // SAFETY: inside the graphics context, with a fence this context
        // made and has not deleted; a zero timeout never blocks.
        let status = unsafe { (self.client_wait_sync)(fence.0, GL_SYNC_FLUSH_COMMANDS_BIT, 0) };
        matches!(
            status,
            GL_ALREADY_SIGNALED | GL_CONDITION_SATISFIED | GL_WAIT_FAILED
        )
    }

    pub fn delete(&self, _graphics: &Graphics<'_>, fence: Fence) {
        // SAFETY: inside the graphics context; `Fence` is consumed, so each
        // is deleted once.
        unsafe { (self.delete_sync)(fence.0) };
    }
}

/// Looks GL entry points up by name. Only OBS's OpenGL renderer on EGL
/// has them, which is the only one on Linux.
#[cfg(target_os = "linux")]
fn finder() -> Result<impl Fn(&CStr) -> Result<*mut c_void, String>, String> {
    let egl = open_loaded(c"libEGL.so.1").ok_or("OBS has not loaded libEGL")?;
    // SAFETY: `egl` is a handle `dlopen` returned and nothing closes; the
    // symbol is looked up by its NUL-terminated name.
    let lookup = unsafe { libc::dlsym(egl, c"eglGetProcAddress".as_ptr()) };
    if lookup.is_null() {
        return Err("libEGL has no eglGetProcAddress".into());
    }
    // SAFETY: `eglGetProcAddress` has exactly this signature.
    let lookup: GetProcAddress = unsafe { std::mem::transmute(lookup) };
    Ok(move |name: &CStr| {
        // SAFETY: a NUL-terminated name; EGL returns null or the entry point
        // of the current client API's function of that name.
        let found = unsafe { lookup(name.as_ptr()) };
        if found.is_null() {
            Err(format!("GL has no {}", name.to_string_lossy()))
        } else {
            Ok(found)
        }
    })
}

/// Looks GL entry points up by name in the OpenGL framework, which exports
/// every function of the core profile OBS's renderer creates.
#[cfg(target_os = "macos")]
fn finder() -> Result<impl Fn(&CStr) -> Result<*mut c_void, String>, String> {
    let gl = open_loaded(c"/System/Library/Frameworks/OpenGL.framework/OpenGL")
        .ok_or("OBS has not loaded OpenGL")?;
    Ok(move |name: &CStr| {
        // SAFETY: `gl` is a handle `dlopen` returned and nothing closes; the
        // symbol is looked up by its NUL-terminated name.
        let found = unsafe { libc::dlsym(gl, name.as_ptr()) };
        if found.is_null() {
            Err(format!("GL has no {}", name.to_string_lossy()))
        } else {
            Ok(found)
        }
    })
}

/// A library already in the process, without loading it if it is not.
fn open_loaded(name: &CStr) -> Option<*mut c_void> {
    // SAFETY: `RTLD_NOLOAD` only looks the library up; the handle is never
    // closed, so the library stays loaded while the plugin uses it.
    let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD) };
    (!handle.is_null()).then_some(handle)
}
