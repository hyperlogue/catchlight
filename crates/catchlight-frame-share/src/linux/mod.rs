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
