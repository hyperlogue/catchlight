//! Linux: Vulkan images exported as DMA-BUFs, passed over a Unix-domain
//! socket.

mod socket;
mod vulkan;

pub use socket::{Connection, Listener, Received, default_address};
pub use vulkan::{ExportedBuffer, Exporter, request_device};

/// What a receiver imports a plane through: a DMA-BUF file descriptor.
pub type Handle = std::os::fd::OwnedFd;
