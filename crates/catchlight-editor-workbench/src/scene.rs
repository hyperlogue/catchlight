//! What a renderer draws for one replica, shared with the render thread.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use catchlight_core::Vec2;
use catchlight_editor_protocol::Camera;
use catchlight_editor_protocol::{NodeId, ParamId};
use catchlight_editor_view::EditorView;
use catchlight_player::{LiveInputValues, Playing};

use crate::overlay::{self, Background, Content, OverlayStyle, Primitive};
use crate::tools::camera;
use crate::tools::gizmo::Gizmo;
use crate::tools::vertices::MeshOverlay;
use catchlight_editor_view::room::clip_play::{ClipAt, ClipPlay, Played};

/// One replica's posed puppet, with what a frame of it needs that the UI
/// decides.
#[derive(Debug)]
pub struct Scene {
    pub(crate) preview: Option<crate::panels::scene::Preview>,
    view: EditorView,
    camera: Camera,
    /// In physical pixels; `[0, 0]` until a viewport reports its size.
    viewport: [u32; 2],
    /// Physical pixels per logical pixel.
    scale_factor: f32,
    gizmo: Gizmo,
    /// The window's tool; the gizmo shows under Select only.
    tool: crate::Tool,
    /// Mesh mode's draft, as the overlay draws it; `None` in other modes.
    mesh: Option<MeshOverlay>,
    content: Content,
    /// The window's grid choice. Mesh mode's checkerboard covers it.
    background: Background,
    style: OverlayStyle,
    frame_wanted: bool,
    moving: bool,
    /// Counts the frames [`Self::frame_results`] has finished.
    frames: u64,
    sweep: Option<Sweep>,
    /// A clip holding the puppet, in place of posing.
    clip: Option<ClipPlay>,
    spots: Vec<Spot>,
    /// Boxes round problems a check found, in world units.
    marks: Vec<[Vec2; 2]>,
    nudge: NudgeMarks,
}

/// A spot on show over a clip's frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    /// Its two corners in world units; a point has them equal.
    pub corners: [Vec2; 2],
    /// Seconds into the held clip it belongs to, from and to, equal for a
    /// moment: it is drawn only while the clip is within half a frame of
    /// them. `None` draws it at every time.
    pub at: Option<[f32; 2]>,
}

/// What the overlay draws of a nudge.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NudgeMarks {
    /// Each nudged part with the vertices the nudge moved, which take a
    /// dot; the part takes a box.
    pub parts: Vec<(NodeId, Vec<u32>)>,
    /// The brush's ring: its centre in world units, its radius in logical
    /// pixels.
    pub brush: Option<(Vec2, f32)>,
}

/// A param swept through its range, never authored (`usePoseSweep` in
/// `posing-panel.tsx`), posed by the render thread at each frame's time.
#[derive(Debug, Clone, PartialEq)]
struct Sweep {
    param: ParamId,
    min: f32,
    max: f32,
    /// The time of the first frame that posed it, in milliseconds on the
    /// render thread's clock; the sweep starts there at mid-range.
    started_ms: Option<f64>,
}

impl Sweep {
    /// Mid-range at the start, then a sine through the range with one
    /// radian per [`SWEEP_RADIAN`](crate::panels::params::SWEEP_RADIAN).
    fn value(&self, elapsed_ms: f64) -> f32 {
        let radian = crate::panels::params::SWEEP_RADIAN.as_secs_f64() * 1000.0;
        #[expect(clippy::cast_possible_truncation, reason = "a pose is an f32")]
        let along = (((elapsed_ms / radian).sin() + 1.0) * 0.5) as f32;
        self.min + along * (self.max - self.min)
    }
}

/// What a frame leaves that the UI shows and only the render thread moves.
/// The render thread hands it over with [`SceneHandle::publish`]; the
/// replica keeps a copy, so reading it takes no lock.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameResults {
    /// The frame it came from; the copy a UI change wrote at frame `n` is
    /// newer than frame `n`'s results.
    pub(crate) frame: u64,
    pub(crate) playing: Option<Playing>,
    /// Every param something poses or drives.
    pub(crate) params: HashMap<ParamId, f32>,
    pub(crate) inputs: LiveInputValues,
    pub(crate) clip: Option<ClipAt>,
}

