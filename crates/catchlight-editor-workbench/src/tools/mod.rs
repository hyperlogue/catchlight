//! Viewport tools and gestures.
//!
//! The UI forwards the viewport's pointer, wheel and key events to the
//! [`Workbench`](crate::Workbench) entry points in [`entry`]. Panning,
//! zooming and fitting the camera are shared by every mode ([`navigate`]);
//! what a primary press does belongs to the mode: arrange ([`arrange`]) or
//! mesh ([`mesh`]). The UI thread is the only writer of a [`ToolState`];
//! what the render thread needs from it is copied into the scene's
//! [`Gizmo`](gizmo::Gizmo) and [`MeshOverlay`](vertices::MeshOverlay).

mod arrange;
pub mod camera;
mod entry;
pub mod gizmo;
mod input;
mod mesh;
mod navigate;
pub mod vertices;

use catchlight_editor_protocol::NodeId;

use crate::modes::mesh::Sync;
use crate::{Mode, Replica};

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
    tool: Tool,
    /// Space is held: a primary press pans.
    space: bool,
    gesture: Gesture,
    hovered: Option<gizmo::Handle>,
    focused: Option<gizmo::Handle>,
    /// The fit of the camera the scene shows: arrange's, or mesh mode's
    /// while it swaps the camera.
    pub(crate) fitting: Fitting,
}

/// At most one gesture runs at a time, from press to release or cancel.
#[derive(Debug, Default)]
enum Gesture {
    #[default]
    Idle,
    Pan(navigate::Pan),
    Arrange(arrange::Drag),
    Mesh(mesh::Drag),
}

impl Gesture {
    const fn button(&self) -> Option<Button> {
        match self {
            Self::Idle => None,
            Self::Pan(pan) => Some(pan.button),
            Self::Arrange(_) | Self::Mesh(_) => Some(Button::Primary),
        }
    }

    /// The node a gesture holds scratch on.
    const fn node(&self) -> Option<&NodeId> {
        match self {
            Self::Arrange(drag) => Some(drag.node()),
            Self::Idle | Self::Pan(_) | Self::Mesh(_) => None,
        }
    }
}

impl Replica {
    pub const fn tool(&self) -> Tool {
        self.tools.tool
    }

    /// Switching tools cancels any gesture.
    pub fn set_tool(&mut self, tool: Tool) {
        if self.tools.tool == tool {
            return;
        }
        self.cancel_gesture();
        self.tools.tool = tool;
        self.tools.hovered = None;
        self.tools.focused = None;
        self.sync_gizmo();
        self.changed();
    }

    #[must_use]
    pub const fn gesture(&self) -> GestureKind {
        match &self.tools.gesture {
            Gesture::Idle => GestureKind::Idle,
            Gesture::Pan(_) => GestureKind::Panning,
            Gesture::Arrange(drag) => drag.kind(),
            Gesture::Mesh(drag) => drag.kind(),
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

    #[must_use]
    pub fn cursor(&self) -> Cursor {
        if let Some(mesh) = self.mesh() {
            return self.mesh_cursor(mesh);
        }
        match &self.tools.gesture {
            Gesture::Pan(_) => Cursor::Grabbing,
            Gesture::Arrange(drag) if drag.kind() == GestureKind::Pressing => Cursor::Default,
            Gesture::Arrange(_) => Cursor::Grabbing,
            Gesture::Mesh(_) => Cursor::Move,
            Gesture::Idle => match self.tools.hovered {
                Some(gizmo::Handle::Corner(_)) => Cursor::ResizeNwse,
                Some(gizmo::Handle::Rotate) => Cursor::Grab,
                None if self.tools.tool == Tool::Hand || self.tools.space => Cursor::Grab,
                None => Cursor::Default,
            },
        }
    }

    /// Whether the selection gizmo is shown: the Select tool has a
    /// selection, outside mesh mode.
    fn gizmo_node(&self) -> Option<&NodeId> {
        (self.tools.tool == Tool::Select && self.mode() != Mode::Mesh)
            .then(|| self.selection())
            .flatten()
    }

    /// Copies what the overlay draws into the scene, asking for a frame
    /// only when it changed.
    pub(crate) fn sync_gizmo(&mut self) {
        let shown = gizmo::Gizmo {
            node: self.gizmo_node().cloned(),
            hovered: self.tools.hovered,
            focused: self.tools.focused,
            active: match &self.tools.gesture {
                Gesture::Arrange(drag) => drag.handle(),
                Gesture::Idle | Gesture::Pan(_) | Gesture::Mesh(_) => None,
            },
        };
        let scene = self.scene().clone();
        if scene.change(|scene| scene.set_gizmo(shown)) {
            self.changed();
        }
    }

    /// Ends the gesture, dropping its scratch or restoring the mesh draft.
    /// The model and its revision are untouched.
    pub(crate) fn cancel_gesture(&mut self) {
        let gesture = std::mem::take(&mut self.tools.gesture);
        if let Some(node) = gesture.node() {
            self.with_scene(|scene| scene.view_mut().clear_scratch_transform(node));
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
        self.tools.hovered = None;
        self.tools.focused = None;
        self.sync_gizmo();
    }

    /// After a new revision is installed.
    pub(crate) fn model_installed(&mut self) {
        self.mesh_model_installed();
        self.auto_fit();
        self.sync_gizmo();
    }
}
