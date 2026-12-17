//! Viewport tools and gestures.
//!
//! The UI forwards the viewport's pointer, wheel and key events to the
//! [`Workbench`] entry points in [`entry`]. Panning,
//! zooming and fitting the camera are shared by every mode ([`navigate`]);
//! what a primary press does belongs to the mode: arrange ([`arrange`]),
//! mesh ([`mesh`]) or record ([`record`]). The UI thread is the only writer of a [`ToolState`];
//! what the render thread needs from it is copied into the scene's
//! [`Gizmo`](gizmo::Gizmo) and [`MeshOverlay`](vertices::MeshOverlay).

mod arrange;
pub mod camera;
mod entry;
pub mod gizmo;
mod input;
mod mesh;
mod navigate;
mod record;
mod sides;
pub mod vertices;

use catchlight_editor_protocol::{NodeId, SessionId};

use crate::modes::mesh::Sync;
use crate::modes::record::{RecordChoices, RecordTool};
use crate::{Mode, Replica, Workbench};

pub use arrange::{Change as GizmoChange, gizmo_change};
pub use navigate::Fitting;

pub use input::{Button, Cursor, Key, KeyEvent, Modifiers, PointerEvent, WheelEvent, WheelUnit};

/// What a primary press in the viewport does when Space is not held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tool {
    /// Picks, moves and transforms nodes.
    #[default]
    Select,
    /// Pans.
    Hand,
}

/// What a press has started, as the UI may show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureKind {
    Idle,
    Panning,
    /// A node is pressed but has not moved past the threshold.
    Pressing,
    Moving,
    Scaling,
    Rotating,
}

/// Viewport tools and gestures on one replica.
#[derive(Debug, Default)]
pub struct ToolState {
    /// Space is held: a primary press pans.
    space: bool,
    gesture: Gesture,
    hovered: Option<gizmo::Handle>,
    focused: Option<gizmo::Handle>,
    /// Record mode's vertex handles, while a mesh shape is recorded.
    vertex_hovered: Option<u32>,
    vertex_focused: Option<u32>,
    /// What recording writes, kept across modes.
    pub(crate) record: RecordChoices,
    /// The fit of the camera the scene shows: arrange's, or mesh mode's
    /// while it swaps the camera.
    pub(crate) fitting: Fitting,
    /// Outside manual mode: a press selects and pans, and never moves.
    pub(crate) looks_only: bool,
    /// The person's nudge on this view, held as scratch.
    pub(crate) nudge: Option<crate::room::nudge::Nudging>,
    /// Nudge's Move shows the gizmo's corners and its turning handle
    /// outside manual mode.
    pub(crate) nudge_handles: bool,
}

/// At most one gesture runs at a time, from press to release or cancel.
#[derive(Debug, Default)]
enum Gesture {
    #[default]
    Idle,
    Pan(navigate::Pan),
    Arrange(arrange::Drag),
    Mesh(mesh::Drag),
    Record(record::Drag),
}

impl Gesture {
    const fn button(&self) -> Option<Button> {
        match self {
            Self::Idle => None,
            Self::Pan(pan) => Some(pan.button),
            Self::Arrange(_) | Self::Mesh(_) | Self::Record(_) => Some(Button::Primary),
        }
    }

    /// The node a gesture holds scratch on.
    const fn node(&self) -> Option<&NodeId> {
        match self {
            Self::Arrange(drag) => Some(drag.node()),
            Self::Record(drag) => Some(drag.node()),
            Self::Idle | Self::Pan(_) | Self::Mesh(_) => None,
        }
    }

    /// Clears the gesture's scratch on the puppet.
    fn clear_scratch(&self, view: &mut catchlight_editor_view::EditorView) {
        let Some(node) = self.node() else {
            return;
        };
        if matches!(self, Self::Record(drag) if drag.deforms()) {
            view.clear_scratch_deform(node);
        } else {
            view.clear_scratch_transform(node);
        }
    }

    /// A drag that moves, scales or turns a node, in arrange mode or
    /// recording.
    const fn node_drag_mut(&mut self) -> Option<&mut arrange::Drag> {
        match self {
            Self::Arrange(drag) => Some(drag),
            Self::Record(drag) => drag.node_drag_mut(),
            Self::Idle | Self::Pan(_) | Self::Mesh(_) => None,
        }
    }
}

