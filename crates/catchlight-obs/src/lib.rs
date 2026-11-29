//! An OBS Studio source, "Catchlight Stage", that shows the frames
//! Catchlight Stage performs, read straight from Stage's GPU memory.
//!
//! OBS finds the module entry points below by name. Each callback catches
//! any panic before it can unwind into OBS.

#[cfg(not(test))]
mod obs;

#[cfg(all(any(target_os = "linux", target_os = "macos"), not(test)))]
mod gl;
mod in_flight;
#[cfg(all(any(target_os = "linux", target_os = "macos"), not(test)))]
mod source;

#[cfg(not(test))]
mod module {
    use std::ffi::c_char;
    use std::panic::catch_unwind;
    use std::sync::atomic::{AtomicPtr, Ordering};

    use crate::obs::{self, ObsModule};

    static MODULE: AtomicPtr<ObsModule> = AtomicPtr::new(std::ptr::null_mut());

    // SAFETY: OBS looks these names up in the plugin; nothing else in the
    // process defines them, because every plugin is loaded on its own.
    #[unsafe(no_mangle)]
    pub extern "C" fn obs_module_set_pointer(module: *mut ObsModule) {
        MODULE.store(module, Ordering::Relaxed);
    }

    // SAFETY: as above.
    #[unsafe(no_mangle)]
    pub const extern "C" fn obs_module_ver() -> u32 {
        obs::API_VERSION
    }

    // SAFETY: as above.
    #[unsafe(no_mangle)]
    pub const extern "C" fn obs_module_name() -> *const c_char {
        c"Catchlight Stage".as_ptr()
    }

    // SAFETY: as above.
    #[unsafe(no_mangle)]
    pub const extern "C" fn obs_module_description() -> *const c_char {
        c"Shows the puppet Catchlight Stage performs".as_ptr()
    }

    // SAFETY: as above.
    #[unsafe(no_mangle)]
    pub extern "C" fn obs_module_load() -> bool {
        catch_unwind(|| {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                obs::register_source(&crate::source::info());
                obs::info(concat!("loaded version ", env!("CARGO_PKG_VERSION")));
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            obs::warn("showing Catchlight Stage in OBS is not available on this platform yet");
            true
        })
        .unwrap_or(false)
    }
}
