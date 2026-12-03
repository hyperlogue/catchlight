//! What differs between platforms: whether a window can compose a viewport,
//! and how the attachment gpui makes for it becomes a target wgpu presents to.

use std::any::Any;

use raw_window_handle::RawDisplayHandle;
#[cfg(target_os = "linux")]
use raw_window_handle::RawWindowHandle;

use super::{RawTarget, ViewportError};

/// Why a viewport cannot be composed here, or `None` if it can be tried.
pub(super) const fn unsupported() -> Option<&'static str> {
    if cfg!(target_os = "linux") {
        None
    } else {
        Some("viewports are only composed on Linux so far")
    }
}

/// The target wgpu presents to for `attachment`, what
/// `PlatformSurfaceAttachment::platform_handle` returned, in a window on
/// `display`.
#[cfg(target_os = "linux")]
pub(super) fn target(
    attachment: Box<dyn Any>,
    display: RawDisplayHandle,
) -> Result<RawTarget, ViewportError> {
    let window = *attachment
        .downcast::<RawWindowHandle>()
        .map_err(|_| ViewportError::Platform("the attachment has no window handle".into()))?;
    match (&display, &window) {
        (RawDisplayHandle::Wayland(_), RawWindowHandle::Wayland(_))
        | (RawDisplayHandle::Xcb(_), RawWindowHandle::Xcb(_)) => Ok(RawTarget { display, window }),
        _ => Err(ViewportError::Platform(format!(
            "unexpected handles: {display:?} with {window:?}"
        ))),
    }
}

#[cfg(not(target_os = "linux"))]
pub(super) fn target(
    _attachment: Box<dyn Any>,
    _display: RawDisplayHandle,
) -> Result<RawTarget, ViewportError> {
    Err(ViewportError::Unsupported(
        unsupported().unwrap_or_default().into(),
    ))
}
