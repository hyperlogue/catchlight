//! macOS: Metal textures backed by `IOSurface`s, whose Mach ports travel
//! in Mach messages.

mod mach;
#[cfg(feature = "send")]
mod metal;

#[cfg(any(feature = "send", test))]
pub use mach::Listener;
pub use mach::{Connection, Received, default_address};
#[cfg(feature = "send")]
pub use metal::{ExportedBuffer, Exporter, request_device};

/// What a receiver imports a plane through: a send right to an
/// `IOSurface`'s Mach port, for `IOSurfaceLookupFromMachPort`.
pub type Handle = mach::SendRight;

#[cfg(test)]
pub mod testing {
    use std::path::{Path, PathBuf};

    pub use super::mach::tests::{handle, unique_address};

    /// A fresh address; a service name has no directory to live in.
    pub fn address(_dir: &Path) -> PathBuf {
        unique_address()
    }
}