impl FrameResults {
    /// The same values shown, from whichever frame.
    pub(crate) fn shows_same(&self, other: &Self) -> bool {
        self.playing == other.playing
            && self.params == other.params
            && self.inputs == other.inputs
            && self.clip == other.clip
    }
}

impl Scene {
    pub(crate) fn new(view: EditorView) -> Self {
        let camera = fitted_camera(&view);
        Self {
            preview: None,
            view,
            camera,
            viewport: [0, 0],
            scale_factor: 1.0,
            gizmo: Gizmo::default(),
            tool: crate::Tool::default(),
            mesh: None,
            content: Content::default(),
            background: Background::default(),
            style: OverlayStyle::default(),
            frame_wanted: true,
            moving: false,
            frames: 0,
            sweep: None,
            clip: None,
            spots: Vec::new(),
            marks: Vec::new(),
            nudge: NudgeMarks::default(),
        }
    }

    pub const fn view(&self) -> &EditorView {
        &self.view
    }

    /// The render thread ticks and reads the puppet through this; the UI
    /// thread poses it through a [`Replica`](crate::Replica).
    pub const fn view_mut(&mut self) -> &mut EditorView {
        &mut self.view
    }

    pub const fn preview(&self) -> Option<&crate::panels::scene::Preview> {
        self.preview.as_ref()
    }

    pub fn camera(&self) -> Camera {
        if let Some(p) = &self.preview {
            let c = p.lock().view.camera();
            return Camera {
                center: c.center.to_array(),
                height: c.height,
            };
        }
        self.camera
    }

    pub fn set_camera(&mut self, camera: Camera) {
        if let Some(p) = &self.preview {
            let mut c = p.lock();
            let mut next = c.view.camera();
            next.center = camera.center.into();
            next.height = camera.height;
            let _ = c.view.set_camera(next);
        } else {
            self.camera = camera;
        }
    }

    pub const fn viewport(&self) -> [u32; 2] {
        self.viewport
    }

    pub const fn set_viewport(&mut self, size: [u32; 2]) {
        self.viewport = size;
    }

    pub const fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    pub const fn set_scale_factor(&mut self, scale_factor: f32) {
        self.scale_factor = scale_factor;
    }

    /// The viewport's size in logical pixels, the unit of every pointer
    /// position and overlay primitive.
    #[must_use]
    pub fn logical_size(&self) -> Vec2 {
        let [width, height] = self.viewport;
        let scale = if self.scale_factor > 0.0 {
            self.scale_factor
        } else {
            1.0
        };
        Vec2::new(width as f32, height as f32) / scale
    }

    /// What the tools tell the overlay about the selection gizmo.
    pub const fn gizmo(&self) -> &Gizmo {
        &self.gizmo
    }

    pub(crate) fn set_gizmo(&mut self, gizmo: Gizmo) -> bool {
        if self.gizmo == gizmo {
            return false;
        }
        self.gizmo = gizmo;
        self.frame_wanted = true;
        true
    }

    /// What mesh mode tells the overlay about its draft.
    pub const fn mesh(&self) -> Option<&MeshOverlay> {
        self.mesh.as_ref()
    }

    /// The UI thread changes it through [`SceneHandle::change`], which asks
    /// for a frame.
    pub(crate) const fn mesh_mut(&mut self) -> &mut Option<MeshOverlay> {
        &mut self.mesh
    }

    pub const fn content(&self) -> Content {
        self.content
    }

    pub const fn set_content(&mut self, content: Content) {
        self.content = content;
        self.frame_wanted = true;
    }

    /// The checkerboard while a mesh draft is shown, else the backdrop set.
    pub const fn background(&self) -> Background {
        if self.mesh.is_some() {
            Background::Checker
        } else {
            self.background
        }
    }

    pub const fn tool(&self) -> crate::Tool {
        self.tool
    }

    pub(crate) const fn set_tool(&mut self, tool: crate::Tool) {
        self.tool = tool;
    }

    pub const fn set_background(&mut self, background: Background) {
        self.background = background;
        self.frame_wanted = true;
    }

    pub const fn style(&self) -> OverlayStyle {
        self.style
    }

    pub const fn set_style(&mut self, style: OverlayStyle) {
        self.style = style;
        self.frame_wanted = true;
    }

