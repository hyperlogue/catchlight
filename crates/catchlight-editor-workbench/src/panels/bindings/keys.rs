//! A binding's key strips: one per driving param, its markers posing on a
//! click and moving on a drag (`ParamKeysRoot` with a binding, in
//! `param-slider.tsx`).

use catchlight_editor_protocol::{
    BindingInfo, BindingKeyDeleteArgs, BindingKeyInsertArgs, BindingKeyMoveArgs, Command, ParamId,
    ParamInfo, SessionId,
};

use super::{BindingKey, Grid, KeyDrag, bindings_of};
use crate::modes::Mode;
use crate::panels::params::keys::{between, key_near, markers, normalized, value_at_key};
use crate::panels::params::{KeyMarker, param_of, params_of};
use crate::panels::structure::arranging_base;
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

/// A drag shorter than this, as a fraction of the range, is a click.
const BUDGE: f32 = 1e-4;

#[derive(Debug, Clone, PartialEq)]
pub struct KeyStrip {
    pub axis: ParamId,
    pub name: String,
    pub markers: Vec<KeyMarker>,
    /// The pose sits on no key, so one can be added there.
    pub can_insert: bool,
    /// The pose sits on a key, and the axis keeps one if it goes.
    pub can_delete: bool,
}

/// The positions of `binding` along `axis`.
fn axis_positions<'a>(binding: &'a BindingInfo, axis: &ParamId) -> Option<&'a Vec<f32>> {
    let at = usize::from(&binding.param != axis);
    binding.key_positions.get(at)
}

impl Replica {
    pub(super) fn binding_key_strip(
        &self,
        binding: &BindingInfo,
        axis: &ParamInfo,
        grid: &Grid,
    ) -> KeyStrip {
        let positions = axis_positions(binding, &axis.id)
            .cloned()
            .unwrap_or_default();
        let value = self.param_now(axis);
        let key = BindingKey::of(binding);
        let dragging = grid
            .drag
            .as_ref()
            .filter(|drag| drag.binding == key && drag.axis == axis.id)
            .map(|drag| (drag.index, drag.at));
        let on = key_near(axis, value, &positions);
        KeyStrip {
            axis: axis.id.clone(),
            name: axis.name.clone(),
            markers: markers(axis, &positions, value, true, dragging),
            can_insert: on.is_none(),
            can_delete: on.is_some() && positions.len() >= 2,
        }
    }

    /// The binding on the shown node, with the param of `axis`.
    fn binding_strip_of(
        &self,
        binding: &BindingKey,
        axis: &ParamId,
    ) -> Option<(BindingInfo, ParamInfo, Vec<f32>)> {
        let (node, _) = self.bindings_node()?;
        let info = bindings_of(self, &node)
            .into_iter()
            .find(|b| binding.matches(b))?;
        let param = param_of(self, axis)?;
        let positions = axis_positions(&info, axis)?.clone();
        Some((info, param, positions))
    }

    /// A click on a key poses its param there.
    pub fn click_key(&mut self, binding: &BindingKey, axis: &ParamId, index: usize) -> bool {
        if self.mode() != Mode::Arrange {
            return false;
        }
        let Some((_, param, positions)) = self.binding_strip_of(binding, axis) else {
            return false;
        };
        self.set_param(axis, value_at_key(&param, index, &positions))
    }

    /// Takes hold of a key to drag it, at the revision held now.
    pub fn begin_key_drag(&mut self, binding: &BindingKey, axis: &ParamId, index: usize) {
        let Some((_, _, positions)) = self.binding_strip_of(binding, axis) else {
            return;
        };
        let Some(&at) = positions.get(index) else {
            return;
        };
        let rev = self.rev();
        if let Some(grid) = self.bindings_grid_mut() {
            grid.drag = Some(KeyDrag {
                binding: binding.clone(),
                axis: axis.clone(),
                index,
                at,
                moved: false,
                rev,
            });
            self.changed();
        }
    }

