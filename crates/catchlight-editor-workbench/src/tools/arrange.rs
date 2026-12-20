//! Arrange mode's gestures: pick and move a node, scale and rotate it from
//! the gizmo, and the keys that nudge and step it.
//!
//! Every gesture previews on the puppet as scratch, on the posed value, and
//! commits once, to the authored value, read from the model as it is when
//! the gesture ends.

use std::f32::consts::PI;

use catchlight_core::{ModelNodeKind, ScratchTransform, Transform, Vec2, Vec3};
use catchlight_editor_protocol::{NodeId, NodePatch};

use super::gizmo::{GizmoLayout, Handle};
use super::{Gesture, GestureKind, Key, PointerEvent};
use crate::Replica;

/// A press must move this far, in world units, before it drags
/// (packages/editor-web/src/lib/workspace.ts:251).
pub const DRAG_THRESHOLD: f32 = 0.01;
/// An arrow key nudges the selection this many world units, Shift ten
/// (packages/editor-web/src/editor/CatchlightEditor.tsx:824).
pub const NUDGE_STEP: f32 = 1.0;
pub const NUDGE_SHIFT_STEP: f32 = 10.0;
/// A scale press this close to the pivot, in world units, does nothing
/// (packages/editor-web/src/lib/gizmo.tsx:153).
pub const MIN_PIVOT_DISTANCE: f32 = 0.001;
/// The smallest ratio a scale drag reaches (gizmo.tsx:155).
pub const MIN_SCALE_RATIO: f32 = 0.02;
/// Shift rounds a scale drag's ratio to tenths, never below one tenth
/// (gizmo.tsx:158).
pub const SCALE_SNAP_STEPS: f32 = 10.0;
/// Shift rounds a rotate drag to 15° (gizmo.tsx:174).
pub const ROTATE_SNAP: f32 = PI / 12.0;
/// An arrow key on a focused corner scales by this, up and right growing
/// (gizmo.tsx:327).
pub const KEY_SCALE_STEP: f32 = 1.1;
/// Left and right on the focused rotation handle turn by this, left
/// counter-clockwise (gizmo.tsx:365).
pub const KEY_ROTATE_STEP: f32 = PI / 12.0;

#[derive(Debug)]
pub(super) enum Drag {
    Move(Move),
    Handle(HandleDrag),
}

#[derive(Debug)]
pub(super) struct Move {
    node: NodeId,
    /// World units, where the press landed.
    from: Vec2,
    /// The posed translation less the authored one, kept while the base
    /// moves.
    pose_delta: Vec3,
    /// The world-space drag, once past [`DRAG_THRESHOLD`].
    delta: Option<Vec2>,
}

#[derive(Debug)]
pub(super) struct HandleDrag {
    node: NodeId,
    handle: Handle,
    /// World units.
    from: Vec2,
    pivot: Vec2,
    /// The posed local transform at the press.
    posed: Transform,
    change: Option<Change>,
}

/// What a gizmo handle's drag does to a node.
#[derive(Debug, Clone, Copy)]
pub enum Change {
    Scale(f32),
    /// Radians about Z, counter-clockwise.
    Rotate(f32),
}

impl Drag {
    pub(super) const fn node(&self) -> &NodeId {
        match self {
            Self::Move(m) => &m.node,
            Self::Handle(h) => &h.node,
        }
    }

    pub(super) const fn handle(&self) -> Option<Handle> {
        match self {
            Self::Move(_) => None,
            Self::Handle(h) => Some(h.handle),
        }
    }

    pub(super) const fn kind(&self) -> GestureKind {
        match self {
            Self::Move(Move { delta: None, .. }) => GestureKind::Pressing,
            Self::Move(_) => GestureKind::Moving,
            Self::Handle(HandleDrag {
                handle: Handle::Rotate,
                ..
            }) => GestureKind::Rotating,
            Self::Handle(_) => GestureKind::Scaling,
        }
    }
}

fn authored(replica: &Replica, node: &NodeId) -> Option<Transform> {
    let t = replica.model().node(node)?.properties.transform;
    Some(Transform {
        translation: Vec3::from_array(t.translation),
        rotation: Vec3::from_array(t.rotation),
        scale: Vec2::from_array(t.scale),
    })
}

impl Replica {
    /// The node a press at `world` selects: the front-most hit, except that
    /// a selected group stays selected when the hit is inside it, so a
    /// group is a move tool too. `None` clears the selection.
    pub(crate) fn press_target(&self, world: Vec2) -> Option<NodeId> {
        let picked = self.scene().lock().view().pick_node(world)?;
        Some(self.target_of(picked))
    }

    /// [`Self::press_target`] by the paint the review room picks with.
    pub(crate) fn look_target(&self, world: Vec2) -> Option<NodeId> {
        let picked = self.parts_at(world).into_iter().next()?;
        Some(self.target_of(picked))
    }

