//! A viewport: a rectangle of a gpui layout that shows a surface another
//! thread renders to with wgpu, composed into the window with no copies.
//!
//! From bottom to top a window with a viewport stacks gpui's base content,
//! the viewport's surface, the viewport element's own children, and gpui's
//! overlays (popovers, menus, tooltips). Pointer and scroll events over the
//! viewport reach the handlers set on its element.
//!
//! [`Viewport::new`] composes the surface on the UI thread. Its
//! [`ViewportTarget`] goes to the rendering thread, which makes a
//! [`ViewportSurface`] on its own `wgpu::Instance` and presents to it.
//!
//! Limits of gpui-fast 0.1.19 that the types do not enforce:
//!
//! - Make one viewport per window and keep it. Removing one and adding
//!   another crashes gpui on X11 with a compositing manager on some drivers.
//! - Do not put the element inside a scroll container or a deferred
//!   element: gpui then paints its children on the wrong surface, or
//!   restacks the viewport above them.
//! - On X11, rounded or translucent content over the viewport shows the
//!   window's own content at its corners and shadows, not the viewport.
//! - Draw whatever covers the viewport, other than the library's overlays,
//!   as elements of the view that holds the viewport element, never as a
//!   separate view: gpui draws a view that changes alone outside the
//!   viewport element, below the viewport, and the viewport cannot tell
//!   its renderer to present again.

mod platform;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, DispatchEventResult, Div,
    Element, GlobalElementId, InspectorElementId, InteractiveElement, Interactivity, IntoElement,
    LayoutId, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, StyleRefinement, Styled, Window,
    WindowCompositionSurface, canvas, div,
};

/// How long a closed viewport waits for its renderer to drop every
/// [`ViewportSurface`] before it removes the platform surface they present
/// to. Past it the platform surface is leaked rather than destroyed under a
/// live swap chain.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum ViewportError {
    #[error("this window cannot compose a viewport: {0}")]
    Unsupported(String),
    #[error("the window could not make the viewport's surface: {0}")]
    Platform(String),
    #[error("wgpu could not create the viewport's surface: {0}")]
    Surface(#[from] wgpu::CreateSurfaceError),
    /// Names the adapter: its backend, then its device.
    #[error("the {0} adapter cannot present to the viewport's surface")]
    Incompatible(String),
    #[error("the viewport was closed")]
    Closed,
}

/// A viewport in one window. Clones share it; the surface leaves the window
/// once every clone and every element made from it is dropped.
///
/// Anything an app draws over it, other than the library's overlays, must
/// be elements of the view that holds its element, never a separate view:
/// gpui draws such a view below the viewport when it changes alone, and the
/// viewport cannot tell its renderer to present again.
#[derive(Clone)]
pub struct Viewport {
    attached: Rc<Attached>,
}

impl std::fmt::Debug for Viewport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Viewport")
            .field("target", &self.attached.target)
            .finish_non_exhaustive()
    }
}

