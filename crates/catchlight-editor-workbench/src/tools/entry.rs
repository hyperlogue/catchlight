//! The viewport's entry points: plain events in, edits out through the
//! workbench. Each dispatches by the gesture running and then by the mode;
//! the camera's pan, wheel, Space, fit and cancel are shared.

use catchlight_core::Vec2;
use catchlight_editor_protocol::{EditOp, ErrorCode, NodeId, NodePatch, SessionId};

use super::{Button, Gesture, Key, KeyEvent, PointerEvent, Tool, WheelEvent};
use crate::modes::mesh::{NUDGE_SHIFT_STEP, NUDGE_STEP};
use crate::panels::Question;
use crate::{Mode, Refusal, Replica, Workbench};

impl Workbench {
    pub(super) fn viewport(&mut self, session: SessionId) -> Result<&mut Replica, Refusal> {
        self.replica_mut(session).ok_or_else(|| {
            Refusal::new(
                ErrorCode::NoSession,
                format!("session {} is not open in the workbench", session.0),
            )
        })
    }

    /// Refuses while a prompt waits or the command palette is open, ending
    /// any viewport gesture on the session without an edit, as a modal
    /// dialog taking the pointer does.
    pub(crate) fn no_prompt(&mut self, session: Option<SessionId>) -> Result<(), Refusal> {
        if self.prompts().next().is_none() && !self.palette {
            return Ok(());
        }
        if let Some(replica) = session.and_then(|s| self.replica_mut(s)) {
            replica.cancel_gesture();
            replica.set_space(false);
        }
        Err(Refusal::new(
            ErrorCode::BadRequest,
            crate::chrome::PROMPT_WAITS,
        ))
    }