    fn target_of(&self, picked: NodeId) -> NodeId {
        let model = self.model();
        if let Some(selected) = self.selection()
            && model
                .node(selected)
                .is_some_and(|node| !matches!(node.kind, ModelNodeKind::Part(_)))
        {
            let mut at = Some(&picked);
            while let Some(node) = at {
                if node == selected {
                    return selected.clone();
                }
                at = model.node(node).and_then(|n| n.parent());
            }
        }
        picked
    }

    pub(super) fn start_move(&mut self, node: NodeId, world: Vec2) {
        let posed = self.scene().lock().view().node_local_transform(&node);
        let pose_delta = match (posed, authored(self, &node)) {
            (Some(posed), Some(base)) => posed.translation - base.translation,
            _ => Vec3::ZERO,
        };
        self.tools.gesture = Gesture::Arrange(Drag::Move(Move {
            node,
            from: world,
            pose_delta,
            delta: None,
        }));
        self.sync_gizmo();
        self.changed();
    }

    /// The gizmo handle at a viewport position, if the gizmo is shown with
    /// its corners and rotation.
    pub(crate) fn handle_at(&self, position: Vec2) -> Option<Handle> {
        let scene = self.scene().lock();
        if scene.gizmo().vertices.is_some() || scene.gizmo().box_only {
            return None;
        }
        GizmoLayout::of(&scene)?.hit(position)
    }

    pub(super) fn start_handle(&mut self, handle: Handle, world: Vec2) -> bool {
        let Some(node) = self.scene().lock().gizmo().node.clone() else {
            return false;
        };
        let Some(base) = authored(self, &node) else {
            return false;
        };
        let (matrix, posed) = {
            let scene = self.scene().lock();
            let view = scene.view();
            (
                view.node_world_transform(&node),
                view.node_local_transform(&node),
            )
        };
        let Some(matrix) = matrix else {
            return false;
        };
        self.tools.gesture = Gesture::Arrange(Drag::Handle(HandleDrag {
            node,
            handle,
            from: world,
            pivot: Vec2::new(matrix.w_axis.x, matrix.w_axis.y),
            posed: posed.unwrap_or(base),
            change: None,
        }));
        self.tools.hovered = None;
        self.sync_gizmo();
        self.changed();
        true
    }

    /// Follows the pointer with scratch.
    pub(super) fn drag_to(&mut self, event: &PointerEvent) {
        let world = self.world_at(event.position);
        let scene = self.scene().clone();
        let Some(drag) = self.tools.gesture.node_drag_mut() else {
            return;
        };
        let (node, scratch) = match drag {
            Drag::Move(drag) => {
                let delta = world - drag.from;
                if delta.length() < DRAG_THRESHOLD && drag.delta.is_none() {
                    return;
                }
                let Some(translate) = scene
                    .lock()
                    .view()
                    .translation_after_world_delta(&drag.node, delta)
                else {
                    return;
                };
                drag.delta = Some(delta);
                let scratch = ScratchTransform {
                    translation: Some(translate + drag.pose_delta),
                    ..ScratchTransform::default()
                };
                (drag.node.clone(), scratch)
            }
            Drag::Handle(drag) => {
                let Some(change) = handle_change(drag, world, event.modifiers.shift) else {
                    return;
                };
                drag.change = Some(change);
                let scratch = match change {
                    Change::Scale(ratio) => ScratchTransform {
                        scale: Some(drag.posed.scale * ratio),
                        ..ScratchTransform::default()
                    },
                    Change::Rotate(angle) => ScratchTransform {
                        rotation: Some(drag.posed.rotation + Vec3::Z * angle),
                        ..ScratchTransform::default()
                    },
                };
                (drag.node.clone(), scratch)
            }
        };
        self.with_scene(|scene| scene.view_mut().set_scratch_transform(&node, scratch));
    }

    /// Ends the drag; what it should commit, against the model as it is
    /// now, if it moved. Its scratch stays until the caller clears it.
    pub(super) fn finish_drag(&mut self) -> Option<(NodeId, NodePatch)> {
        let Gesture::Arrange(drag) = std::mem::take(&mut self.tools.gesture) else {
            return None;
        };
        self.sync_gizmo();
        self.changed();
        self.patch_of(drag)
    }

    /// What a drag that has ended commits, against the model as it is now;
    /// `None` if it never moved.
    pub(super) fn patch_of(&self, drag: Drag) -> Option<(NodeId, NodePatch)> {
        match drag {
            Drag::Move(Move {
                node,
                delta: Some(delta),
                ..
            }) => {
                let translate = self
                    .scene()
                    .lock()
                    .view()
                    .translation_after_world_delta(&node, delta)?;
                let patch = NodePatch {
                    translate: Some(translate.to_array()),
                    ..NodePatch::default()
                };
                Some((node, patch))
            }
            Drag::Move(_) => None,
            Drag::Handle(HandleDrag {
                node,
                change: Some(change),
                ..
            }) => {
                let base = authored(self, &node)?;
                let patch = match change {
                    Change::Scale(ratio) => NodePatch {
                        scale: Some((base.scale * ratio).to_array()),
                        ..NodePatch::default()
                    },
                    Change::Rotate(angle) => NodePatch {
                        rotate: Some((base.rotation + Vec3::Z * angle).to_array()),
                        ..NodePatch::default()
                    },
                };
                Some((node, patch))
            }
            Drag::Handle(_) => None,
        }
    }

