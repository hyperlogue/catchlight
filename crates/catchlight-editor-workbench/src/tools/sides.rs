//! The pointer and keys over a held version or a compare in the review
//! room. A press selects and pans on the side under the pointer and never
//! edits; while the camera is linked both sides follow; a press on a wipe's
//! divider drags it.

use catchlight_core::Vec2;
use catchlight_editor_protocol::{NodeId, SessionId};

use super::{Button, Gesture, PointerEvent, WheelEvent};
use crate::room::view::{Pressed, Side, Which};
use crate::{Refusal, Replica, Workbench};

/// What the pointer acts on in place of the live model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Aim {
    Held,
    Side(Which),
}

impl Workbench {
    /// The viewport's input goes to a held version or a compare rather
    /// than the live model's tools: only outside manual mode.
    fn aims_elsewhere(&self, session: SessionId) -> bool {
        !self.room.manual
            && (self.viewing(session).is_some() || self.comparing_state(session).is_some())
    }

    fn aimed_mut(&mut self, session: SessionId, aim: Aim) -> Option<&mut Replica> {
        match aim {
            Aim::Held => self
                .replica_mut(session)?
                .panels
                .versions
                .viewing
                .as_mut()
                .map(|viewing| &mut *viewing.replica),
            Aim::Side(which) => self.side_replica_mut(session, which),
        }
    }

    /// Where the pointer at `position` lands: the held version, or the
    /// compare's side under it once open, with the position in that side's
    /// frame.
    fn aim_at(&self, session: SessionId, position: Vec2) -> Option<(Aim, Vec2)> {
        if self.viewing(session).is_some() {
            return Some((Aim::Held, position));
        }
        let (which, local) = self.side_at(session, position)?;
        self.side_replica(session, which)?;
        Some((Aim::Side(which), local))
    }

    fn live_side(&self, session: SessionId, aim: Aim) -> bool {
        match aim {
            Aim::Held => false,
            Aim::Side(which) => self
                .comparing_state(session)
                .is_some_and(|compare| compare.side(which).side == Side::Live),
        }
    }

    /// Selects on what the panels show; on the live model the selection is
    /// published, as any selection there is.
    pub(crate) fn select_shown(
        &mut self,
        session: SessionId,
        node: Option<NodeId>,
    ) -> Result<(), Refusal> {
        let live = self.shown(session).map(Replica::session) == Some(session);
        if live {
            return self.select(session, node);
        }
        if let Some(shown) = self.shown_mut(session) {
            shown.set_selection(node);
        }
        Ok(())
    }

    /// A compare's other side takes the camera of the side the panels
    /// show, after a zoom or a fit there.
    pub(crate) fn camera_moved(&mut self, session: SessionId) {
        if let Some(focus) = self.comparing_state(session).map(|compare| compare.focus) {
            self.link_camera(session, focus);
        }
    }

    /// `None` when the press is the live model's.
    pub(super) fn side_press(
        &mut self,
        session: SessionId,
        event: PointerEvent,
    ) -> Option<Result<(), Refusal>> {
        if !self.aims_elsewhere(session) {
            return None;
        }
        if event.button == Button::Primary && self.on_divider(session, event.position.x) {
            if let Some(compare) = self.comparing_mut(session) {
                compare.pressed = Some(Pressed::Divider);
            }
            return Some(Ok(()));
        }
        let Some((aim, position)) = self.aim_at(session, event.position) else {
            return Some(Ok(()));
        };
        if let Aim::Side(which) = aim
            && let Some(compare) = self.comparing_mut(session)
        {
            compare.pressed = Some(Pressed::Side(which));
            if compare.focus != which {
                compare.focus = which;
                self.changes.bump();
            }
        }
        let event = PointerEvent { position, ..event };
        let tool = self.tool;
        let manual = self.room.manual;
        let live = self.live_side(session, aim);
        let replica = self.aimed_mut(session, aim)?;
        if !matches!(replica.tools.gesture, Gesture::Idle) {
            return Some(Ok(()));
        }
        if replica.pans(&event, tool) {
            replica.start_pan(&event);
            return Some(Ok(()));
        }
        if event.button != Button::Primary {
            return Some(Ok(()));
        }
        let world = replica.world_at(event.position);
        let target = if manual {
            replica.press_target(world)
        } else {
            replica.look_target(world)
        };
        if target.is_none() {
            replica.start_pan(&event);
        }
        if live {
            return Some(self.select(session, target));
        }
        replica.set_selection(target);
        Some(Ok(()))
    }

