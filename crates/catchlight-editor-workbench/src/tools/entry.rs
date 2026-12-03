//! The viewport's entry points: plain events in, edits out through the
//! workbench.

use catchlight_editor_protocol::{EditOp, ErrorCode, NodeId, NodePatch, SessionId};

use super::{Button, Gesture, Key, KeyEvent, PointerEvent, Tool, WheelEvent};
use crate::{Refusal, Replica, Workbench};

impl Workbench {
    fn viewport(&mut self, session: SessionId) -> Result<&mut Replica, Refusal> {
        self.replica_mut(session).ok_or_else(|| {
            Refusal::new(
                ErrorCode::NoSession,
                format!("session {} is not open in the workbench", session.0),
            )
        })
    }

    /// A button went down over the viewport. A gizmo handle takes a primary
    /// press first; then a pan; then the mode's own press, which in arrange
    /// mode selects the node under the pointer and may start moving it.
    pub fn pointer_down(&mut self, session: SessionId, event: PointerEvent) -> Result<(), Refusal> {
        let replica = self.viewport(session)?;
        if !matches!(replica.tools.gesture, Gesture::Idle) {
            return Ok(());
        }
        if event.button == Button::Primary
            && let Some(handle) = replica.handle_at(event.position)
        {
            let world = replica.world_at(event.position);
            if replica.start_handle(handle, world) {
                return Ok(());
            }
        }
        if replica.pans(&event) {
            replica.start_pan(&event);
            return Ok(());
        }
        if event.button != Button::Primary || replica.tool() != Tool::Select {
            return Ok(());
        }
        let world = replica.world_at(event.position);
        let target = replica.press_target(world);
        self.select(session, target.clone())?;
        if let Some(node) = target {
            self.viewport(session)?.start_move(node, world);
        }
        Ok(())
    }

    pub fn pointer_move(&mut self, session: SessionId, event: PointerEvent) -> Result<(), Refusal> {
        let replica = self.viewport(session)?;
        match &replica.tools.gesture {
            Gesture::Idle => replica.hover(event.position),
            Gesture::Pan(_) => replica.pan_to(event.position),
            Gesture::Arrange(_) => replica.drag_to(&event),
        }
        Ok(())
    }

    /// A button came up. A drag that moved commits one edit and then drops
    /// its scratch, the new revision installed by then; a click commits
    /// nothing.
    pub fn pointer_up(&mut self, session: SessionId, event: PointerEvent) -> Result<(), Refusal> {
        let replica = self.viewport(session)?;
        if replica.tools.gesture.button() != Some(event.button) {
            return Ok(());
        }
        if let Gesture::Pan(_) = replica.tools.gesture {
            replica.tools.gesture = Gesture::Idle;
            replica.changed();
            return Ok(());
        }
        // Edits that arrived during the drag are installed first, so the
        // commit applies to the newest authored value at the newest revision.
        self.pump();
        let replica = self.viewport(session)?;
        let node = replica.tools.gesture.node().cloned();
        let commit = replica.finish_drag();
        if let Some((node, patch)) = commit {
            self.commit(session, node, patch);
        }
        if let Some(node) = node {
            self.viewport(session)?
                .with_scene(|scene| scene.view_mut().clear_scratch_transform(&node));
        }
        Ok(())
    }

    /// The pointer left the viewport with no button held: nothing is
    /// hovered. A gesture carries on, as under pointer capture.
    pub fn pointer_leave(&mut self, session: SessionId) -> Result<(), Refusal> {
        let replica = self.viewport(session)?;
        if matches!(replica.tools.gesture, Gesture::Idle) && replica.tools.hovered.is_some() {
            replica.tools.hovered = None;
            replica.sync_gizmo();
            replica.changed();
        }
        Ok(())
    }

    /// The wheel zooms about the pointer.
    pub fn wheel(&mut self, session: SessionId, event: WheelEvent) -> Result<(), Refusal> {
        self.viewport(session)?.wheel_zoom(&event);
        Ok(())
    }

    /// The window lost focus: any gesture ends without an edit, and Space is
    /// taken as released.
    pub fn viewport_cancel(&mut self, session: SessionId) -> Result<(), Refusal> {
        let replica = self.viewport(session)?;
        replica.cancel_gesture();
        replica.set_space(false);
        Ok(())
    }

    /// A key went down with the viewport focused. Returns whether the
    /// viewport used it.
    pub fn key_down(&mut self, session: SessionId, event: KeyEvent) -> Result<bool, Refusal> {
        let KeyEvent { key, modifiers } = event;
        let replica = self.viewport(session)?;
        let dragging = matches!(replica.tools.gesture, Gesture::Arrange(_));
        if modifiers.command {
            if !matches!(key, Key::Char('z' | 'Z')) {
                return Ok(false);
            }
            // An undo or redo request during a drag only cancels the drag.
            if dragging {
                replica.cancel_gesture();
            } else if modifiers.shift {
                // A refusal is already a notice.
                self.redo(session).ok();
            } else {
                self.undo(session).ok();
            }
            return Ok(true);
        }
        match key {
            Key::Space => {
                replica.set_space(true);
                return Ok(true);
            }
            Key::Escape if dragging => {
                replica.cancel_gesture();
                return Ok(true);
            }
            Key::Escape => {
                if replica.selection().is_none() {
                    return Ok(false);
                }
                self.select(session, None)?;
                return Ok(true);
            }
            // Keys that edit or move focus wait for the drag to end.
            _ if dragging => return Ok(false),
            _ => {}
        }
        match key {
            Key::Tab => Ok(replica.cycle_focus(modifiers.shift)),
            Key::Left | Key::Right | Key::Up | Key::Down => {
                let edit = replica
                    .handle_step(key)
                    .or_else(|| replica.nudge(key, modifiers.shift));
                let Some((node, patch)) = edit else {
                    return Ok(false);
                };
                self.commit(session, node, patch);
                Ok(true)
            }
            Key::Char(c) => {
                match c.to_ascii_lowercase() {
                    'v' => replica.set_tool(Tool::Select),
                    'h' => replica.set_tool(Tool::Hand),
                    'g' => replica.toggle_grid(),
                    'f' if !modifiers.shift => {
                        replica.fit_view();
                    }
                    '+' | '=' => replica.zoom_in(),
                    '-' => replica.zoom_out(),
                    _ => return Ok(false),
                }
                Ok(true)
            }
            Key::Space | Key::Escape => Ok(false),
        }
    }

    pub fn key_up(&mut self, session: SessionId, event: KeyEvent) -> Result<bool, Refusal> {
        let replica = self.viewport(session)?;
        if event.key == Key::Space {
            replica.set_space(false);
            return Ok(true);
        }
        Ok(false)
    }

    /// One node edit against the revision the replica holds. A refusal is
    /// left as a notice.
    fn commit(&mut self, session: SessionId, node: NodeId, patch: NodePatch) {
        let Some(replica) = self.replica(session) else {
            return;
        };
        let command = replica.batch(vec![EditOp::NodeSet { node, patch }]);
        self.send(command).ok();
    }
}