    /// Moves the held key toward `to`, a fraction of the strip, stopping
    /// short of its neighbours.
    pub fn drag_key(&mut self, to: f32) {
        let Some(drag) = self
            .panels
            .bindings
            .grid
            .as_ref()
            .and_then(|g| g.drag.clone())
        else {
            return;
        };
        let Some((_, _, positions)) = self.binding_strip_of(&drag.binding, &drag.axis) else {
            return;
        };
        let at = between(&positions, drag.index, to.clamp(0.0, 1.0));
        let budged = positions
            .get(drag.index)
            .is_some_and(|&here| (at - here).abs() > BUDGE);
        if let Some(held) = self
            .panels
            .bindings
            .grid
            .as_mut()
            .and_then(|g| g.drag.as_mut())
        {
            held.at = at;
            held.moved |= budged;
        }
        self.changed();
    }

    /// Lets go of a dragged key without moving it.
    pub fn cancel_key_drag(&mut self) {
        if let Some(grid) = &mut self.panels.bindings.grid
            && grid.drag.take().is_some()
        {
            self.changed();
        }
    }
}

impl Workbench {
    /// Lets go of a dragged key: a drag moves it, as one edit at the
    /// revision the drag started at, then poses its param there; a click
    /// poses at the key.
    pub fn end_key_drag(&mut self, session: SessionId) -> Result<(), Refusal> {
        arranging_base(self, session)?;
        let Some(replica) = self.replica_mut(session) else {
            return Ok(());
        };
        let Some(drag) = replica
            .panels
            .bindings
            .grid
            .as_mut()
            .and_then(|grid| grid.drag.take())
        else {
            return Ok(());
        };
        replica.changed();
        if !drag.moved {
            replica.click_key(&drag.binding, &drag.axis, drag.index);
            return Ok(());
        }
        let Some((node, _)) = replica.bindings_node() else {
            return Ok(());
        };
        let command = Command::BindingKeyMove {
            session,
            if_rev: Some(drag.rev),
            params: drag.binding.params(),
            edit: BindingKeyMoveArgs {
                node,
                target: drag.binding.target,
                axis: drag.axis.clone(),
                index: u32::try_from(drag.index).unwrap_or(u32::MAX),
                value: drag.at,
            },
        };
        self.send(command)?;
        if let Some(replica) = self.replica_mut(session)
            && let Some(param) = params_of(replica).into_iter().find(|p| p.id == drag.axis)
        {
            replica.set_param(&param.id, param.min + drag.at * (param.max - param.min));
        }
        Ok(())
    }

    /// Adds a key on `axis` of the binding where its param is posed.
    pub fn insert_key(
        &mut self,
        session: SessionId,
        binding: &BindingKey,
        axis: &ParamId,
    ) -> Result<(), Refusal> {
        arranging_base(self, session)?;
        let Some(replica) = self.replica(session) else {
            return Ok(());
        };
        let Some((node, _)) = replica.bindings_node() else {
            return Ok(());
        };
        let Some((_, param, positions)) = replica.binding_strip_of(binding, axis) else {
            return Ok(());
        };
        let value = replica.param_now(&param);
        if key_near(&param, value, &positions).is_some() {
            return Ok(());
        }
        let command = Command::BindingKeyInsert {
            session,
            if_rev: Some(replica.rev()),
            params: binding.params(),
            edit: BindingKeyInsertArgs {
                node,
                target: binding.target,
                axis: axis.clone(),
                value: normalized(&param, value),
            },
        };
        self.send(command).map(drop)
    }

    /// Deletes the key on `axis` the binding's param is posed on; the axis
    /// keeps at least one.
    pub fn delete_key(
        &mut self,
        session: SessionId,
        binding: &BindingKey,
        axis: &ParamId,
    ) -> Result<(), Refusal> {
        arranging_base(self, session)?;
        let Some(replica) = self.replica(session) else {
            return Ok(());
        };
        let Some((node, _)) = replica.bindings_node() else {
            return Ok(());
        };
        let Some((_, param, positions)) = replica.binding_strip_of(binding, axis) else {
            return Ok(());
        };
        let Some(index) = key_near(&param, replica.param_now(&param), &positions) else {
            return Ok(());
        };
        if positions.len() < 2 {
            return Ok(());
        }
        let command = Command::BindingKeyDelete {
            session,
            if_rev: Some(replica.rev()),
            params: binding.params(),
            edit: BindingKeyDeleteArgs {
                node,
                target: binding.target,
                axis: axis.clone(),
                index: u32::try_from(index).unwrap_or(u32::MAX),
            },
        };
        self.send(command).map(drop)
    }
}