    /// The overlays of this frame; see [`overlay::overlay`].
    pub fn overlay(&self, out: &mut Vec<Primitive>) {
        overlay::overlay(self, out);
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

    /// Render thread, still holding the scene after preparing a frame:
    /// what that frame leaves for the UI, for [`SceneHandle::publish`].
    pub fn frame_results(&mut self) -> FrameResults {
        self.frames += 1;
        self.results_now()
    }

    /// UI thread, after its own change: the results as that change left
    /// them, as of the last finished frame.
    pub(crate) fn results_now(&self) -> FrameResults {
        let view = &self.view;
        FrameResults {
            frame: self.frames,
            playing: view.playing(),
            params: view
                .puppet()
                .param_ids()
                .filter_map(|id| Some((id.clone(), view.param_value(id)?)))
                .collect(),
            inputs: view.inputs(),
            clip: self.clip.as_ref().map(ClipPlay::at),
        }
    }

    /// Render thread: advances the puppet to `now`, a time on the render
    /// thread's own clock, posing a running sweep for it first. Whether the
    /// puppet is still moving; a sweep keeps it moving.
    pub fn advance(&mut self, now: Duration) -> bool {
        let now_ms = now.as_secs_f64() * 1000.0;
        if let Some(p) = &mut self.preview {
            let elapsed = p
                .now
                .replace(now)
                .map_or(0., |then| now.saturating_sub(then).as_secs_f64());
            return p.lock().frame_at(now_ms, elapsed);
        }
        if let Some(clip) = &mut self.clip {
            let moving = clip.step(&mut self.view, Some(now_ms));
            if let Some(camera) = clip.at().camera {
                self.camera = camera;
            }
            return moving;
        }
        if let Some(sweep) = &mut self.sweep {
            let started = *sweep.started_ms.get_or_insert(now_ms);
            let value = sweep.value(now_ms - started);
            self.view.set_param(&sweep.param, value);
        }
        self.view.frame(now_ms) || self.sweep.is_some()
    }

    /// Sweeps `param` from mid-range, posed there now.
    pub(crate) fn start_sweep(&mut self, param: ParamId, min: f32, max: f32) {
        let sweep = Sweep {
            param,
            min,
            max,
            started_ms: None,
        };
        self.view.set_param(&sweep.param, sweep.value(0.0));
        self.sweep = Some(sweep);
    }

    pub(crate) fn stop_sweep(&mut self) {
        self.sweep = None;
    }

    /// Holds `played` on the puppet, paused at `at` seconds, in place of
    /// any clip held before; the person's own pose comes back with
    /// [`Self::release_clip`].
    pub(crate) fn hold_clip(&mut self, held: u64, played: Arc<Played>, at: f32) {
        self.sweep = None;
        let kept = match self.clip.take() {
            Some(clip) => clip.into_kept(),
            None => {
                self.view.stop();
                self.view.puppet().clone()
            }
        };
        self.clip = Some(ClipPlay::new(held, played, &self.view, kept, at));
        self.change_clip(|_| ());
    }

    /// Gives the puppet back to posing, as it was before a clip held it.
    pub(crate) fn release_clip(&mut self) -> bool {
        let Some(clip) = self.clip.take() else {
            return false;
        };
        *self.view.puppet_mut() = clip.into_kept();
        // An edit may have landed while the clip held the puppet.
        self.view.playback_mut().update_model(|_| ());
        self.view.tick(0.0);
        true
    }

    /// The clip held, and where it is.
    pub(crate) fn clip(&self) -> Option<(&Arc<Played>, ClipAt)> {
        self.clip.as_ref().map(|clip| (clip.played(), clip.at()))
    }

    /// Changes the held clip and shows the frame it is on now.
    pub(crate) fn change_clip<R>(&mut self, change: impl FnOnce(&mut ClipPlay) -> R) -> Option<R> {
        let clip = self.clip.as_mut()?;
        let result = change(clip);
        clip.step(&mut self.view, None);
        if let Some(camera) = clip.at().camera {
            self.camera = camera;
        }
        Some(result)
    }

    /// The spots drawn over the frame now, each its two corners in world
    /// units; a point has them equal.
    #[must_use]
    pub fn spots(&self) -> Vec<[Vec2; 2]> {
        let now = self
            .clip
            .as_ref()
            .map(|clip| (clip.at().time, clip.played().clip.timestep));
        self.spots
            .iter()
            .filter(|spot| match (spot.at, now) {
                (None, _) => true,
                (Some([from, to]), Some((time, step))) => {
                    let slack = step / 2.0 + 1e-4;
                    time >= from - slack && time <= to + slack
                }
                (Some(_), None) => false,
            })
            .map(|spot| spot.corners)
            .collect()
    }

    pub(crate) fn kept_spots(&self) -> &[Spot] {
        &self.spots
    }

    /// The boxes drawn round problems a check found, in world units.
    pub fn marks(&self) -> &[[Vec2; 2]] {
        &self.marks
    }

    pub(crate) fn set_marks(&mut self, marks: Vec<[Vec2; 2]>) {
        if self.marks != marks {
            self.marks = marks;
            self.frame_wanted = true;
        }
    }

    pub(crate) fn set_spots(&mut self, spots: Vec<Spot>) {
        if self.spots != spots {
            self.spots = spots;
            self.frame_wanted = true;
        }
    }

    pub const fn nudge_marks(&self) -> &NudgeMarks {
        &self.nudge
    }

    pub(crate) fn set_nudge_marks(&mut self, marks: NudgeMarks) {
        if self.nudge != marks {
            self.nudge = marks;
            self.frame_wanted = true;
        }
    }
}

/// The camera that shows the whole posed model in a square, until the
/// viewport's size lets the tools fit it properly; the default framing when
/// nothing is drawn.
fn fitted_camera(view: &EditorView) -> Camera {
    view.bounds()
        .and_then(|bounds| camera::fit(bounds, Vec2::ZERO))
        .unwrap_or(Camera {
            center: [0.0, 0.0],
            height: camera::DEFAULT_HEIGHT,
        })
}

/// One scene, held by the UI thread and a render thread.
///
/// The lock guards the whole scene. The UI thread takes it briefly, through
/// a [`Replica`](crate::Replica), to pose, to write scratch or to move the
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
    /// The last frame's results, apart from the scene's lock so handing
    /// them over never waits on a frame being prepared.
    published: Mutex<FrameResults>,
}

