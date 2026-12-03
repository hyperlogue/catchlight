//! Record mode's gestures: the arrange gestures and a vertex drag, each
//! recording one keypoint instead of editing base values.
//!
//! A gesture captures the recording at its press, before any scratch, and
//! commits once at the revision it pressed at; if the model moved under it,
//! the gesture is refused and its scratch dropped
//! (packages/editor-web/src/lib/gizmo.tsx, workspace.ts).

use catchlight_core::Vec2;
use catchlight_editor_core::{RecordProperties, Recording};
use catchlight_editor_protocol::{ErrorCode, NodeId, NodePatch, SessionId};

use super::gizmo::{Handle, VertexLayout};
use super::{Button, Gesture, GestureKind, Key, PointerEvent, Tool, arrange};
use crate::modes::record::{Change, MOVED, RecordTarget, RecordTool};
use crate::{Refusal, Replica, Workbench};

/// An arrow key on a focused vertex moves it this many local units, Shift
/// ten (gizmo.tsx:283).
pub const VERTEX_STEP: f32 = 1.0;
pub const VERTEX_SHIFT_STEP: f32 = 10.0;

#[derive(Debug)]
pub struct Drag {
    held: Held,
    recording: Box<Recording>,
    target: RecordTarget,
    /// The revision the recording was captured at.
    rev: u64,
}

#[derive(Debug)]
enum Held {
    Node(arrange::Drag),
    Vertex(VertexDrag),
}

#[derive(Debug)]
struct VertexDrag {
    node: NodeId,
    index: u32,
    /// World units, where the press landed.
    from: Vec2,
    vertices: usize,
    /// One `[x, y]` per vertex, flattened, in local units; `None` until the
    /// pointer moves.
    offsets: Option<Vec<f32>>,
}

impl Drag {
    pub(super) const fn node(&self) -> &NodeId {
        match &self.held {
            Held::Node(drag) => drag.node(),
            Held::Vertex(drag) => &drag.node,
        }
    }

    pub(super) const fn kind(&self) -> GestureKind {
        match &self.held {
            Held::Node(drag) => drag.kind(),
            Held::Vertex(VertexDrag { offsets: None, .. }) => GestureKind::Pressing,
            Held::Vertex(_) => GestureKind::Moving,
        }
    }

    pub(super) const fn handle(&self) -> Option<Handle> {
        match &self.held {
            Held::Node(drag) => drag.handle(),
            Held::Vertex(_) => None,
        }
    }

    pub(super) const fn vertex(&self) -> Option<u32> {
        match &self.held {
            Held::Vertex(drag) => Some(drag.index),
            Held::Node(_) => None,
        }
    }

    /// Holds a scratch deform rather than a scratch transform.
    pub(super) const fn deforms(&self) -> bool {
        matches!(self.held, Held::Vertex(_))
    }

    pub(super) const fn node_drag_mut(&mut self) -> Option<&mut arrange::Drag> {
        match &mut self.held {
            Held::Node(drag) => Some(drag),
            Held::Vertex(_) => None,
        }
    }
}

/// What an arrange edit records: its base values, as recorded properties.
fn properties(patch: NodePatch) -> RecordProperties {
    RecordProperties {
        translate: patch.translate,
        rotate: patch.rotate,
        scale: patch.scale,
        ..RecordProperties::default()
    }
}

fn authored_change(patch: NodePatch) -> Change {
    Change::Properties {
        properties: properties(patch),
        authored_basis: true,
    }
}

impl Replica {
    /// The vertex handle at a viewport position, while a mesh shape is
    /// recorded.
    pub(super) fn record_vertex_at(&self, position: Vec2) -> Option<u32> {
        if !self.vertex_handles_shown() {
            return None;
        }
        VertexLayout::of(&self.scene().lock())?.hit(position)
    }

    pub(super) fn hover_vertex(&mut self, position: Vec2) {
        let hovered = self.record_vertex_at(position);
        if hovered != self.tools.vertex_hovered {
            self.tools.vertex_hovered = hovered;
            self.sync_gizmo();
            self.changed();
        }
    }

