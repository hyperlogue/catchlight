//! Mesh mode's presses: select, drag, add and connect vertices on the draft.
//!
//! The camera's world here is the part's local space, so pointer positions
//! become local positions through it. A drag is one draft gesture: one undo
//! step when it ends, the draft as it was when it is cancelled.

use catchlight_core::Vec2;

use super::vertices::MeshLayout;
use super::{Cursor, Gesture, GestureKind, PointerEvent, Tool};
use crate::modes::mesh::{DRAG_THRESHOLD, Sync};
use crate::{MeshMode, MeshTool, Replica};

#[derive(Debug)]
pub(super) struct Drag {
    indices: Vec<u32>,
    /// Local units, where the press landed.
    from: Vec2,
    moved: bool,
}

impl Drag {
    pub(super) const fn kind(&self) -> GestureKind {
        if self.moved {
            GestureKind::Moving
        } else {
            GestureKind::Pressing
        }
    }
}

impl Replica {
    /// The vertex under a viewport position, in mesh mode.
    pub(super) fn vertex_at(&self, position: Vec2) -> Option<u32> {
        let scene = self.scene().lock();
        MeshLayout::of(&scene)?.hit(scene.mesh()?, position)
    }

    /// A primary press that does not pan. Nothing changes a stale draft.
    pub(super) fn mesh_press(&mut self, event: &PointerEvent) {
        let Some(mesh) = self.mesh() else {
            return;
        };
        if mesh.stale() {
            return;
        }
        let tool = mesh.tool();
        let selection = mesh.selection().to_vec();
        let shift = event.modifiers.shift;
        let local = self.world_at(event.position);
        let Some(index) = self.vertex_at(event.position) else {
            if tool == MeshTool::Add {
                self.add_vertex(local);
            } else if !shift {
                self.set_vertex_selection(Vec::new());
            }
            return;
        };
        if tool == MeshTool::Connect {
            if let Some(&previous) = selection.last()
                && previous != index
            {
                self.toggle_edge(previous, index);
            }
            self.set_vertex_selection(vec![index]);
            return;
        }
        if shift {
            let mut toggled = selection;
            if let Some(at) = toggled.iter().position(|&i| i == index) {
                toggled.remove(at);
            } else {
                toggled.push(index);
            }
            self.set_vertex_selection(toggled);
            return;
        }
        let indices = if selection.contains(&index) {
            selection
        } else {
            vec![index]
        };
        self.set_vertex_selection(indices.clone());
        if let Some(mesh) = self.mesh_mut() {
            mesh.draft.draft.begin_gesture();
        }
        self.tools.gesture = Gesture::Mesh(Drag {
            indices,
            from: local,
            moved: false,
        });
        self.set_hovered_vertex(None);
        self.changed();
    }

    /// Moves the dragged vertices by the pointer's travel since the press.
    /// A move the draft refuses leaves them where they were, with its error.
    pub(super) fn mesh_drag_to(&mut self, event: &PointerEvent) {
        let local = self.world_at(event.position);
        let Gesture::Mesh(mut drag) = std::mem::take(&mut self.tools.gesture) else {
            return;
        };
        let delta = local - drag.from;
        if delta.length() >= DRAG_THRESHOLD || drag.moved {
            drag.moved = true;
            if let Some(mesh) = self.mesh_mut() {
                let moved = mesh
                    .draft
                    .draft
                    .translate_vertices(&drag.indices, delta.to_array());
                mesh.set_error(moved.err().map(|error| error.to_string()));
                self.sync_mesh(Sync::Positions);
            }
        }
        self.tools.gesture = Gesture::Mesh(drag);
    }

    /// Ends the drag as one step of the draft's history.
    pub(super) fn mesh_release(&mut self) {
        let Gesture::Mesh(drag) = std::mem::take(&mut self.tools.gesture) else {
            return;
        };
        let Some(mesh) = self.mesh_mut() else {
            return;
        };
        mesh.draft.draft.end_gesture(true);
        if drag.moved {
            mesh.changed();
            self.sync_mesh(Sync::All);
        }
        self.changed();
    }

    /// Hover follows the pointer while no gesture runs.
    pub(super) fn mesh_hover(&mut self, position: Vec2) {
        let hovered = self.vertex_at(position);
        self.set_hovered_vertex(hovered);
    }

    pub(super) fn set_hovered_vertex(&mut self, hovered: Option<u32>) {
        let Some(mesh) = self.mesh_mut() else {
            return;
        };
        if mesh.hovered != hovered {
            mesh.hovered = hovered;
            self.sync_mesh(Sync::Marks);
        }
    }

    pub(super) fn mesh_cursor(&self, mesh: &MeshMode, tool: Tool) -> Cursor {
        match &self.tools.gesture {
            Gesture::Pan(_) => return Cursor::Grabbing,
            Gesture::Mesh(_) => return Cursor::Move,
            Gesture::Idle | Gesture::Arrange(_) | Gesture::Record(_) => {}
        }
        if tool == Tool::Hand || self.tools.space {
            return Cursor::Grab;
        }
        match (mesh.tool(), mesh.hovered().is_some()) {
            (MeshTool::Connect, true) | (MeshTool::Add, false) => Cursor::Crosshair,
            (MeshTool::Move | MeshTool::Add, true) => Cursor::Move,
            (MeshTool::Move | MeshTool::Connect, false) => Cursor::Default,
        }
    }
}