impl Replica {
    /// Switching tools cancels any gesture. The window's choice
    /// ([`Workbench::set_tool`]) reaches the scene, which draws the gizmo
    /// for it, this way.
    pub(crate) fn set_tool(&mut self, tool: Tool) {
        if self.scene().lock().tool() == tool {
            return;
        }
        self.cancel_gesture();
        self.with_scene(|scene| scene.set_tool(tool));
        self.clear_handles();
        self.sync_gizmo();
        self.changed();
    }

    pub(crate) fn set_looks_only(&mut self, looks: bool) {
        if self.tools.looks_only == looks {
            return;
        }
        self.cancel_gesture();
        self.tools.looks_only = looks;
        self.clear_handles();
        self.sync_gizmo();
        self.apply_hidden();
        self.changed();
    }

    /// Outside manual mode: a press selects and pans, and never moves.
    pub(crate) const fn looks_only(&self) -> bool {
        self.tools.looks_only
    }

    const fn clear_handles(&mut self) {
        self.tools.hovered = None;
        self.tools.focused = None;
        self.tools.vertex_hovered = None;
        self.tools.vertex_focused = None;
    }

    #[must_use]
    pub const fn gesture(&self) -> GestureKind {
        match &self.tools.gesture {
            Gesture::Idle => GestureKind::Idle,
            Gesture::Pan(_) => GestureKind::Panning,
            Gesture::Arrange(drag) => drag.kind(),
            Gesture::Mesh(drag) => drag.kind(),
            Gesture::Record(drag) => drag.kind(),
        }
    }

    /// A press on the mesh canvas holds the draft in a gesture.
    pub(crate) const fn mesh_gesture(&self) -> bool {
        matches!(self.tools.gesture, Gesture::Mesh(_))
    }

    /// The gizmo handle under the pointer, while no gesture runs.
    pub const fn hovered_handle(&self) -> Option<gizmo::Handle> {
        self.tools.hovered
    }

    /// The gizmo handle with keyboard focus.
    pub const fn focused_handle(&self) -> Option<gizmo::Handle> {
        self.tools.focused
    }

    fn cursor(&self, tool: Tool) -> Cursor {
        if let Some(mesh) = self.mesh() {
            return self.mesh_cursor(mesh, tool);
        }
        match &self.tools.gesture {
            Gesture::Pan(_) => Cursor::Grabbing,
            Gesture::Arrange(drag) if drag.kind() == GestureKind::Pressing => Cursor::Default,
            Gesture::Arrange(_) => Cursor::Grabbing,
            Gesture::Record(drag) if drag.kind() == GestureKind::Pressing => Cursor::Default,
            Gesture::Record(_) => Cursor::Grabbing,
            Gesture::Mesh(_) => Cursor::Move,
            Gesture::Idle if self.tools.vertex_hovered.is_some() => Cursor::Move,
            Gesture::Idle => match self.tools.hovered {
                Some(gizmo::Handle::Corner(_)) => Cursor::ResizeNwse,
                Some(gizmo::Handle::Rotate) => Cursor::Grab,
                None if tool == Tool::Hand || self.tools.space => Cursor::Grab,
                None => Cursor::Default,
            },
        }
    }

    /// Whether the selection gizmo is shown: the Select tool has a
    /// selection, in arrange mode or while recording.
    pub(crate) fn gizmo_node(&self) -> Option<&NodeId> {
        let shown = match self.mode() {
            Mode::Arrange => true,
            Mode::Mesh => false,
            Mode::Record => self.recording(),
        };
        (shown && self.scene().lock().tool() == Tool::Select)
            .then(|| self.selection())
            .flatten()
    }

    /// Recording a mesh shape: the gizmo's handles are the vertices.
    fn vertex_handles_shown(&self) -> bool {
        self.gizmo_node().is_some()
            && self.mode() == Mode::Record
            && self.record_tool() == RecordTool::Shape
    }