impl Viewport {
    /// Composes a viewport's surface into `window`, below its overlays.
    /// Fails where the platform cannot compose it.
    pub fn new(window: &mut Window, cx: &mut App) -> Result<Self, ViewportError> {
        if let Some(why) = platform::unsupported() {
            return Err(ViewportError::Unsupported(why.into()));
        }
        let composition = window
            .enable_window_composition()
            .map_err(|error| ViewportError::Unsupported(format!("{error:#}")))?;
        let native = composition
            .create_native_surface()
            .map_err(|error| ViewportError::Unsupported(format!("{error:#}")))?;
        // Its drop takes the surfaces made so far back out of the window if
        // a later step fails.
        let mut placed = Placed {
            native,
            above: None,
            shared: Arc::default(),
            window: window.window_handle(),
            cx: cx.to_async(),
        };
        let above = composition
            .create_gpui_surface(None)
            .map_err(platform_error)?;
        placed.above = Some(above.clone());
        composition
            .place_above(above.id(), placed.native.id())
            .map_err(platform_error)?;
        // On X11 the surface is a child window that takes pointer events
        // from its parent; a consumer makes gpui forward them to the window.
        composition
            .on_input(placed.native.id(), |_| DispatchEventResult {
                propagate: true,
                default_prevented: false,
            })
            .map_err(platform_error)?;
        let handle = placed
            .native
            .platform_surface()
            .and_then(gpui_kit::PlatformSurfaceAttachment::platform_handle)
            .map_err(platform_error)?;
        let target = ViewportTarget {
            shared: Arc::clone(&placed.shared),
            raw: Arc::new(Mutex::new(platform::attach(handle, window)?)),
        };
        // Where gpui rebuilds the window's compositor (DirectComposition
        // after a lost device), it hands out a new attachment and surfaces
        // move to it. Elsewhere registering fails, and nothing needs it.
        let recreated = target.clone();
        placed
            .native
            .platform_surface()
            .and_then(|surface| {
                surface.set_compositor_recreated_callback(Rc::new(move |handle| {
                    if let Err(error) = recreated.retarget(handle) {
                        eprintln!("catchlight-ui: moving a viewport to its new surface: {error}");
                    }
                    Ok(())
                }))
            })
            .ok();
        VIEWPORTS.with_borrow_mut(|windows| {
            windows
                .entry(placed.window)
                .or_default()
                .push(Arc::downgrade(&placed.shared));
        });
        Ok(Self {
            attached: Rc::new(Attached {
                placed,
                target,
                misplaced: RefCell::new(None),
                covering: Cell::new(false),
            }),
        })
    }

    /// What the rendering thread needs to present here.
    #[must_use]
    pub fn target(&self) -> ViewportTarget {
        self.attached.target.clone()
    }

    /// The element that reserves the viewport's place in a layout. It is a
    /// `div`: it takes styles, children and handlers. Its children are
    /// drawn above the viewport and its handlers see the pointer over it.
    /// Its own background, if given one, would cover the viewport.
    #[must_use]
    pub fn element(&self) -> ViewportElement {
        ViewportElement {
            div: div(),
            attached: Rc::clone(&self.attached),
        }
    }
}

fn platform_error(error: impl std::fmt::Display) -> ViewportError {
    ViewportError::Platform(format!("{error:#}"))
}

struct Attached {
    placed: Placed,
    target: ViewportTarget,
    /// The last error placing the surface, printed once.
    misplaced: RefCell<Option<String>>,
    /// Whether a frame drawn over the viewport is yet to be reported.
    covering: Cell<bool>,
}

/// The surfaces a viewport put in its window. Dropping them closes the
/// viewport, hides its surface at once, and removes both surfaces once its
/// renderer has let go.
struct Placed {
    native: WindowCompositionSurface,
    /// The gpui surface the element's content draws on, just above `native`.
    above: Option<WindowCompositionSurface>,
    shared: Arc<Shared>,
    window: AnyWindowHandle,
    cx: AsyncApp,
}

impl Drop for Placed {
    fn drop(&mut self) {
        self.shared.update(|state| state.closed = true);
        if let Ok(surface) = self.native.platform_surface() {
            surface.set_visible(false).ok();
        }
        let native = self.native.clone();
        let above = self.above.take();
        let shared = Arc::clone(&self.shared);
        let window = self.window;
        let timer = self.cx.background_executor().clone();
        self.cx
            .spawn(async move |cx| {
                let deadline = Instant::now() + RELEASE_TIMEOUT;
                while shared.state().surfaces > 0 {
                    if Instant::now() >= deadline {
                        eprintln!(
                            "catchlight-ui: a viewport's renderer kept its surface; \
                             leaking the window surface it presents to"
                        );
                        std::mem::forget(native);
                        return;
                    }
                    timer.timer(Duration::from_millis(10)).await;
                }
                cx.update_window(window, |_, window, _| {
                    if let Ok(composition) = window.enable_window_composition() {
                        composition.remove_surface(native.id()).ok();
                        if let Some(above) = &above {
                            composition.remove_surface(above.id()).ok();
                        }
                    }
                })
                .ok();
            })
            .detach();
    }
}

thread_local! {
    /// The viewports in each window, for what covers them from elsewhere.
    static VIEWPORTS: RefCell<HashMap<AnyWindowHandle, Vec<Weak<Shared>>>> =
        RefCell::default();
}

