//! What differs between platforms: whether a window can compose a viewport,
//! and how the attachment gpui makes for it becomes a target wgpu presents to.
//!
//! [`attach`] runs on the UI thread and returns a [`Host`], which stays
//! there with the viewport, and a [`RawTarget`], which goes to the
//! rendering thread.

use std::any::Any;

use gpui_kit::Window;

use super::ViewportError;

/// Why a viewport cannot be composed here, or `None` if it can be tried.
pub(super) const fn unsupported() -> Option<&'static str> {
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        None
    } else {
        Some("viewports are only composed on Linux and macOS so far")
    }
}

#[cfg(target_os = "linux")]
pub(super) use linux::{Host, RawTarget, attach};
#[cfg(target_os = "macos")]
pub(super) use macos::{Host, RawTarget, attach};
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) use other::{Host, RawTarget, attach};

#[cfg(target_os = "linux")]
mod linux {
    use raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle, RawWindowHandle};

    use super::{Any, ViewportError, Window};

    /// Nothing: gpui owns the child window or subsurface wgpu presents to.
    #[derive(Debug)]
    pub(in crate::viewport) struct Host;

    impl Host {
        pub(in crate::viewport) const fn set_scale(&self, _scale: f32) {}

        pub(in crate::viewport) const fn detach(self) {}
    }

    /// `attachment` is what `PlatformSurfaceAttachment::platform_handle`
    /// returned for the viewport's native surface in `window`.
    pub(in crate::viewport) fn attach(
        attachment: Box<dyn Any>,
        window: &Window,
    ) -> Result<(Host, RawTarget), ViewportError> {
        let display = window
            .display_handle()
            .map_err(|error| ViewportError::Platform(error.to_string()))?
            .as_raw();
        let window = *attachment
            .downcast::<RawWindowHandle>()
            .map_err(|_| ViewportError::Platform("the attachment has no window handle".into()))?;
        match (&display, &window) {
            (RawDisplayHandle::Wayland(_), RawWindowHandle::Wayland(_))
            | (RawDisplayHandle::Xcb(_), RawWindowHandle::Xcb(_)) => {
                Ok((Host, RawTarget { display, window }))
            }
            _ => Err(ViewportError::Platform(format!(
                "unexpected handles: {display:?} with {window:?}"
            ))),
        }
    }

    /// A window's display and the viewport's platform surface, as wgpu
    /// takes them.
    #[derive(Debug, Clone, Copy)]
    pub(in crate::viewport) struct RawTarget {
        display: RawDisplayHandle,
        window: RawWindowHandle,
    }

    // SAFETY: the handles are identifiers, never dereferenced here: an X11
    // window id with its xcb connection, or a Wayland surface with its
    // display. libxcb and libwayland-client are thread-safe, and the Vulkan
    // WSI that takes these handles is built for swap chains driven off the
    // UI thread. The objects they name outlive every surface made from
    // them; see `RELEASE_TIMEOUT`.
    #[expect(unsafe_code, reason = "see the SAFETY comment")]
    unsafe impl Send for RawTarget {}
    // SAFETY: as for `Send`; the handles are only ever copied.
    #[expect(unsafe_code, reason = "see the SAFETY comment")]
    unsafe impl Sync for RawTarget {}

    impl RawTarget {
        pub(in crate::viewport) fn create_surface(
            &self,
            instance: &wgpu::Instance,
        ) -> Result<wgpu::Surface<'static>, ViewportError> {
            let target = wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(self.display),
                raw_window_handle: self.window,
            };
            // SAFETY: the handles name a live window surface: the viewport's
            // `Placed` only destroys it once every `Lease` on it, held by
            // each surface made here and dropped after it, is gone.
            #[expect(unsafe_code, reason = "see the SAFETY comment")]
            let surface = unsafe { instance.create_surface_unsafe(target) }?;
            Ok(surface)
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::Cell;

    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly as _};
    use objc2_app_kit::{NSAutoresizingMaskOptions, NSView};
    use objc2_quartz_core::{CALayer, CAMetalLayer};

    use super::{Any, ViewportError, Window};

    /// The view hosting the viewport's layer, a subview that fills the
    /// container gpui places. A layer-hosting view rather than a sublayer
    /// of the container's own layer: its autoresizing mask sizes it
    /// whenever gpui moves the container, and as the layer's delegate the
    /// view turns off the implicit animations Core Animation would give a
    /// bare sublayer's frame changes. A hosted layer's `contentsScale` is
    /// left to its owner, so [`Host::set_scale`] keeps it.
    #[derive(Debug)]
    pub(in crate::viewport) struct Host {
        view: Retained<NSView>,
        layer: Retained<CAMetalLayer>,
        scale: Cell<f64>,
    }

    impl Host {
        /// Follows the window's scale factor; call it on the UI thread.
        pub(in crate::viewport) fn set_scale(&self, scale: f32) {
            let scale = f64::from(scale);
            if self.scale.replace(scale) != scale {
                self.layer.setContentsScale(scale);
            }
        }

        /// Takes the layer out of the window. Call it on the UI thread
        /// once no surface presents to it.
        pub(in crate::viewport) fn detach(self) {
            self.view.removeFromSuperview();
        }
    }

    /// `attachment` is what `PlatformSurfaceAttachment::platform_handle`
    /// returned for the viewport's native surface in `window`: the address
    /// of the container `NSView`.
    pub(in crate::viewport) fn attach(
        attachment: Box<dyn Any>,
        window: &Window,
    ) -> Result<(Host, RawTarget), ViewportError> {
        let mtm = MainThreadMarker::new().ok_or_else(|| {
            ViewportError::Platform("a viewport must be made on the main thread".into())
        })?;
        let container = *attachment
            .downcast::<usize>()
            .map_err(|_| ViewportError::Platform("the attachment has no view".into()))?;
        let container = container as *const NSView;
        if container.is_null() {
            return Err(ViewportError::Platform(
                "the attachment's view is null".into(),
            ));
        }
        // SAFETY: gpui-fast hands out its container view's address and
        // holds that view until the native surface is removed, which the
        // caller's `Placed` does only after this returns.
        #[expect(unsafe_code, reason = "see the SAFETY comment")]
        let container = unsafe { &*container };

        let scale = f64::from(window.scale_factor());
        let layer = CAMetalLayer::new();
        layer.setOpaque(true);
        layer.setContentsScale(scale);
        let hosted: &CALayer = &layer;
        let view = NSView::initWithFrame(NSView::alloc(mtm), container.bounds());
        // The layer before `wantsLayer`, so the view hosts it rather than
        // making a backing layer of its own.
        view.setLayer(Some(hosted));
        view.setWantsLayer(true);
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        container.addSubview(&view);
        Ok((
            Host {
                view,
                layer: layer.clone(),
                scale: Cell::new(scale),
            },
            RawTarget { layer },
        ))
    }

    /// The viewport's layer, retained.
    #[derive(Debug, Clone)]
    pub(in crate::viewport) struct RawTarget {
        layer: Retained<CAMetalLayer>,
    }

    // SAFETY: Core Animation layers are thread-safe; off the UI thread
    // this one is only retained, released and handed to wgpu, whose Metal
    // surface keeps its own retain and presents from the rendering thread.
    // A retain keeps the layer valid on any thread; the view hierarchy
    // lets go of it only on the UI thread, in `Host::detach`, once every
    // `Lease` on the viewport is gone (see `RELEASE_TIMEOUT`).
    #[expect(unsafe_code, reason = "see the SAFETY comment")]
    unsafe impl Send for RawTarget {}
    // SAFETY: as for `Send`; shared references only retain the layer.
    #[expect(unsafe_code, reason = "see the SAFETY comment")]
    unsafe impl Sync for RawTarget {}

    impl RawTarget {
        pub(in crate::viewport) fn create_surface(
            &self,
            instance: &wgpu::Instance,
        ) -> Result<wgpu::Surface<'static>, ViewportError> {
            // Not `RawHandle` with an AppKit view: wgpu makes that surface
            // only on the main thread, and this runs on the renderer's.
            let target = wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(
                Retained::as_ptr(&self.layer).cast_mut().cast(),
            );
            // SAFETY: the pointer is a `CAMetalLayer` this target retains,
            // and wgpu's surface retains it again for as long as it lives.
            #[expect(unsafe_code, reason = "see the SAFETY comment")]
            let surface = unsafe { instance.create_surface_unsafe(target) }?;
            Ok(surface)
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod other {
    use super::{Any, ViewportError, Window, unsupported};

    fn error() -> ViewportError {
        ViewportError::Unsupported(unsupported().unwrap_or_default().into())
    }

    #[derive(Debug)]
    pub(in crate::viewport) struct Host;

    impl Host {
        pub(in crate::viewport) const fn set_scale(&self, _scale: f32) {}

        pub(in crate::viewport) const fn detach(self) {}
    }

    pub(in crate::viewport) fn attach(
        _attachment: Box<dyn Any>,
        _window: &Window,
    ) -> Result<(Host, RawTarget), ViewportError> {
        Err(error())
    }

    /// Never made: [`attach`] fails here.
    #[derive(Debug, Clone, Copy)]
    pub(in crate::viewport) struct RawTarget;

    impl RawTarget {
        pub(in crate::viewport) fn create_surface(
            &self,
            _instance: &wgpu::Instance,
        ) -> Result<wgpu::Surface<'static>, ViewportError> {
            Err(error())
        }
    }
}