impl SceneHandle {
    pub(crate) fn new(scene: Scene) -> Self {
        Self(Arc::new(Shared {
            scene: Mutex::new(scene),
            wanted: Condvar::new(),
            published: Mutex::default(),
        }))
    }

    /// Whether both are the one scene.
    #[must_use]
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Either thread; held for one change or one frame's reads, never longer.
    pub fn lock(&self) -> MutexGuard<'_, Scene> {
        self.0.scene.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Render thread: hands a frame's results to the UI thread, which takes
    /// them at its next pump. `true` when what the UI shows changed, so the
    /// UI thread should be told even of a frame that leaves nothing moving.
    pub fn publish(&self, results: FrameResults) -> bool {
        let mut published = self
            .0
            .published
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let changed = !published.shows_same(&results);
        *published = results;
        changed
    }

    pub(crate) fn published(&self) -> FrameResults {
        self.0
            .published
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// UI thread: change the scene and ask for a frame of it.
    pub fn change<R>(&self, change: impl FnOnce(&mut Scene) -> R) -> R {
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

/// The same scene, not an equal one.
impl PartialEq for SceneHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Joins the scenes of a compare in time. The UI thread holds it while it
/// changes every side, and the render thread while it advances them, so a
/// clip started on both sides starts between the same two frames.
#[derive(Debug, Clone, Default)]
pub struct TimeLink(Arc<Mutex<()>>);

impl TimeLink {
    /// Taken before any scene's own lock, never while holding one.
    pub fn hold(&self) -> MutexGuard<'_, ()> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl PartialEq for TimeLink {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Part of the viewport, in physical pixels from its top-left corner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    #[must_use]
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }
}

/// One scene drawn into the viewport.
#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub scene: SceneHandle,
    /// Where the scene's frame sits, the size its viewport is told.
    pub frame: PixelRect,
    /// What of the viewport it draws on: all of its frame, part of it for
    /// a wipe, or nothing for the side a flip hides, which still advances
    /// with the shown one.
    pub shows: PixelRect,
}

/// What the viewport draws, in order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Panes {
    pub panes: Vec<Pane>,
    /// A compare's link, held while its scenes advance.
    pub link: Option<TimeLink>,
}

// The UI thread and a render thread both hold a handle.
const _: () = {
    const fn shared<T: Send + Sync>() {}
    shared::<SceneHandle>();
    shared::<TimeLink>();
};