/// Marks the viewports in `window` stale once the frame gpui is drawing is
/// presented: gpui runs foreground tasks only between frames.
fn after_frame(window: AnyWindowHandle, cx: &App) {
    cx.spawn(async move |_| covered(window)).detach();
}

fn covered(window: AnyWindowHandle) {
    VIEWPORTS.with_borrow_mut(|windows| {
        let Some(viewports) = windows.get_mut(&window) else {
            return;
        };
        viewports.retain(|shared| {
            shared
                .upgrade()
                .map(|shared| shared.stale(|state| state.covers += 1))
                .is_some()
        });
        if viewports.is_empty() {
            windows.remove(&window);
        }
    });
}

/// An empty element for an overlay that may cover a viewport from another
/// view: while it is drawn and once it is gone, the window's viewports are
/// told to present again.
pub(crate) fn covering() -> impl IntoElement {
    canvas(
        |_, window, cx| {
            let handle = window.window_handle();
            window.use_keyed_state("covering", cx, |_, cx| Covering {
                window: handle,
                cx: cx.to_async(),
            });
            after_frame(handle, cx);
        },
        |_, (), _, _| {},
    )
    .absolute()
}

/// Kept as an element's state while the overlay holding it is drawn.
struct Covering {
    window: AnyWindowHandle,
    cx: AsyncApp,
}

impl Drop for Covering {
    fn drop(&mut self) {
        let window = self.window;
        self.cx.spawn(async move |_| covered(window)).detach();
    }
}

/// The element [`Viewport::element`] makes.
pub struct ViewportElement {
    div: Div,
    attached: Rc<Attached>,
}

impl std::fmt::Debug for ViewportElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewportElement").finish_non_exhaustive()
    }
}

/// Runs `draw` on the gpui surface above the viewport, so whatever it paints
/// covers the viewport and whatever hitboxes it adds take the pointer before
/// the viewport does.
fn above<R>(attached: &Attached, window: &mut Window, mut draw: impl FnMut(&mut Window) -> R) -> R {
    match &attached.placed.above {
        // `with_composition_surface` fails only before it calls `draw`.
        Some(above) => match window.with_composition_surface(above.id(), &mut draw) {
            Ok(drawn) => drawn,
            Err(_) => draw(window),
        },
        None => draw(window),
    }
}

impl Element for ViewportElement {
    type RequestLayoutState = <Div as Element>::RequestLayoutState;
    type PrepaintState = <Div as Element>::PrepaintState;

    fn id(&self) -> Option<gpui_kit::ElementId> {
        Element::id(&self.div)
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        Element::source_location(&self.div)
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.div.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let placed = bounds.to_device_pixels(window.scale_factor());
        // gpui expects a hosted surface to be placed from its host's
        // prepaint, every frame.
        if let Ok(surface) = self.attached.placed.native.platform_surface() {
            let failed = surface
                .set_bounds(placed)
                .err()
                .map(|error| format!("{error:#}"));
            let mut misplaced = self.attached.misplaced.borrow_mut();
            if let Some(error) = &failed
                && misplaced.as_ref() != Some(error)
            {
                eprintln!("catchlight-ui: placing a viewport: {error}");
            }
            *misplaced = failed;
        }
        let size = (
            u32::try_from(placed.size.width.0).unwrap_or(0),
            u32::try_from(placed.size.height.0).unwrap_or(0),
        );
        if self.attached.target.shared.state().size != size {
            self.attached.target.shared.stale(|state| {
                state.size = size;
                state.generation += 1;
            });
        }
        // The window shows this frame once gpui presents it, and with it
        // whatever now covers the viewport. Where the platform cuts that
        // content out of the viewport's surface (X11), what it uncovers holds
        // no picture until the renderer presents again, so the renderer is
        // asked to once the frame is out: gpui runs next-frame callbacks
        // after presenting the frame before.
        if !self.attached.covering.replace(true) {
            let attached = Rc::downgrade(&self.attached);
            window.on_next_frame(move |_, _| {
                if let Some(attached) = attached.upgrade() {
                    attached.covering.set(false);
                    attached.target.shared.stale(|state| state.covers += 1);
                }
            });
        }
        above(&self.attached, window, |window| {
            self.div
                .prepaint(id, inspector_id, bounds, request_layout, window, cx)
        })
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        // A drag's preview moves over the viewport with no view drawn
        // again. gpui keeps the listeners of a view it does not draw again.
        let dragged = window.window_handle();
        window.on_mouse_event(move |_: &MouseMoveEvent, _, window, cx| {
            if cx.has_active_drag() {
                window.on_next_frame(move |_, cx| after_frame(dragged, cx));
            }
        });
        window.on_mouse_event(move |_: &MouseUpEvent, _, window, _| {
            window.on_next_frame(move |_, cx| after_frame(dragged, cx));
        });
        above(&self.attached, window, |window| {
            self.div.paint(
                id,
                inspector_id,
                bounds,
                request_layout,
                prepaint,
                window,
                cx,
            );
        });
    }
}

