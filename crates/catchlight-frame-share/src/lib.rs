//! Hands frames drawn on one process's GPU to another process without
//! copying them through the CPU.
//!
//! The sending end (`Sender`) keeps a small pool of shareable textures on
//! its own wgpu device, copies each frame into one that no receiver may be
//! reading, waits for the GPU to finish, and announces it. The receiving
//! end ([`Receiver`]) is told the pool's OS handles and layout once, then
//! which buffer is newest, and says when it has stopped reading older
//! ones. It knows nothing about what it imports the buffers into.
//!
//! Shared buffers hold 8-bit R, G, B, A in memory order (DRM `ABGR8888`),
//! sRGB-encoded with premultiplied alpha, top row first.
//!
//! On Linux the buffers are Vulkan images exported as DMA-BUFs and the
//! link is a Unix-domain socket. On macOS they are `IOSurface`s written
//! through Metal, and the link is Mach messages to a bootstrap service.
//! Elsewhere every entry point reports [`Unavailable`].
//!
//! The sending end needs wgpu and the platform's GPU interop, and is built
//! only with the `send` feature, so a receiver links neither.

#[cfg(feature = "send")]
mod holds;
pub mod protocol;
mod receiver;
#[cfg(feature = "send")]
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    expect(
        unreachable_code,
        unused_variables,
        clippy::missing_const_for_fn,
        reason = "no `Sharing` exists where nothing can be shared"
    )
)]
mod sender;

#[cfg(target_os = "linux")]
#[path = "linux/mod.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "macos/mod.rs"]
mod platform;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[path = "unsupported.rs"]
mod platform;

pub use platform::{Handle, default_address};
pub use protocol::{FOURCC_ABGR8888, MODIFIER_LINEAR};
pub use receiver::{Frame, Plane, Pool, ReceiveError, Received, Receiver, SharedBuffer};
#[cfg(feature = "send")]
pub use sender::{Sender, Sent};

/// Why frames cannot be shared, in words for the person using the app.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Unavailable(String);

impl Unavailable {
    #[cfg_attr(
        all(target_os = "macos", not(feature = "send")),
        allow(dead_code, reason = "a macOS receiver never finds sharing unavailable")
    )]
    pub(crate) fn new(why: impl Into<String>) -> Self {
        Self(why.into())
    }
}

/// A device that can make shareable textures, from [`request_device`].
#[cfg(feature = "send")]
#[derive(Debug, Clone)]
pub struct Sharing(platform::Exporter);

/// What [`request_device`] opened.
#[cfg(feature = "send")]
#[derive(Debug)]
pub struct Opened {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// Whether frames drawn on `device` can be sent, and if not, why.
    pub sharing: Result<Sharing, Unavailable>,
}

/// Opens a device like [`wgpu::Adapter::request_device`], with what
/// sharing needs switched on where the adapter has it. A device that cannot
/// share is still returned, with the reason.
#[cfg(feature = "send")]
pub async fn request_device(
    adapter: &wgpu::Adapter,
    desc: &wgpu::DeviceDescriptor<'_>,
) -> Result<Opened, wgpu::RequestDeviceError> {
    let (device, queue, sharing) = platform::request_device(adapter, desc).await?;
    Ok(Opened {
        device,
        queue,
        sharing: sharing.map(Sharing),
    })
}
