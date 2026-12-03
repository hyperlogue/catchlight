//! Authoring a mesh deform at a key: the rest mesh moved, turned and scaled
//! about its origin, written as one key's offsets (`DeformPanel` in
//! `posing-panel.tsx`).

use catchlight_editor_protocol::{
    BindingCellValue, BindingCellWrite, BindingCellsSetArgs, BindingInfo, BindingParams,
    BindingTarget, Command, MeshInfo, NodeId, ParamInfo, ResponseBody, SessionId,
};

use super::{Grid, bindings_of};
use crate::modes::Mode;
use crate::panels::params::param_of;
use crate::panels::properties::{NumberRule, node_info, shown};
use crate::panels::structure::arranging_base;
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

pub const DEFORM_HINT: &str = "Apply an offset, rotation, or scale to the rest mesh at a key. \
     This replaces the deform at that key.";

/// The form's values: a move in mesh units, a turn in degrees and a scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Form {
    cell: usize,
    x: f32,
    y: f32,
    rotate: f32,
    scale: f32,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            cell: 0,
            x: 0.0,
            y: 0.0,
            rotate: 0.0,
            scale: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeformField {
    X,
    Y,
    /// Degrees.
    Rotate,
    Scale,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeformView {
    pub hint: &'static str,
    /// The key select: each key by the param's value there.
    pub keys: Vec<(usize, String)>,
    pub key: usize,
    /// In mesh units.
    pub x: f32,
    pub y: f32,
    /// Degrees.
    pub rotate: f32,
    pub scale: f32,
}

/// Each vertex's offset from rest once the mesh is turned by `degrees` and
/// scaled by `scale` about its origin, then moved by `(x, y)`.
#[must_use]
pub fn deform_offsets(mesh: &MeshInfo, x: f32, y: f32, degrees: f32, scale: f32) -> Vec<[f32; 2]> {
    let radians = degrees.to_radians();
    let (cosine, sine) = (radians.cos() * scale, radians.sin() * scale);
    mesh.verts
        .iter()
        .map(|[vx, vy]| {
            let dx = vx - mesh.origin[0];
            let dy = vy - mesh.origin[1];
            [
                dx * cosine - dy * sine - dx + x,
                dx * sine + dy * cosine - dy + y,
            ]
        })
        .collect()
}

/// The deform binding on `param` alone, if the node has one.
fn deform_binding<'a>(all: &'a [BindingInfo], param: &ParamInfo) -> Option<&'a BindingInfo> {
    all.iter()
        .find(|b| b.target == BindingTarget::Deform && b.param == param.id && b.param_y.is_none())
}

/// Its key positions, or those a new binding on the param starts with.
fn deform_positions(all: &[BindingInfo], param: &ParamInfo) -> Vec<f32> {
    deform_binding(all, param)
        .and_then(|b| b.key_positions.first().cloned())
        .unwrap_or_else(|| param.initial_positions.clone())
}

impl Replica {
    pub(super) fn binding_deform_view(
        &self,
        node: &NodeId,
        param: &ParamInfo,
        all: &[BindingInfo],
        grid: &Grid,
    ) -> Option<DeformView> {
        let vertices = node_info(self, node)?.vertex_count?;
        if vertices == 0 {
            return None;
        }
        let form = grid.deform;
        let keys = deform_positions(all, param)
            .iter()
            .enumerate()
            .map(|(i, k)| (i, shown(param.min + k * (param.max - param.min))))
            .collect();
        Some(DeformView {
            hint: DEFORM_HINT,
            keys,
            key: form.cell,
            x: form.x,
            y: form.y,
            rotate: form.rotate,
            scale: form.scale,
        })
    }

    /// Chooses the key a deform is authored at, posing the param there.
    pub fn choose_deform_key(&mut self, index: usize) {
        if self.mode() != Mode::Arrange {
            return;
        }
        let Some((node, _)) = self.bindings_node() else {
            return;
        };
        let Some(param) = self.bindings_param(&crate::panels::params::params_of(self)) else {
            return;
        };
        let positions = deform_positions(&bindings_of(self, &node), &param);
        let Some(grid) = self.bindings_grid_mut() else {
            return;
        };
        grid.deform.cell = index;
        let at = positions.get(index).copied().unwrap_or(0.0);
        self.set_param(&param.id, param.min + at * (param.max - param.min));
        self.changed();
    }

    /// Commits one of the deform's numbers; any finite change is taken.
    pub fn commit_deform_number(&mut self, field: DeformField, text: &str) {
        let Some(grid) = self.bindings_grid_mut() else {
            return;
        };
        let form = &mut grid.deform;
        let slot = match field {
            DeformField::X => &mut form.x,
            DeformField::Y => &mut form.y,
            DeformField::Rotate => &mut form.rotate,
            DeformField::Scale => &mut form.scale,
        };
        if let Some(value) = NumberRule::ANY.accept(text, *slot) {
            *slot = value;
            self.changed();
        }
    }
}

impl Workbench {
    /// Writes the deform the form describes at its key, replacing the one
    /// there.
    pub fn set_deform_key(&mut self, session: SessionId) -> Result<(), Refusal> {
        arranging_base(self, session)?;
        let Some((node, param)) = self.bindings_shown(session)? else {
            return Ok(());
        };
        let Some(replica) = self.replica(session) else {
            return Ok(());
        };
        let Some(param) = param_of(replica, &param) else {
            return Ok(());
        };
        let form = replica
            .bindings_grid(&node, &param.id)
            .map(|grid| grid.deform)
            .unwrap_or_default();
        let mesh = match replica
            .query(&Command::MeshGet {
                session,
                node: node.clone(),
                if_rev: None,
            })
            .as_deref()
        {
            Ok(ResponseBody::MeshInfo { mesh, .. }) => mesh.clone(),
            _ => return Ok(()),
        };
        let offsets = deform_offsets(&mesh, form.x, form.y, form.rotate, form.scale);
        let command = Command::BindingCellsSet {
            session,
            if_rev: replica.rev(),
            params: BindingParams::one(param.id),
            edit: BindingCellsSetArgs {
                node,
                target: BindingTarget::Deform,
                cells: vec![BindingCellWrite {
                    cell: [u32::try_from(form.cell).unwrap_or(u32::MAX), 0],
                    value: BindingCellValue::Offsets(offsets),
                }],
            },
        };
        self.send(command).map(drop)
    }
}
