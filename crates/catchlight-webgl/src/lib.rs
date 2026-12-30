//! wgpu over WebGL2, as far as the renderer and the player use it.
//!
//! wgpu's own WebGL2 backend brings wgpu-core and a WGSL compiler along, over
//! two fifths of the player. This one plugs into wgpu's `custom` backend. Its
//! shaders come translated, by `cargo xtask generate shaders`, and it checks
//! nothing: the same calls pass validation on WebGPU and in the renderer's
//! native tests.
//!
//! Passes are recorded and run at submit, because wgpu lets a buffer be
//! written between the two.

#![cfg(target_arch = "wasm32")]

mod commands;
mod context;
mod device;
mod glsl;
mod resources;
mod shader;
mod surface;

pub use device::instance;

/// Reports what this backend does not do, or a browser refused.
fn complain(message: &str) {
    web_sys::console::error_1(&format!("catchlight: WebGL2: {message}").into());
}

/// `Debug` for types wgpu asks it of, in as few bytes as it takes.
macro_rules! opaque {
    ($($name:ident),* $(,)?) => {$(
        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(stringify!($name))
            }
        }
    )*};
}
use opaque;

/// The implementation of `$wanted` that a wgpu handle holds, or a return.
/// Every handle a device of this backend is given is one it made.
macro_rules! ours {
    ($handle:expr, $wanted:ty $(, $otherwise:expr)?) => {
        match $handle.as_custom::<$wanted>() {
            Some(found) => &found.0,
            None => return $($otherwise)?,
        }
    };
}
use ours;
