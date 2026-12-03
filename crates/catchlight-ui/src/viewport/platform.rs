//! What differs between platforms: the form of the native surface gpui
//! makes for a viewport, and the `wgpu` surface target made from it.

use std::any::Any;

use gpui_kit::Window;

use super::ViewportError;

/// Why a viewport cannot be composed here, or `None` if it can be tried.
pub(super) const fn unsupported() -> Option<&'static str> {
    if cfg!(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows"
    )) {
        None
    } else {
        Some("viewports are only composed on Linux, macOS and Windows")
    }
}

/// What a rendering thread makes a `wgpu` surface from, taken on the UI
/// thread from the native surface's `platform_handle` in `window`.
pub(super) fn attach(
    attachment: Box<dyn Any>,
    window: &Window,
) -> Result<RawTarget, ViewportError> {
    RawTarget::new(attachment, window)
}

/// The native surface as `wgpu` takes it. It outlives every `wgpu` surface
/// made from it: see `RELEASE_TIMEOUT`.
#[derive(Debug, Clone)]
pub(super) struct RawTarget(Raw);

#[cfg(target_os = "linux")]
type Raw = (
    raw_window_handle::RawDisplayHandle,
    raw_window_handle::RawWindowHandle,
);

/// wgpu-hal's Metal backend makes this same layer from a view
/// handle, but only on the main thread, and surfaces are made on the
/// rendering thread.
#[cfg(target_os = "macos")]
type Raw = raw_window_metal::Layer;

#[cfg(target_os = "windows")]
type Raw = windows::Win32::Graphics::DirectComposition::IDCompositionVisual;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
type Raw = ();

impl RawTarget {
    #[cfg(target_os = "linux")]
    fn new(attachment: Box<dyn Any>, window: &Window) -> Result<Self, ViewportError> {
        use raw_window_handle::HasDisplayHandle as _;

        let display = window
            .display_handle()
            .map_err(|error| ViewportError::Platform(error.to_string()))?
            .as_raw();
        Self::adopt(attachment, display)
    }

    /// The target for `attachment`, which replaced this target's after the
    /// window's compositor was rebuilt.
    #[cfg(target_os = "linux")]
    pub(super) fn retarget(&self, attachment: Box<dyn Any>) -> Result<Self, ViewportError> {
        Self::adopt(attachment, self.0.0)
    }

    #[cfg(target_os = "linux")]
    fn adopt(
        attachment: Box<dyn Any>,
        display: raw_window_handle::RawDisplayHandle,
    ) -> Result<Self, ViewportError> {
        use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

        let window = *attachment
            .downcast::<RawWindowHandle>()
            .map_err(|_| ViewportError::Platform("the attachment has no window handle".into()))?;
        match (&display, &window) {
            (RawDisplayHandle::Wayland(_), RawWindowHandle::Wayland(_))
            | (RawDisplayHandle::Xcb(_), RawWindowHandle::Xcb(_)) => Ok(Self((display, window))),
            _ => Err(ViewportError::Platform(format!(
                "unexpected handles: {display:?} with {window:?}"
            ))),
        }
    }

