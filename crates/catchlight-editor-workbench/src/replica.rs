//! The workbench's replica of one attached session.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use catchlight_core::Model;
use catchlight_editor_protocol::{
    Camera, Command, EditOp, ErrorCode, NodeId, ParamId, ParamPose, Presence, SessionId,
};
use catchlight_editor_server::{Editor, SessionStatus, model_query};
use catchlight_editor_view::EditorView;
use catchlight_player::{LiveInputValues, Playing};

use crate::changes::Changes;
use crate::clock::Clock;
use crate::host::timed;
use crate::modes::ModeState;
use crate::panels::PanelState;
use crate::presence::{Attending, Outgoing};
use crate::scene::{FrameResults, Scene, SceneHandle};
use crate::tools::ToolState;
use crate::workbench::Refusal;

type QueryAnswer = Result<Arc<catchlight_editor_protocol::ResponseBody>, Refusal>;

/// The session a [`Replica::picture`] names, which no host gives out.
const PICTURE: SessionId = SessionId(u64::MAX);

/// The workbench's replica of one session: a copy of its model at a known
/// revision, fed in process by copying from the host and never edited here,
/// with the session's status as of that revision, the answers to model
/// queries at that revision, and the scene a renderer draws. It also carries
/// the person's working state on that session: the selection and the
/// selected param, the editing mode and the viewport's tools.
///
/// Posing goes through here into the scene and is never an edit. Edits go
/// through [`Workbench`](crate::Workbench), which installs what the host
/// publishes here.
pub struct Replica {
    session: SessionId,
    /// Its structure copied from the host, its textures shared.
    model: Arc<Model>,
    status: SessionStatus,
    /// Keyed by the query's JSON; emptied when the revision moves.
    queries: RefCell<HashMap<String, QueryAnswer>>,
    selection: Option<NodeId>,
    selected_param: Option<ParamId>,
    pub(crate) tools: ToolState,
    pub(crate) mode: ModeState,
    pub(crate) panels: PanelState,
    scene: SceneHandle,
    /// The scene's camera, which only the UI thread moves.
    camera: Camera,
    /// The scene's frame results as last heard or last changed here.
    results: FrameResults,
    pub(crate) presence: Outgoing,
    pub(crate) attending: Attending,
    clock: Arc<dyn Clock>,
    changes: Changes,
}

/// The model and the cached answers are left out.
impl std::fmt::Debug for Replica {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Replica")
            .field("session", &self.session)
            .field("status", &self.status)
            .field("selection", &self.selection)
            .field("selected_param", &self.selected_param)
            .finish_non_exhaustive()
    }
}

impl Replica {
    /// Takes the session's model and status as they are now.
    pub(crate) fn attach(
        host: &Editor,
        session: SessionId,
        clock: Arc<dyn Clock>,
        changes: Changes,
    ) -> Result<Self, Refusal> {
        let (model, status) = timed("attach", || {
            host.with_model_status(session, |model, status| {
                (Arc::new(model.clone()), status.clone())
            })
        })
        .map_err(Refusal::from)?;
        let mut view = EditorView::new();
        view.replace_model(&model);
        view.tick(0.0);
        let scene = Scene::new(view);
        Ok(Self {
            camera: scene.camera(),
            results: scene.results_now(),
            scene: SceneHandle::new(scene),
            session,
            model,
            status,
            queries: RefCell::default(),
            selection: None,
            selected_param: None,
            tools: ToolState::default(),
            mode: ModeState::default(),
            panels: PanelState::default(),
            presence: Outgoing::default(),
            attending: Attending::default(),
            clock,
            changes,
        })
    }

    /// A picture shown beside a session, such as the brief's drawing in
    /// Compare: a model of its own that no host session holds, read-only,
    /// so the host refuses whatever is sent for it.
    pub(crate) fn picture(
        model: Model,
        title: &str,
        clock: Arc<dyn Clock>,
        changes: Changes,
    ) -> Self {
        let model = Arc::new(model);
        let mut view = EditorView::new();
        view.replace_model(&model);
        view.tick(0.0);
        let scene = Scene::new(view);
        Self {
            camera: scene.camera(),
            results: scene.results_now(),
            scene: SceneHandle::new(scene),
            session: PICTURE,
            model,
            status: SessionStatus {
                rev: 0,
                title: title.to_owned(),
                file: None,
                dirty: false,
                undo_steps: 0,
                redo_steps: 0,
                viewing: None,
                read_only_why: Some(catchlight_editor_protocol::ReadOnly::Model),
                save_problem: None,
            },
            queries: RefCell::default(),
            selection: None,
            selected_param: None,
            tools: ToolState::default(),
            mode: ModeState::default(),
            panels: PanelState::default(),
            presence: Outgoing::default(),
            attending: Attending::default(),
            clock,
            changes,
        }
    }