    /// A button went down over the viewport. A gizmo handle takes a primary
    /// press first; then a pan; then the mode's own press. In arrange mode
    /// that selects the node under the pointer and may start moving it; in
    /// mesh mode it is the mesh tool's; in record mode it starts a recording
    /// gesture while recording.
    pub fn pointer_down(&mut self, session: SessionId, event: PointerEvent) -> Result<(), Refusal> {
        self.no_prompt(Some(session))?;
        if let Some(pressed) = self.nudge_press(session, event) {
            return pressed;
        }
        if let Some(pressed) = self.side_press(session, event) {
            return pressed;
        }
        let tool = self.tool;
        let replica = self.viewport(session)?;
        if !matches!(replica.tools.gesture, Gesture::Idle) {
            return Ok(());
        }
        if replica.scene().lock().preview.is_some() {
            replica.start_pan(&event);
            return Ok(());
        }
        if replica.mesh().is_some() {
            if replica.pans(&event, tool) {
                replica.start_pan(&event);
            } else if event.button == Button::Primary {
                replica.mesh_press(&event);
            }
            return Ok(());
        }
        if replica.mode() == Mode::Record {
            return self.record_press(session, event);
        }
        if replica.looks_only() {
            return self.look_press(session, event);
        }
        if event.button == Button::Primary
            && let Some(handle) = replica.handle_at(event.position)
        {
            let world = replica.world_at(event.position);
            if replica.start_handle(handle, world) {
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
        let target = replica.press_target(world);
        self.select(session, target.clone())?;
        if let Some(node) = target {
            self.viewport(session)?.start_move(node, world);
        }
        Ok(())
    }

    /// Outside manual mode a press selects what is under it, and on nothing
    /// pans: the review room only looks.
    fn look_press(&mut self, session: SessionId, event: PointerEvent) -> Result<(), Refusal> {
        let tool = self.tool;
        let replica = self.viewport(session)?;
        if replica.pans(&event, tool) {
            replica.start_pan(&event);
            return Ok(());
        }
        if event.button != Button::Primary {
            return Ok(());
        }
        if self.spot_press(session, event.position) {
            return Ok(());
        }
        let replica = self.viewport(session)?;
        let world = replica.world_at(event.position);
        let target = replica.press_target(world);
        if target.is_none() {
            replica.start_pan(&event);
        }
        self.select(session, target)
    }

    pub fn pointer_move(&mut self, session: SessionId, event: PointerEvent) -> Result<(), Refusal> {
        self.no_prompt(Some(session))?;
        if self.nudge_move(session, &event) {
            return Ok(());
        }
        if let Some(moved) = self.side_move(session, &event) {
            return moved;
        }
        if self.spot_move(session, event.position) {
            return Ok(());
        }
        let replica = self.viewport(session)?;
        match &replica.tools.gesture {
            Gesture::Idle if replica.mesh().is_some() => replica.mesh_hover(event.position),
            Gesture::Idle => replica.hover(event.position),
            Gesture::Pan(_) => replica.pan_to(event.position),
            Gesture::Arrange(_) => replica.drag_to(&event),
            Gesture::Record(drag) if drag.deforms() => replica.vertex_drag_to(&event),
            Gesture::Record(_) => replica.drag_to(&event),
            Gesture::Mesh(_) => replica.mesh_drag_to(&event),
        }
        Ok(())
    }

    /// A button came up. A drag that moved commits one edit and then drops
    /// its scratch, the new revision installed by then; a click commits
    /// nothing.
    pub fn pointer_up(&mut self, session: SessionId, event: PointerEvent) -> Result<(), Refusal> {
        self.no_prompt(Some(session))?;
        if event.button == Button::Primary && self.nudge_release(session) {
            return Ok(());
        }
        if let Some(released) = self.side_release(session, &event) {
            return released;
        }
        if event.button == Button::Primary
            && let Some(spotted) = self.spot_release(session, event.position)
        {
            return spotted;
        }
        let replica = self.viewport(session)?;
        if replica.tools.gesture.button() != Some(event.button) {
            return Ok(());
        }
        if let Gesture::Pan(_) = replica.tools.gesture {
            replica.tools.gesture = Gesture::Idle;
            replica.changed();
            return Ok(());
        }
        if let Gesture::Mesh(_) = replica.tools.gesture {
            replica.mesh_release();
            return Ok(());
        }
        if let Gesture::Record(_) = replica.tools.gesture {
            return self.finish_record(session);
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
        self.no_prompt(Some(session))?;
        self.nudge_leave(session);
        if self.side_leave(session) {
            return Ok(());
        }
        let replica = self.viewport(session)?;
        if !matches!(replica.tools.gesture, Gesture::Idle) {
            return Ok(());
        }
        replica.set_hovered_vertex(None);
        replica.clear_vertex_hover();
        if replica.tools.hovered.is_some() {
            replica.tools.hovered = None;
            replica.sync_gizmo();
            replica.changed();
        }
        Ok(())
    }

    /// The wheel zooms about the pointer.
    pub fn wheel(&mut self, session: SessionId, event: WheelEvent) -> Result<(), Refusal> {
        self.no_prompt(Some(session))?;
        if let Some(zoomed) = self.side_wheel(session, &event) {
            return zoomed;
        }
        self.viewport(session)?.wheel_zoom(&event);
        Ok(())
    }

    /// The window lost focus: any gesture ends without an edit, a mesh drag
    /// restoring the draft, and Space is taken as released.
    pub fn viewport_cancel(&mut self, session: SessionId) -> Result<(), Refusal> {
        self.cancel_spot(session);
        let replica = self.viewport(session)?;
        replica.cancel_gesture();
        replica.set_space(false);
        Ok(())
    }

    /// An undo or redo request during an edit drag only cancels the drag;
    /// `true` when it did.
    pub(crate) fn cancel_drag(&mut self, session: SessionId) -> bool {
        let Some(replica) = self.replica_mut(session) else {
            return false;
        };
        let dragging = matches!(
            replica.tools.gesture,
            Gesture::Arrange(_) | Gesture::Mesh(_) | Gesture::Record(_)
        );
        if dragging {
            replica.cancel_gesture();
        }
        dragging
    }

    /// A key went down with the viewport focused: the web editor's whole
    /// plain-key map, by mode and gesture, and command Z and A. Returns
    /// whether the key was used.
    pub fn key_down(&mut self, session: SessionId, event: KeyEvent) -> Result<bool, Refusal> {
        self.no_prompt(Some(session))?;
        if !self.room.manual {
            return self.look_key(session, event);
        }
        let KeyEvent { key, modifiers } = event;
        let replica = self.viewport(session)?;
        let dragging = matches!(
            replica.tools.gesture,
            Gesture::Arrange(_) | Gesture::Mesh(_) | Gesture::Record(_)
        );
        let mesh = replica.mode() == Mode::Mesh;
        let record = replica.mode() == Mode::Record;
        if modifiers.command {
            return Ok(match key {
                Key::Char('z' | 'Z') => {
                    // A refusal is already a notice.
                    if modifiers.shift {
                        self.redo(session).ok();
                    } else {
                        self.undo(session).ok();
                    }
                    true
                }
                Key::Char('a' | 'A') if mesh && !dragging => replica.select_all_vertices(),
                _ => false,
            });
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
            // Leaving mesh mode comes first; stopping a recording next; then
            // clearing the selection. Escape never leaves record mode.
            Key::Escape if mesh => {
                self.set_mode(session, Mode::Arrange)?;
                return Ok(true);
            }
            Key::Escape if replica.recording() => {
                self.stop_recording(session)?;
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
            Key::Left | Key::Right | Key::Up | Key::Down if mesh => {
                let step = if modifiers.shift {
                    NUDGE_SHIFT_STEP
                } else {
                    NUDGE_STEP
                };
                let delta = match key {
                    Key::Left => Vec2::new(-step, 0.0),
                    Key::Right => Vec2::new(step, 0.0),
                    Key::Up => Vec2::new(0.0, step),
                    _ => Vec2::new(0.0, -step),
                };
                replica.nudge_vertices(delta);
                Ok(true)
            }
            Key::Left | Key::Right | Key::Up | Key::Down if record => {
                let Some(change) = replica.record_key(key, modifiers.shift) else {
                    return Ok(false);
                };
                // A refusal is already a notice.
                self.record_now(session, change).ok();
                Ok(true)
            }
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
            Key::Delete | Key::Backspace if mesh => {
                let selected = replica
                    .mesh()
                    .is_some_and(|mesh| !mesh.selection().is_empty());
                if selected {
                    replica.delete_selected_vertices();
                }
                Ok(selected)
            }
            Key::Delete | Key::Backspace if replica.mode() == Mode::Arrange => {
                // A refusal is already a notice.
                self.delete_selected(session).ok();
                Ok(true)
            }
            Key::Char('f' | 'F') if modifiers.shift => {
                self.toggle_focus();
                Ok(true)
            }
            Key::Char('c' | 'C') => {
                self.comment_on_selection(session)?;
                self.show_review();
                Ok(true)
            }
            Key::Char('?') => {
                self.ask(session, Question::Shortcuts);
                Ok(true)
            }
            Key::Char(c) => {
                match c.to_ascii_lowercase() {
                    // A refusal is already a notice.
                    'm' => {
                        self.toggle_mesh(session).ok();
                    }
                    'r' => {
                        self.toggle_record(session).ok();
                    }
                    'v' => self.set_tool(Tool::Select),
                    'h' => self.set_tool(Tool::Hand),
                    'g' => self.toggle_grid(),
                    'f' => {
                        replica.fit_view();
                    }
                    '+' | '=' => replica.zoom_in(),
                    '-' => replica.zoom_out(),
                    _ => return Ok(false),
                }
                Ok(true)
            }
            Key::Space | Key::Escape | Key::Delete | Key::Backspace => Ok(false),
        }
    }

    /// The keys outside manual mode: looking, commenting and going back to a
    /// version. Keys that edit are not taken.
    fn look_key(&mut self, session: SessionId, event: KeyEvent) -> Result<bool, Refusal> {
        let KeyEvent { key, modifiers } = event;
        if modifiers.command {
            return Ok(match key {
                Key::Char('z' | 'Z') if !modifiers.shift => {
                    if let Err(refusal) = self.go_back_to_newest(session) {
                        self.notify(crate::NoticeLevel::Warning, Some(session), refusal.message);
                    }
                    true
                }
                _ => false,
            });
        }
        if key == Key::Space {
            self.space_everywhere(session, true);
            return Ok(true);
        }
        if key == Key::Escape && self.cancel_spot(session) {
            return Ok(true);
        }
        if key == Key::Escape && self.cancel_nudge(session) {
            return Ok(true);
        }
        let nudging = self.room.look == crate::room::LookTool::Nudge;
        let flips = self
            .comparing_state(session)
            .is_some_and(|compare| compare.layout == crate::room::view::CompareLayout::Flip);
        let holds = self.holds_clip(session);
        let replica = self
            .shown_mut(session)
            .ok_or_else(|| Refusal::no_replica(session))?;
        let panning = !matches!(replica.tools.gesture, Gesture::Idle);
        match key {
            Key::Escape if panning => {
                replica.cancel_gesture();
                Ok(true)
            }
            Key::Escape if replica.selection().is_some() => {
                self.select_shown(session, None)?;
                Ok(true)
            }
            Key::Char('f' | 'F') if modifiers.shift => {
                self.toggle_focus();
                Ok(true)
            }
            Key::Char('c' | 'C') => {
                self.comment_on_selection(session)?;
                self.show_review();
                Ok(true)
            }
            Key::Char('?') => {
                self.ask(session, Question::Shortcuts);
                Ok(true)
            }
            Key::Char('f' | 'F') if flips => {
                self.flip(session)?;
                Ok(true)
            }
            Key::Char('k' | 'K') if holds => {
                self.toggle_clip_play(session)?;
                Ok(true)
            }
            Key::Char(',') if holds => {
                self.step_clip(session, -1)?;
                Ok(true)
            }
            Key::Char('.') if holds => {
                self.step_clip(session, 1)?;
                Ok(true)
            }
            Key::Char('[') if nudging => {
                self.size_nudge_brush(1.0 / crate::room::nudge::BRUSH_STEP);
                Ok(true)
            }
            Key::Char(']') if nudging => {
                self.size_nudge_brush(crate::room::nudge::BRUSH_STEP);
                Ok(true)
            }
            Key::Char(c) => {
                match c.to_ascii_lowercase() {
                    'v' => self.choose_look_tool(crate::room::LookTool::Look),
                    'n' => self.choose_look_tool(crate::room::LookTool::Nudge),
                    'i' => self.toggle_inspect(),
                    'h' => self.set_tool(Tool::Hand),
                    'g' => self.toggle_grid(),
                    'f' => {
                        replica.fit_view();
                        self.camera_moved(session);
                    }
                    '+' | '=' => {
                        replica.zoom_in();
                        self.camera_moved(session);
                    }
                    '-' => {
                        replica.zoom_out();
                        self.camera_moved(session);
                    }
                    _ => return Ok(false),
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    pub fn key_up(&mut self, session: SessionId, event: KeyEvent) -> Result<bool, Refusal> {
        self.no_prompt(Some(session))?;
        if event.key == Key::Space {
            self.space_everywhere(session, false);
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