impl Styled for ViewportElement {
    fn style(&mut self) -> &mut StyleRefinement {
        self.div.style()
    }
}

impl InteractiveElement for ViewportElement {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.div.interactivity()
    }
}

impl ParentElement for ViewportElement {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.div.extend(elements);
    }
}

/// What a rendering thread needs to present to a [`Viewport`]. It can be
/// sent anywhere; it stays valid while the viewport lives.
#[derive(Debug, Clone)]
pub struct ViewportTarget {
    shared: Arc<Shared>,
    /// Replaced when the window's compositor is rebuilt.
    raw: Arc<Mutex<platform::RawTarget>>,
}

impl ViewportTarget {
    /// A surface for the viewport on `instance`, which must be the instance
    /// of the adapter that will present to it.
    pub fn create_surface(
        &self,
        instance: &wgpu::Instance,
    ) -> Result<ViewportSurface, ViewportError> {
        let lease = Lease::take(&self.shared)?;
        let State {
            attachment, covers, ..
        } = self.shared.state();
        let surface = self.raw().create_surface(instance)?;
        Ok(ViewportSurface {
            surface,
            instance: instance.clone(),
            target: self.clone(),
            config: None,
            configured: None,
            attachment,
            covered: covers,
            lost: false,
            unable: None,
            _lease: lease,
        })
    }

    fn raw(&self) -> platform::RawTarget {
        self.raw
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Moves the viewport to `handle`, the native surface's new
    /// `platform_handle`; each surface follows on its next `acquire`.
    fn retarget(&self, handle: Box<dyn std::any::Any>) -> Result<(), ViewportError> {
        let raw = self.raw().retarget(handle)?;
        *self.raw.lock().unwrap_or_else(PoisonError::into_inner) = raw;
        self.shared.stale(|state| state.attachment += 1);
        Ok(())
    }

    /// The viewport's size in device pixels, as its window last laid it out;
    /// zero before it is first laid out.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        self.shared.state().size
    }

    /// Whether the viewport was dropped. Its surfaces should be dropped too.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.shared.state().closed
    }
}

#[derive(Debug, Default)]
struct Shared {
    state: Mutex<State>,
    waker: Mutex<Waker>,
}

/// What [`ViewportSurface::on_stale`] was given.
#[derive(Default)]
struct Waker(Option<Arc<dyn Fn() + Send + Sync>>);

impl std::fmt::Debug for Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Waker").field(&self.0.is_some()).finish()
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct State {
    /// In device pixels.
    size: (u32, u32),
    /// Counts changes of `size`.
    generation: u64,
    /// Counts replacements of the native surface.
    attachment: u64,
    /// Counts the frames gpui drew over the viewport.
    covers: u64,
    closed: bool,
    /// Surfaces alive on the viewport's platform surface.
    surfaces: usize,
}