    /// Brings the copy to the session's current revision, keeping pose and
    /// scratch. The model is copied only when the revision moved; a save
    /// changes only the status. Returns whether anything changed.
    pub(crate) fn install(&mut self, host: &Editor) -> Result<bool, Refusal> {
        let held = self.status.rev;
        let (model, status) = timed("install", || {
            host.with_model_status(self.session, |model, status| {
                let moved = status.rev != held;
                (moved.then(|| Arc::new(model.clone())), status.clone())
            })
        })
        .map_err(Refusal::from)?;
        let mut changed = status != self.status;
        self.status = status;
        if let Some(model) = model {
            // A tick at no time evaluates the new model's transforms now, so
            // picking, the gizmo and a gesture's commit read this revision
            // before the render thread's next frame.
            self.change_scene(|scene| {
                scene.preview = None;
                scene.view_mut().replace_model(&model);
                scene.view_mut().tick(0.0);
            });
            self.model = model;
            self.panels.scene = Default::default();
            self.queries.get_mut().clear();
            self.model_installed();
            changed = true;
        }
        if changed {
            self.changes.bump();
        }
        Ok(changed)
    }

    /// By the workbench's clock, for panels with timed work.
    pub(crate) fn now(&self) -> std::time::Instant {
        self.clock.now()
    }

    pub const fn session(&self) -> SessionId {
        self.session
    }

    /// The model as of [`Self::rev`].
    pub fn model(&self) -> &Model {
        &self.model
    }

    pub const fn status(&self) -> &SessionStatus {
        &self.status
    }

    pub const fn rev(&self) -> u64 {
        self.status.rev
    }

    pub fn title(&self) -> &str {
        &self.status.title
    }

    pub const fn dirty(&self) -> bool {
        self.status.dirty
    }

    pub const fn undo_steps(&self) -> usize {
        self.status.undo_steps
    }

    pub const fn redo_steps(&self) -> usize {
        self.status.redo_steps
    }

    /// A saved version shown read-only.
    pub const fn read_only(&self) -> bool {
        self.status.read_only()
    }