    pub(super) fn side_move(
        &mut self,
        session: SessionId,
        event: &PointerEvent,
    ) -> Option<Result<(), Refusal>> {
        if !self.aims_elsewhere(session) {
            return None;
        }
        match self.comparing_state(session).and_then(|c| c.pressed) {
            Some(Pressed::Divider) => {
                self.drag_divider(session, event.position.x);
                return Some(Ok(()));
            }
            Some(Pressed::Side(which)) => {
                let offset = self.side_offset(session, which);
                let position = Vec2::new(event.position.x - offset, event.position.y);
                if let Some(replica) = self.side_replica_mut(session, which)
                    && let Gesture::Pan(_) = replica.tools.gesture
                {
                    replica.pan_to(position);
                }
                self.link_camera(session, which);
                return Some(Ok(()));
            }
            None => {}
        }
        let Some((aim, position)) = self.aim_at(session, event.position) else {
            return Some(Ok(()));
        };
        let replica = self.aimed_mut(session, aim)?;
        match replica.tools.gesture {
            Gesture::Pan(_) => replica.pan_to(position),
            Gesture::Idle => replica.hover(position),
            _ => {}
        }
        Some(Ok(()))
    }

    pub(super) fn side_release(
        &mut self,
        session: SessionId,
        event: &PointerEvent,
    ) -> Option<Result<(), Refusal>> {
        if !self.aims_elsewhere(session) {
            return None;
        }
        let aim = match self.comparing_mut(session) {
            Some(compare) => match compare.pressed.take() {
                Some(Pressed::Side(which)) => Aim::Side(which),
                Some(Pressed::Divider) | None => return Some(Ok(())),
            },
            None => Aim::Held,
        };
        if let Some(replica) = self.aimed_mut(session, aim)
            && replica.tools.gesture.button() == Some(event.button)
        {
            replica.tools.gesture = Gesture::Idle;
            replica.changed();
        }
        Some(Ok(()))
    }

    pub(super) fn side_wheel(
        &mut self,
        session: SessionId,
        event: &WheelEvent,
    ) -> Option<Result<(), Refusal>> {
        if !self.aims_elsewhere(session) {
            return None;
        }
        let Some((aim, position)) = self.aim_at(session, event.position) else {
            return Some(Ok(()));
        };
        self.aimed_mut(session, aim)?
            .wheel_zoom(&WheelEvent { position, ..*event });
        if let Aim::Side(which) = aim {
            self.link_camera(session, which);
        }
        Some(Ok(()))
    }

    /// Nothing is hovered on any side once the pointer leaves.
    pub(super) fn side_leave(&mut self, session: SessionId) -> bool {
        if !self.aims_elsewhere(session) {
            return false;
        }
        for aim in [Aim::Held, Aim::Side(Which::A), Aim::Side(Which::B)] {
            if let Some(replica) = self.aimed_mut(session, aim)
                && matches!(replica.tools.gesture, Gesture::Idle)
                && replica.tools.hovered.take().is_some()
            {
                replica.sync_gizmo();
                replica.changed();
            }
        }
        true
    }

    /// Space held or let go on every model the viewport shows.
    pub(super) fn space_everywhere(&mut self, session: SessionId, held: bool) {
        if let Some(replica) = self.replica_mut(session) {
            replica.set_space(held);
            for shown in replica.version_replicas_mut() {
                shown.set_space(held);
            }
        }
    }
}