    /// Copies what the overlay draws into the scene, asking for a frame
    /// only when it changed.
    pub(crate) fn sync_gizmo(&mut self) {
        let vertices = self.vertex_handles_shown().then(|| gizmo::VertexHandles {
            hovered: self.tools.vertex_hovered,
            focused: self.tools.vertex_focused,
            active: match &self.tools.gesture {
                Gesture::Record(drag) => drag.vertex(),
                _ => None,
            },
        });
        let shown = gizmo::Gizmo {
            node: self.gizmo_node().cloned(),
            hovered: self.tools.hovered,
            focused: self.tools.focused,
            active: match &self.tools.gesture {
                Gesture::Arrange(drag) => drag.handle(),
                Gesture::Record(drag) => drag.handle(),
                Gesture::Idle | Gesture::Pan(_) | Gesture::Mesh(_) => None,
            },
            recording: self.recording(),
            vertices,
            box_only: self.tools.looks_only && !self.tools.nudge_handles,
        };
        let scene = self.scene().clone();
        if scene.change(|scene| scene.set_gizmo(shown)) {
            self.changed();
        }
    }

    /// Ends the gesture, dropping its scratch or restoring the mesh draft.
    /// The model and its revision are untouched.
    pub(crate) fn cancel_gesture(&mut self) {
        self.cancel_nudge_stroke();
        let gesture = std::mem::take(&mut self.tools.gesture);
        if gesture.node().is_some() {
            self.with_scene(|scene| gesture.clear_scratch(scene.view_mut()));
        }
        if let Gesture::Mesh(_) = gesture
            && let Some(mesh) = self.mesh_mut()
        {
            mesh.draft.draft.end_gesture(false);
            self.sync_mesh(Sync::All);
        }
        if !matches!(gesture, Gesture::Idle) {
            self.sync_gizmo();
            self.changed();
        }
    }

    /// After the selection changed by any path: a gesture on another node
    /// ends, and the handles' hover and focus belong to the old gizmo.
    pub(crate) fn selection_moved(&mut self) {
        if self
            .tools
            .gesture
            .node()
            .is_some_and(|node| Some(node) != self.selection())
        {
            self.cancel_gesture();
        }
        self.clear_handles();
        self.record_selection_moved();
        self.sync_gizmo();
    }

    /// After a new revision is installed.
    pub(crate) fn model_installed(&mut self) {
        self.apply_hidden();
        self.mesh_model_installed();
        self.recheck_recording();
        self.auto_fit();
        self.sync_gizmo();
    }

    /// A recording gesture holds scratch.
    pub(crate) const fn record_gesture(&self) -> bool {
        matches!(self.tools.gesture, Gesture::Record(_))
    }
}

/// The tool and the grid are the window's, as the web keeps them in its
/// `Workspace` component: switching model tabs keeps both. Each replica's
/// scene holds a copy for the render thread: the gizmo the tool shows, and
/// the backdrop.
impl Workbench {
    #[must_use]
    pub const fn tool(&self) -> Tool {
        self.tool
    }

    /// Whether the dot grid is on; mesh mode covers it with its
    /// checkerboard and returns to it.
    #[must_use]
    pub const fn grid_shown(&self) -> bool {
        self.grid
    }

    /// The pointer over the session's viewport; the default for a session
    /// with no replica.
    #[must_use]
    pub fn cursor(&self, session: SessionId) -> Cursor {
        self.shown(session)
            .map_or(Cursor::Default, |replica| replica.cursor(self.tool))
    }

    pub fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
        for replica in self.replicas.values_mut() {
            replica.set_tool(tool);
            for shown in replica.version_replicas_mut() {
                shown.set_tool(tool);
            }
        }
        self.changes.bump();
    }

    pub fn toggle_grid(&mut self) {
        self.grid = !self.grid;
        for replica in self.replicas.values_mut() {
            replica.set_grid(self.grid);
            for shown in replica.version_replicas_mut() {
                shown.set_grid(self.grid);
            }
        }
        self.changes.bump();
    }

    /// Gives a replica just made the window's tool and grid, and whether
    /// it only looks.
    pub(crate) fn show_view_on(&self, replica: &mut Replica) {
        replica.set_tool(self.tool);
        replica.set_grid(self.grid);
        replica.set_looks_only(!self.room.manual);
    }

    /// Tells every replica whether a press only looks, after manual mode
    /// changed.
    pub(crate) fn looks_only_everywhere(&mut self) {
        let looks = !self.room.manual;
        for replica in self.replicas.values_mut() {
            replica.set_looks_only(looks);
            for shown in replica.version_replicas_mut() {
                shown.set_looks_only(looks);
            }
        }
    }
}