    #[cfg(target_os = "macos")]
    fn new(attachment: Box<dyn Any>, _window: &Window) -> Result<Self, ViewportError> {
        Self::adopt(attachment)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn retarget(&self, attachment: Box<dyn Any>) -> Result<Self, ViewportError> {
        Self::adopt(attachment)
    }

    #[cfg(target_os = "macos")]
    fn adopt(attachment: Box<dyn Any>) -> Result<Self, ViewportError> {
        let view = *attachment
            .downcast::<usize>()
            .map_err(|_| ViewportError::Platform("the attachment has no view".into()))?;
        let view = std::ptr::NonNull::new(view as *mut std::ffi::c_void)
            .ok_or_else(|| ViewportError::Platform("the attachment's view is null".into()))?;
        // SAFETY: gpui-fast hands out the address of its container `NSView`
        // and holds the view until the native surface is removed, which the
        // caller's `Placed` does only after this returns. gpui calls this
        // only on the main thread, where `from_ns_view` must run.
        #[expect(unsafe_code, reason = "see the SAFETY comment")]
        let layer = unsafe { raw_window_metal::Layer::from_ns_view(view) };
        Ok(Self(layer))
    }

    #[cfg(target_os = "windows")]
    fn new(attachment: Box<dyn Any>, _window: &Window) -> Result<Self, ViewportError> {
        Self::adopt(attachment)
    }

    #[cfg(target_os = "windows")]
    pub(super) fn retarget(&self, attachment: Box<dyn Any>) -> Result<Self, ViewportError> {
        Self::adopt(attachment)
    }

    #[cfg(target_os = "windows")]
    fn adopt(attachment: Box<dyn Any>) -> Result<Self, ViewportError> {
        use windows_core::Interface as _;

        let unknown = attachment
            .downcast::<windows_core::IUnknown>()
            .map_err(|_| ViewportError::Platform("the attachment has no visual".into()))?;
        // gpui hands the visual out as `IUnknown`, whose pointer need not be
        // the visual's; wgpu reads the pointer it is given as a visual.
        let visual = unknown
            .cast()
            .map_err(|error| ViewportError::Platform(error.to_string()))?;
        Ok(Self(visual))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    fn new(_attachment: Box<dyn Any>, _window: &Window) -> Result<Self, ViewportError> {
        Err(ViewportError::Unsupported(
            unsupported().unwrap_or_default().into(),
        ))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    pub(super) fn retarget(&self, _attachment: Box<dyn Any>) -> Result<Self, ViewportError> {
        Err(ViewportError::Unsupported(
            unsupported().unwrap_or_default().into(),
        ))
    }

    pub(super) fn create_surface(
        &self,
        instance: &wgpu::Instance,
    ) -> Result<wgpu::Surface<'static>, ViewportError> {
        let target = self.target()?;
        // SAFETY: the target names a live native surface: the viewport's
        // `Placed` removes it only once every `Lease` on it, held by each
        // surface made here and dropped after it, is gone. The layer and the
        // visual are also retained by this target and by wgpu's surface.
        #[expect(unsafe_code, reason = "see the SAFETY comment")]
        let surface = unsafe { instance.create_surface_unsafe(target) }?;
        Ok(surface)
    }

    #[cfg(target_os = "linux")]
    #[expect(clippy::unnecessary_wraps, reason = "fails on other platforms")]
    const fn target(&self) -> Result<wgpu::SurfaceTargetUnsafe, ViewportError> {
        Ok(wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(self.0.0),
            raw_window_handle: self.0.1,
        })
    }

    #[cfg(target_os = "macos")]
    #[expect(clippy::unnecessary_wraps, reason = "fails on other platforms")]
    fn target(&self) -> Result<wgpu::SurfaceTargetUnsafe, ViewportError> {
        Ok(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(
            self.0.as_ptr().as_ptr(),
        ))
    }

    /// Needs the DX12 backend: on an instance without it wgpu returns an
    /// error, and a surface it makes accepts only DX12 adapters.
    #[cfg(target_os = "windows")]
    #[expect(clippy::unnecessary_wraps, reason = "fails on other platforms")]
    fn target(&self) -> Result<wgpu::SurfaceTargetUnsafe, ViewportError> {
        use windows_core::Interface as _;

        Ok(wgpu::SurfaceTargetUnsafe::CompositionVisual(
            self.0.as_raw(),
        ))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    fn target(&self) -> Result<wgpu::SurfaceTargetUnsafe, ViewportError> {
        Err(ViewportError::Unsupported(
            unsupported().unwrap_or_default().into(),
        ))
    }
}

// SAFETY: on Linux the handles are identifiers for an X11 window with its
// xcb connection, or a Wayland surface with its display; libxcb and
// libwayland-client are thread-safe, and the Vulkan WSI is built for swap
// chains driven off the UI thread. On Windows, DirectComposition objects
// may be called from any thread; off the UI thread the visual is only
// retained, released and given to wgpu, which sets the swap chain as its
// content, and gpui commits it on the UI thread. (macOS's layer is `Send`
// and `Sync` already.)
#[expect(unsafe_code, reason = "see the SAFETY comment")]
unsafe impl Send for RawTarget {}
// SAFETY: as for `Send`; shared references only copy or retain the target.
#[expect(unsafe_code, reason = "see the SAFETY comment")]
unsafe impl Sync for RawTarget {}
