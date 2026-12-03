//! What a renderer draws for one document, shared with the render thread.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use catchlight_editor_protocol::Camera;
use catchlight_editor_view::EditorView;

/// What a camera frames before the model says otherwise: this many world
/// units tall, centred on the origin, as a host preview frames by default.
const DEFAULT_CAMERA_HEIGHT: f32 = 2000.0;

/// The model's bounds fill this share of a fitted camera's height.
const FIT_MARGIN: f32 = 1.1;

/// One document's posed puppet, with what a frame of it needs that the UI
/// decides.
#[derive(Debug)]
pub struct Scene {
    view: EditorView,
    camera: Camera,
    /// In physical pixels; `[0, 0]` until a viewport reports its size.
    viewport: [u32; 2],
    frame_wanted: bool,
    moving: bool,
}

impl Scene {
    pub(crate) fn new(view: EditorView) -> Self {
        let camera = fitted_camera(&view);
        Self {
            view,
            camera,
            viewport: [0, 0],
            frame_wanted: true,
            moving: false,
        }
    }

    pub const fn view(&self) -> &EditorView {
        &self.view
    }

    /// The render thread ticks and reads the puppet through this; the UI
    /// thread poses it through a [`Document`](crate::Document).
    pub const fn view_mut(&mut self) -> &mut EditorView {
        &mut self.view
    }

    pub const fn camera(&self) -> Camera {
        self.camera
    }

    pub const fn set_camera(&mut self, camera: Camera) {
        self.camera = camera;
    }

    pub const fn viewport(&self) -> [u32; 2] {
        self.viewport
    }

    pub const fn set_viewport(&mut self, size: [u32; 2]) {
        self.viewport = size;
    }

    /// Whether the last frame left the puppet moving: a clip playing, a
    /// voice heard or a motion response settling.
    pub const fn moving(&self) -> bool {
        self.moving
    }

    /// The render thread reports this after each frame, so
    /// [`SceneHandle::wait_for_frame`] keeps returning while it is true.
    pub const fn set_moving(&mut self, moving: bool) {
        self.moving = moving;
    }
}

/// The camera that shows the whole posed model, or the default framing when
/// nothing is drawn.
fn fitted_camera(view: &EditorView) -> Camera {
    match view.bounds() {
        Some(bounds) if bounds.max.y > bounds.min.y => {
            let center = (bounds.min + bounds.max) * 0.5;
            Camera {
                center: center.to_array(),
                height: (bounds.max.y - bounds.min.y) * FIT_MARGIN,
            }
        }
        _ => Camera {
            center: [0.0, 0.0],
            height: DEFAULT_CAMERA_HEIGHT,
        },
    }
}

/// One scene, held by the UI thread and a render thread.
///
/// The lock guards the whole scene. The UI thread takes it briefly, through
/// a [`Document`](crate::Document), to pose, to write scratch or to move the
/// camera, and each such change asks for a frame. The render thread takes
/// it to tick the puppet and collect what it draws, and should let go before
/// it waits on the GPU.
#[derive(Debug, Clone)]
pub struct SceneHandle(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    scene: Mutex<Scene>,
    /// Signalled when a frame is asked for.
    wanted: Condvar,
}

impl SceneHandle {
    pub(crate) fn new(scene: Scene) -> Self {
        Self(Arc::new(Shared {
            scene: Mutex::new(scene),
            wanted: Condvar::new(),
        }))
    }

    /// Either thread; held for one change or one frame's reads, never longer.
    pub fn lock(&self) -> MutexGuard<'_, Scene> {
        self.0.scene.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// UI thread: change the scene and ask for a frame of it.
    pub(crate) fn change<R>(&self, change: impl FnOnce(&mut Scene) -> R) -> R {
        let result = {
            let mut scene = self.lock();
            let result = change(&mut scene);
            scene.frame_wanted = true;
            result
        };
        self.0.wanted.notify_all();
        result
    }

    /// Whether a frame has been asked for and not yet taken.
    #[must_use]
    pub fn frame_wanted(&self) -> bool {
        self.lock().frame_wanted
    }

    /// Render thread: wait up to `timeout` for a frame to be asked for, or
    /// return at once while the puppet is moving. The scene comes back
    /// locked, its request taken; `None` when the wait timed out.
    pub fn wait_for_frame(&self, timeout: Duration) -> Option<MutexGuard<'_, Scene>> {
        let deadline = Instant::now() + timeout;
        let mut scene = self.lock();
        while !scene.frame_wanted && !scene.moving {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            scene = self
                .0
                .wanted
                .wait_timeout(scene, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        scene.frame_wanted = false;
        Some(scene)
    }
}

// The UI thread and a render thread both hold a handle.
const _: () = {
    const fn shared<T: Send + Sync>() {}
    shared::<SceneHandle>();
};