    /// Tab order is vertex order, as the web's DOM orders the handles.
    pub(super) fn cycle_vertex_focus(&mut self, back: bool) -> bool {
        let count = self.gizmo_node().map_or(0, |node| self.vertex_count(node)) as u32;
        let next = match (self.tools.vertex_focused, back) {
            _ if count == 0 => None,
            (None, false) => Some(0),
            (None, true) => Some(count - 1),
            (Some(i), false) => (i + 1 < count).then_some(i + 1),
            (Some(i), true) => i.checked_sub(1),
        };
        self.tools.vertex_focused = next;
        self.sync_gizmo();
        self.changed();
        next.is_some()
    }

    pub(super) fn clear_vertex_hover(&mut self) {
        if self.tools.vertex_hovered.take().is_some() {
            self.sync_gizmo();
            self.changed();
        }
    }

    fn vertex_count(&self, node: &NodeId) -> usize {
        self.model()
            .node_mesh(node)
            .map_or(0, catchlight_core::formats::clm::ClmMesh::vertex_count)
    }

    /// The recording a gesture starts with, captured now.
    fn begin(&self) -> Result<(Box<Recording>, RecordTarget, u64), Refusal> {
        let target = self.armed_target().ok_or_else(|| {
            Refusal::new(ErrorCode::BadRequest, "Start recording before editing.")
        })?;
        let recording = self
            .capture(&target)
            .map_err(|error| Refusal::new(ErrorCode::BadTarget, error.to_string()))?;
        Ok((Box::new(recording), target, self.rev()))
    }

    /// Wraps the arrange drag just started in a recording.
    fn hold_node_drag(&mut self, recording: Box<Recording>, target: RecordTarget, rev: u64) {
        if let Gesture::Arrange(drag) = std::mem::take(&mut self.tools.gesture) {
            self.tools.gesture = Gesture::Record(Drag {
                held: Held::Node(drag),
                recording,
                target,
                rev,
            });
        }
        self.sync_gizmo();
    }

    fn start_vertex(
        &mut self,
        index: u32,
        world: Vec2,
        recording: Box<Recording>,
        target: RecordTarget,
        rev: u64,
    ) {
        let vertices = self.vertex_count(&target.node);
        self.tools.gesture = Gesture::Record(Drag {
            held: Held::Vertex(VertexDrag {
                node: target.node.clone(),
                index,
                from: world,
                vertices,
                offsets: None,
            }),
            recording,
            target,
            rev,
        });
        self.sync_gizmo();
        self.changed();
    }

    /// Follows the pointer with a scratch deform on the held vertex.
    pub(super) fn vertex_drag_to(&mut self, event: &PointerEvent) {
        let world = self.world_at(event.position);
        let scene = self.scene().clone();
        let Gesture::Record(Drag {
            held: Held::Vertex(drag),
            ..
        }) = &mut self.tools.gesture
        else {
            return;
        };
        let Some(delta) = scene
            .lock()
            .view()
            .node_delta_from_world(&drag.node, world - drag.from)
        else {
            return;
        };
        let offsets = vertex_offsets(drag.vertices, drag.index, delta);
        let scratch: Vec<Vec2> = offsets
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[x, y]| Vec2::new(x, y))
            .collect();
        drag.offsets = Some(offsets);
        let node = drag.node.clone();
        self.with_scene(|scene| scene.view_mut().set_scratch_deform(&node, &scratch));
    }

    /// An arrow key while recording: the focused vertex, or the transform
    /// as arrange mode's keys move it. `None` when the key records nothing.
    pub(super) fn record_key(&self, key: Key, shift: bool) -> Option<Change> {
        if !self.recording() {
            return None;
        }
        match self.record_tool() {
            RecordTool::Shape => {
                let index = self.tools.vertex_focused?;
                let node = self.gizmo_node()?;
                let step = if shift {
                    VERTEX_SHIFT_STEP
                } else {
                    VERTEX_STEP
                };
                let delta = match key {
                    Key::Left => Vec2::new(-step, 0.0),
                    Key::Right => Vec2::new(step, 0.0),
                    Key::Up => Vec2::new(0.0, step),
                    Key::Down => Vec2::new(0.0, -step),
                    _ => return None,
                };
                Some(Change::Deform(vertex_offsets(
                    self.vertex_count(node),
                    index,
                    delta,
                )))
            }
            RecordTool::Transform => {
                let (_, patch) = self.handle_step(key).or_else(|| self.nudge(key, shift))?;
                Some(authored_change(patch))
            }
        }
    }
}

