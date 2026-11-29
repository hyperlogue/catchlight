//! Linux: Vulkan images exported as DMA-BUFs, passed over a Unix-domain
//! socket.

mod socket;
#[cfg(feature = "send")]
mod vulkan;

#[cfg(any(feature = "send", test))]
pub use socket::Listener;
pub use socket::{Connection, Received, default_address};
#[cfg(feature = "send")]
pub use vulkan::{ExportedBuffer, Exporter, request_device};

/// What a receiver imports a plane through: a DMA-BUF file descriptor.
pub type Handle = std::os::fd::OwnedFd;

#[cfg(test)]
pub mod testing {
    use std::os::fd::OwnedFd;
    use std::path::{Path, PathBuf};

    pub fn address(dir: &Path) -> PathBuf {
        dir.join("stage.sock")
    }

    /// A descriptor to share in a test message.
    pub fn handle() -> OwnedFd {
        std::fs::File::open("/dev/null").unwrap().into()
    }
}