    /// Answers a model query about this session at [`Self::rev`], by the
    /// host's own query functions. The same query at the same revision is
    /// answered from a cache.
    pub fn query(&self, command: &Command) -> QueryAnswer {
        if command.session() != Some(self.session) {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                format!("{} does not ask about this session", command.tag()),
            ));
        }
        let key = serde_json::to_string(command)
            .map_err(|e| Refusal::new(ErrorCode::BadRequest, e.to_string()))?;
        if let Some(answer) = self.queries.borrow().get(&key) {
            return answer.clone();
        }
        let answer = model_query(&self.model, command)
            .map(Arc::new)
            .map_err(Refusal::from);
        self.queries.borrow_mut().insert(key, answer.clone());
        answer
    }

    /// An edit batch against the revision this replica holds, for
    /// [`Workbench::send`](crate::Workbench::send).
    pub const fn batch(&self, edits: Vec<EditOp>) -> Command {
        Command::EditApply {
            session: self.session,
            if_rev: self.status.rev,
            edits,
        }
    }

    /// The node the person has selected; [`Workbench::select`] changes it,
    /// since a selection is published at once. It may name a node the model
    /// no longer has.
    ///
    /// [`Workbench::select`]: crate::Workbench::select
    pub const fn selection(&self) -> Option<&NodeId> {
        self.selection.as_ref()
    }

    pub(crate) fn set_selection(&mut self, node: Option<NodeId>) {
        if self.selection != node {
            self.panels.scene = Default::default();
            self.panels.bindings.node_selected();
        }
        self.selection = node;
        self.selection_moved();
        self.presence.selection_changed(self.clock.now());
        self.changes.bump();
    }

    pub const fn selected_param(&self) -> Option<&ParamId> {
        self.selected_param.as_ref()
    }

    pub fn select_param(&mut self, param: Option<ParamId>) {
        self.stop_recording_quietly();
        if self.selected_param != param {
            self.panels.bindings.param_selected();
        }
        self.selected_param = param;
        self.changes.bump();
    }

    /// Asks the app to redraw.
    pub(crate) fn changed(&self) {
        self.changes.bump();
    }

    /// The panels' working state, for a change a view shows.
    pub(crate) fn panels_mut(&mut self) -> &mut PanelState {
        self.changes.bump();
        &mut self.panels
    }

    /// The render thread's door; see [`SceneHandle`].
    pub const fn scene(&self) -> &SceneHandle {
        &self.scene
    }

    /// Changes the scene under its lock and asks for a frame. Posing has its
    /// own methods, which also publish the pose.
    pub fn with_scene<R>(&mut self, change: impl FnOnce(&mut Scene) -> R) -> R {
        let result = self.change_scene(change);
        self.changes.bump();
        result
    }

    fn pose(&mut self, change: impl FnOnce(&mut EditorView) -> bool) -> bool {
        // A nudge holds only on the pose it was made on.
        self.drop_nudge();
        // Posing takes the puppet back from a clip holding it.
        let posed = self.change_scene(|scene| {
            scene.release_clip();
            change(scene.view_mut())
        });
        if posed {
            self.unfollow();
            self.presence.pose_changed(self.clock.now());
            self.recheck_recording();
            self.changes.bump();
        }
        posed
    }

    /// `false` for a param the model lacks.
    pub fn set_param(&mut self, param: &ParamId, value: f32) -> bool {
        self.pose(|view| view.set_param(param, value))
    }

    /// Sets or, with `None`, clears one control's live value.
    pub fn set_control(&mut self, name: &str, value: Option<f32>) {
        self.pose(|view| {
            view.set_control(name, value);
            true
        });
    }

    pub fn set_expression_weight(&mut self, name: &str, weight: Option<f32>) {
        self.pose(|view| {
            view.set_expression_weight(name, weight);
            true
        });
    }

    pub fn set_viseme_weight(&mut self, name: &str, weight: Option<f32>) {
        self.pose(|view| {
            view.set_viseme_weight(name, weight);
            true
        });
    }

    /// `false` when the model has no such clip.
    pub fn play(&mut self, clip: &str) -> bool {
        self.pose(|view| view.play(clip))
    }

    pub fn stop(&mut self) {
        self.pose(|view| {
            view.stop();
            true
        });
    }

    /// Every param back to its default and every live input cleared. A
    /// playing clip plays on.
    pub fn reset_pose(&mut self) {
        self.pose(|view| {
            view.clear_inputs();
            for param in view.params() {
                view.set_param(&param.id, param.default);
            }
            true
        });
    }

    /// `None` when nothing posed it and no driver claims it.
    pub fn param_value(&self, param: &ParamId) -> Option<f32> {
        self.results.params.get(param).copied()
    }

    /// As of the last frame drawn or the last change here.
    pub fn inputs(&self) -> LiveInputValues {
        self.results.inputs.clone()
    }

    /// What the last frame drawn or the last change here left.
    pub(crate) const fn frame_results(&self) -> &FrameResults {
        &self.results
    }

    /// The clip playing as of the last frame drawn or the last change
    /// here.
    pub fn playing(&self) -> Option<Playing> {
        self.results.playing.clone()
    }

    /// The playing clip's name, without copying where it is.
    pub(crate) fn playing_clip(&self) -> Option<&str> {
        self.results.playing.as_ref().map(|p| p.name.as_str())
    }

    pub const fn camera(&self) -> Camera {
        self.camera
    }

    /// Changes the scene and keeps this side's copies of it, taken under
    /// the same lock.
    fn change_scene<R>(&mut self, change: impl FnOnce(&mut Scene) -> R) -> R {
        let (result, camera, results) = self.scene.change(|scene| {
            let result = change(scene);
            (result, scene.camera(), scene.results_now())
        });
        self.camera = camera;
        self.results = results;
        result
    }

    /// Takes the render thread's newest frame results; a frame that
    /// predates this side's last change says nothing new.
    pub(crate) fn hear_frame(&mut self) {
        let heard = self.scene.published();
        if heard.frame <= self.results.frame {
            return;
        }
        if let Some(camera) = heard.clip.and_then(|clip| clip.camera) {
            self.camera = camera;
        }
        if !heard.shows_same(&self.results) {
            if self.sweeping() && heard.params != self.results.params {
                // The sweep's pose reaches other clients as a slider's would.
                self.presence.pose_changed(self.clock.now());
            }
            self.changes.bump();
        }
        self.results = heard;
    }

    /// The person's move: following an agent stops, and so does a clip's
    /// camera.
    pub fn set_camera(&mut self, camera: Camera) {
        self.unfollow();
        self.change_scene(|scene| scene.change_clip(|clip| clip.set_camera(false)));
        self.put_camera(camera);
    }

    /// A move the person did not make, such as a fit to a resized viewport.
    pub(crate) fn put_camera(&mut self, camera: Camera) {
        self.with_scene(|scene| scene.set_camera(camera));
    }

    /// In physical pixels. A camera still fitted refits.
    pub fn set_viewport(&mut self, size: [u32; 2]) {
        self.with_scene(|scene| scene.set_viewport(size));
        self.viewport_changed();
    }

    /// Takes up a presence another client published: its pose, and its
    /// selection if it has one. Not published back.
    pub(crate) fn adopt(&mut self, presence: Presence) {
        self.presence.changed(&presence);
        self.hear_presence(&presence);
        self.change_scene(|scene| {
            for ParamPose { param, value } in &presence.pose {
                scene.view_mut().set_param(param, *value);
            }
        });
        if presence.selection.is_some() {
            self.selection = presence.selection;
            self.selection_moved();
        }
        self.recheck_recording();
        self.changes.bump();
    }

    /// This client's presence now: the selection and every param's value.
    pub(crate) fn presence_now(&self) -> Presence {
        let scene = self.scene.lock();
        let view = scene.view();
        let pose = view
            .params()
            .into_iter()
            .map(|param| ParamPose {
                value: view.param_value(&param.id).unwrap_or(param.default),
                param: param.id,
            })
            .collect();
        Presence {
            pose,
            camera: None,
            selection: self.selection.clone(),
            agent: None,
        }
    }
}