/// Zero for every vertex but `index`.
fn vertex_offsets(vertices: usize, index: u32, delta: Vec2) -> Vec<f32> {
    let mut offsets = vec![0.0; vertices * 2];
    let at = index as usize * 2;
    if let Some(slot) = offsets.get_mut(at..at + 2) {
        slot.copy_from_slice(&delta.to_array());
    }
    offsets
}

impl Workbench {
    /// A press in record mode. While recording, a vertex or gizmo handle
    /// starts a recording gesture, and a press on the selected node moves
    /// it under the transform tool; otherwise a press picks, as in arrange
    /// mode, and picking another node stops recording.
    pub(super) fn record_press(
        &mut self,
        session: SessionId,
        event: PointerEvent,
    ) -> Result<(), Refusal> {
        let tool = self.tool;
        let replica = self.viewport(session)?;
        if event.button == Button::Primary {
            let world = replica.world_at(event.position);
            if let Some(index) = replica.record_vertex_at(event.position) {
                match replica.begin() {
                    Ok((recording, target, rev)) => {
                        replica.start_vertex(index, world, recording, target, rev);
                    }
                    Err(refusal) => {
                        self.refuse_recording(session, refusal);
                    }
                }
                return Ok(());
            }
            if let Some(handle) = replica.handle_at(event.position) {
                match replica.begin() {
                    Ok((recording, target, rev)) => {
                        if replica.start_handle(handle, world) {
                            replica.hold_node_drag(recording, target, rev);
                        }
                    }
                    Err(refusal) => {
                        self.refuse_recording(session, refusal);
                    }
                }
                return Ok(());
            }
        }
        if replica.pans(&event, tool) {
            replica.start_pan(&event);
            return Ok(());
        }
        if event.button != Button::Primary || tool != Tool::Select {
            return Ok(());
        }
        let world = replica.world_at(event.position);
        let before = replica.selection().cloned();
        let target = replica.press_target(world);
        self.select(session, target.clone())?;
        let replica = self.viewport(session)?;
        let Some(node) = target else {
            return Ok(());
        };
        if !replica.recording()
            || replica.record_tool() != RecordTool::Transform
            || before.as_ref() != Some(&node)
        {
            return Ok(());
        }
        match replica.begin() {
            Ok((recording, target, rev)) => {
                replica.start_move(node, world);
                replica.hold_node_drag(recording, target, rev);
            }
            Err(refusal) => {
                self.refuse_recording(session, refusal);
            }
        }
        Ok(())
    }

    /// Ends a recording gesture: one edit at the revision it pressed at if
    /// it moved, refused if the model moved meanwhile. The scratch is
    /// dropped either way, after the new revision is installed.
    pub(super) fn finish_record(&mut self, session: SessionId) -> Result<(), Refusal> {
        // Edits that arrived during the drag are installed first, so a moved
        // model is seen here rather than refused by the host.
        self.pump();
        let replica = self.viewport(session)?;
        let Gesture::Record(drag) = std::mem::take(&mut replica.tools.gesture) else {
            return Ok(());
        };
        replica.sync_gizmo();
        replica.changed();
        let deforms = drag.deforms();
        let node = drag.node().clone();
        let Drag {
            held,
            recording,
            target,
            rev,
        } = drag;
        let change = match held {
            Held::Node(drag) => replica
                .patch_of(drag)
                .map(|(_, patch)| authored_change(patch)),
            Held::Vertex(drag) => drag.offsets.map(Change::Deform),
        };
        if let Some(change) = change {
            if replica.rev() == rev {
                self.commit_recording(session, &recording, &target, rev, &change)
                    .ok();
            } else {
                self.refuse_recording(session, Refusal::new(ErrorCode::RevisionConflict, MOVED));
            }
        }
        self.viewport(session)?.with_scene(|scene| {
            if deforms {
                scene.view_mut().clear_scratch_deform(&node);
            } else {
                scene.view_mut().clear_scratch_transform(&node);
            }
        });
        Ok(())
    }
}