impl Shared {
    fn state(&self) -> State {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update<R>(&self, change: impl FnOnce(&mut State) -> R) -> R {
        change(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Makes a change that surfaces must present again for, and says so.
    fn stale(&self, change: impl FnOnce(&mut State)) {
        self.update(change);
        let waker = self
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .clone();
        if let Some(waker) = waker {
            waker();
        }
    }
}

/// Counts one surface on the viewport while it lives.
#[derive(Debug)]
struct Lease(Arc<Shared>);

impl Lease {
    fn take(shared: &Arc<Shared>) -> Result<Self, ViewportError> {
        shared.update(|state| {
            if state.closed {
                return Err(ViewportError::Closed);
            }
            state.surfaces += 1;
            Ok(Self(Arc::clone(shared)))
        })
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.update(|state| state.surfaces -= 1);
    }
}

/// A wgpu surface presenting to a viewport. It keeps itself configured to
/// the viewport's size and recovers when the surface goes out of date or is
/// lost.
///
/// A renderer that presents only when its picture changes must also present
/// whenever [`is_stale`](Self::is_stale) turns true, and
/// [`on_stale`](Self::on_stale) says when that may have happened. Then it
/// presents the same picture again. Besides a new size, that happens after
/// every frame gpui draws over the viewport: where the platform cuts gpui's
/// content out of the viewport's surface, as X11 does, the part a closed
/// menu or a shortened label uncovers shows nothing of the viewport until
/// the next present. A renderer that presents continuously needs neither.
#[derive(Debug)]
pub struct ViewportSurface {
    surface: wgpu::Surface<'static>,
    instance: wgpu::Instance,
    target: ViewportTarget,
    config: Option<wgpu::SurfaceConfiguration>,
    /// The size generation the surface was last configured for.
    configured: Option<u64>,
    /// The native surface's replacement count `surface` was made for.
    attachment: u64,
    /// The frames drawn over the viewport by the last acquire.
    covered: u64,
    lost: bool,
    /// The size generation and replacement count seen when the last acquire
    /// found the viewport [`Acquired::Unable`] to take a frame.
    unable: Option<(u64, u64)>,
    /// Dropped after `surface`, by field order.
    _lease: Lease,
}

impl ViewportSurface {
    #[must_use]
    pub const fn surface(&self) -> &wgpu::Surface<'static> {
        &self.surface
    }

    /// Chooses how the surface is presented on `device`, an `adapter`
    /// device: an 8-bit non-sRGB format where offered, opaque, and mailbox
    /// where offered, else fifo. Fifo waits for the display in `present`,
    /// and can wait indefinitely while the window is hidden, so present
    /// from a thread that nothing else waits on.
    pub fn prepare(
        &mut self,
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
    ) -> Result<(), ViewportError> {
        let capabilities = self.surface.get_capabilities(adapter);
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(|format| {
                matches!(
                    format,
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                )
            })
            .or_else(|| capabilities.formats.first().copied())
            .ok_or_else(|| {
                let info = adapter.get_info();
                ViewportError::Incompatible(format!("{} {}", info.backend, info.name))
            })?;
        let present_mode = [
            wgpu::PresentMode::Mailbox,
            wgpu::PresentMode::Fifo,
            wgpu::PresentMode::Immediate,
        ]
        .into_iter()
        .find(|mode| capabilities.present_modes.contains(mode))
        .unwrap_or(wgpu::PresentMode::Fifo);
        let alpha_mode = if capabilities
            .alpha_modes
            .contains(&wgpu::CompositeAlphaMode::Opaque)
        {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            capabilities
                .alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto)
        };
        let max = device.limits().max_texture_dimension_2d;
        let (width, height) = self.target.size();
        self.config = Some(wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.clamp(1, max),
            height: height.clamp(1, max),
            present_mode,
            desired_maximum_frame_latency: 1,
            alpha_mode,
            view_formats: Vec::new(),
            color_space: wgpu::SurfaceColorSpace::Auto,
        });
        self.configured = None;
        Ok(())
    }

    /// The format [`prepare`](Self::prepare) chose.
    #[must_use]
    pub fn format(&self) -> Option<wgpu::TextureFormat> {
        self.config.as_ref().map(|config| config.format)
    }

    /// The present mode [`prepare`](Self::prepare) chose.
    #[must_use]
    pub fn present_mode(&self) -> Option<wgpu::PresentMode> {
        self.config.as_ref().map(|config| config.present_mode)
    }