    /// Hover follows the pointer while no gesture runs.
    pub(super) fn hover(&mut self, position: Vec2) {
        if self.vertex_handles_shown() {
            self.hover_vertex(position);
            return;
        }
        let hovered = self.handle_at(position);
        if hovered != self.tools.hovered {
            self.tools.hovered = hovered;
            self.sync_gizmo();
            self.changed();
        }
    }

    /// Moves keyboard focus through the handles; `false` when it leaves
    /// them, or there is no gizmo to focus.
    pub(super) fn cycle_focus(&mut self, back: bool) -> bool {
        if self.gizmo_node().is_none() {
            return false;
        }
        if self.vertex_handles_shown() {
            return self.cycle_vertex_focus(back);
        }
        let order = Handle::ALL;
        let at = self
            .tools
            .focused
            .and_then(|focused| order.iter().position(|&h| h == focused));
        let next = match (at, back) {
            (None, false) => Some(order[0]),
            (None, true) => order.last().copied(),
            (Some(i), false) => order.get(i + 1).copied(),
            (Some(i), true) => i.checked_sub(1).map(|i| order[i]),
        };
        self.tools.focused = next;
        self.sync_gizmo();
        self.changed();
        next.is_some()
    }

    /// An arrow key on the focused handle, as one edit. `None` when no
    /// handle has focus or the handle takes no such key: up and down on
    /// the rotation handle fall through to a nudge, as in the web.
    pub(super) fn handle_step(&self, key: Key) -> Option<(NodeId, NodePatch)> {
        let handle = self.tools.focused?;
        let node = self.gizmo_node()?.clone();
        let base = authored(self, &node)?;
        let patch = match (handle, key) {
            (Handle::Corner(_), Key::Up | Key::Right | Key::Down | Key::Left) => {
                let factor = if matches!(key, Key::Up | Key::Right) {
                    KEY_SCALE_STEP
                } else {
                    1.0 / KEY_SCALE_STEP
                };
                NodePatch {
                    scale: Some((base.scale * factor).to_array()),
                    ..NodePatch::default()
                }
            }
            (Handle::Rotate, Key::Left | Key::Right) => {
                let turn = if key == Key::Left {
                    KEY_ROTATE_STEP
                } else {
                    -KEY_ROTATE_STEP
                };
                NodePatch {
                    rotate: Some((base.rotation + Vec3::Z * turn).to_array()),
                    ..NodePatch::default()
                }
            }
            _ => return None,
        };
        Some((node, patch))
    }

    /// An arrow key moves the selection by world units, as one edit.
    pub(super) fn nudge(&self, key: Key, shift: bool) -> Option<(NodeId, NodePatch)> {
        let step = if shift { NUDGE_SHIFT_STEP } else { NUDGE_STEP };
        let delta = match key {
            Key::Left => Vec2::new(-step, 0.0),
            Key::Right => Vec2::new(step, 0.0),
            Key::Up => Vec2::new(0.0, step),
            Key::Down => Vec2::new(0.0, -step),
            _ => return None,
        };
        let node = self.selection()?.clone();
        let translate = self
            .scene()
            .lock()
            .view()
            .translation_after_world_delta(&node, delta)?;
        let patch = NodePatch {
            translate: Some(translate.to_array()),
            ..NodePatch::default()
        };
        Some((node, patch))
    }
}

/// What a handle drag at `world` changes; `None` when it cannot measure.
fn handle_change(drag: &HandleDrag, world: Vec2, snap: bool) -> Option<Change> {
    gizmo_change(drag.handle, drag.from, drag.pivot, world, snap)
}

/// What dragging `handle` from `from` to `to` about `pivot`, all in world
/// units, changes; Shift's `snap` rounds it. `None` when it cannot measure.
pub fn gizmo_change(
    handle: Handle,
    from: Vec2,
    pivot: Vec2,
    to: Vec2,
    snap: bool,
) -> Option<Change> {
    let from = from - pivot;
    let to = to - pivot;
    match handle {
        Handle::Corner(_) => {
            let before = from.length();
            if before < MIN_PIVOT_DISTANCE {
                return None;
            }
            let mut ratio = (to.length() / before).max(MIN_SCALE_RATIO);
            if snap {
                ratio = ((ratio * SCALE_SNAP_STEPS).round() / SCALE_SNAP_STEPS)
                    .max(1.0 / SCALE_SNAP_STEPS);
            }
            Some(Change::Scale(ratio))
        }
        Handle::Rotate => {
            let turned = to.y.atan2(to.x) - from.y.atan2(from.x);
            let mut angle = turned.sin().atan2(turned.cos());
            if snap {
                angle = (angle / ROTATE_SNAP).round() * ROTATE_SNAP;
            }
            Some(Change::Rotate(angle))
        }
    }
}