    /// The size the surface's textures have, in device pixels.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        self.config
            .as_ref()
            .map_or((0, 0), |config| (config.width, config.height))
    }

    /// The viewport's size, which the next frame will have.
    #[must_use]
    pub fn viewport_size(&self) -> (u32, u32) {
        self.target.size()
    }

    /// Whether the viewport changed since the last frame was acquired, or
    /// gpui drew over it, so the next one should be presented even if the
    /// picture did not change. After [`Acquired::Unable`], only a change of
    /// the viewport's size or native surface makes it stale.
    #[must_use]
    pub fn is_stale(&self) -> bool {
        let state = self.target.shared.state();
        if let Some(seen) = self.unable {
            return seen != (state.generation, state.attachment);
        }
        self.lost
            || self.attachment != state.attachment
            || self.configured != Some(state.generation)
            || self.covered != state.covers
    }

    /// Calls `waker`, on the UI thread, each time [`is_stale`](Self::is_stale)
    /// may have turned true, in place of any earlier waker. It should only
    /// wake the renderer, which then presents.
    pub fn on_stale(&self, waker: impl Fn() + Send + Sync + 'static) {
        self.target
            .shared
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .0 = Some(Arc::new(waker));
    }

    /// Whether the viewport was dropped. Drop this surface too.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.target.is_closed()
    }

    /// The texture to draw the next frame into, or why there is none. Call
    /// [`prepare`](Self::prepare) first.
    pub fn acquire(&mut self, device: &wgpu::Device) -> Acquired {
        let acquired = self.try_acquire(device);
        let state = self.target.shared.state();
        match &acquired {
            Acquired::Frame(_) => {
                self.covered = state.covers;
                self.unable = None;
            }
            Acquired::Retry => self.unable = None,
            Acquired::Unable => self.unable = Some((state.generation, state.attachment)),
        }
        acquired
    }

    fn try_acquire(&mut self, device: &wgpu::Device) -> Acquired {
        let state = self.target.shared.state();
        if state.closed || state.size.0 == 0 || state.size.1 == 0 {
            return Acquired::Unable;
        }
        if self.lost || self.attachment != state.attachment {
            match self.target.raw().create_surface(&self.instance) {
                Ok(surface) => self.surface = surface,
                Err(_) => return Acquired::Retry,
            }
            self.lost = false;
            self.attachment = state.attachment;
            self.configured = None;
        }
        let Some(config) = self.config.as_mut() else {
            return Acquired::Unable;
        };
        if self.configured != Some(state.generation) {
            let max = device.limits().max_texture_dimension_2d;
            config.width = state.size.0.min(max);
            config.height = state.size.1.min(max);
            self.surface.configure(device, config);
            self.configured = Some(state.generation);
        }
        match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture) => Acquired::Frame(texture),
            wgpu::CurrentSurfaceTexture::Suboptimal(texture) => {
                self.configured = None;
                Acquired::Frame(texture)
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.configured = None;
                Acquired::Retry
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                self.lost = true;
                Acquired::Retry
            }
            wgpu::CurrentSurfaceTexture::Timeout => Acquired::Retry,
            wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Validation => {
                Acquired::Unable
            }
        }
    }
}

/// What [`ViewportSurface::acquire`] got.
#[derive(Debug)]
pub enum Acquired {
    /// The texture to draw the next frame into and present.
    Frame(wgpu::SurfaceTexture),
    /// No frame now, but one may come at the next try: the surface was out
    /// of date, lost, or could not be made again, or the wait timed out.
    Retry,
    /// The viewport cannot take a frame until it changes: it is closed,
    /// empty or occluded, or its surface refused the frame.
    /// [`is_stale`](ViewportSurface::is_stale) turns true when its size or
    /// native surface changes, but nothing says when an occluded viewport is
    /// uncovered, so look again now and then.
    Unable,
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Lease, Shared, ViewportError};

    /// The platform surface is only destroyed once no surface presents to
    /// it, and a closed viewport hands out no new ones.
    #[test]
    fn leases_count_surfaces_until_closed() {
        let shared = Arc::<Shared>::default();
        let first = Lease::take(&shared).unwrap();
        let second = Lease::take(&shared).unwrap();
        assert_eq!(shared.state().surfaces, 2);

        shared.update(|state| state.closed = true);
        assert!(matches!(Lease::take(&shared), Err(ViewportError::Closed)));
        drop(first);
        assert_eq!(shared.state().surfaces, 1);
        drop(second);
        assert_eq!(shared.state().surfaces, 0);
    }
}
