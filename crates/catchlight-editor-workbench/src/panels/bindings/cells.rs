//! A binding's cells: authored or derived, posing on a click, committing a
//! typed value, and the selected cell's reset, unset and copy
//! (`binding-grid.tsx`, `param-actions.ts`).

use std::f32::consts::PI;

use catchlight_editor_protocol::{
    BindingAddArgs, BindingCellValue, BindingCellWrite, BindingCellsSetArgs, BindingCellsUnsetArgs,
    BindingIdentity, BindingInfo, BindingTarget, Command, EditOp, ErrorCode, NodeId, ParamInfo,
    ResponseBody, SessionId,
};

use super::{BindingKey, CellRef, Grid, bindings_of, in_degrees};
use crate::notices::NoticeLevel;
use crate::panels::params::keys::value_at_key;
use crate::panels::params::params_of;
use crate::panels::properties::{NumberRule, shown};
use crate::panels::structure::arranging_base;
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

/// Said when a copy's source cell holds nothing to copy.
pub const NOTHING_TO_COPY: &str = "The source key has no value.";

#[derive(Debug, Clone, PartialEq)]
pub struct CellView {
    /// `[x, y]`.
    pub cell: [u32; 2],
    pub authored: bool,
    /// An authored scalar, in display units; `None` for a derived cell and
    /// for every deform cell.
    pub value: Option<f32>,
    /// What the field shows; empty with the placeholder showing.
    pub shown: String,
    /// "Auto" for a derived scalar; "Set" or "—" for a deform cell.
    pub placeholder: &'static str,
    /// Deform cells hold a vertex list that a number cannot edit.
    pub read_only: bool,
    pub selected: bool,
    /// Where the cell sits on each param, its units, and whether it is
    /// authored.
    pub title: String,
}

/// The selected cell's buttons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellActions {
    pub cell: [u32; 2],
    pub copy_armed: bool,
    /// "Copy to…", or "Pick a cell" while armed.
    pub copy_label: &'static str,
}

/// A model value in the cell's display units, and back.
fn to_display(target: BindingTarget, value: f32) -> f32 {
    if in_degrees(target) {
        value * 180.0 / PI
    } else {
        value
    }
}

fn to_model(target: BindingTarget, value: f32) -> f32 {
    if in_degrees(target) {
        value * PI / 180.0
    } else {
        value
    }
}

/// The poses at a cell: the x param's value at key `x`, and the y param's
/// at key `y`.
fn poses_at(binding: &BindingInfo, params: &[ParamInfo], cell: [u32; 2]) -> Vec<(ParamInfo, f32)> {
    let mut poses = Vec::new();
    let axes = std::iter::once(&binding.param).chain(binding.param_y.as_ref());
    for ((axis, index), positions) in axes.zip(cell).zip(&binding.key_positions) {
        if let Some(param) = params.iter().find(|p| &p.id == axis) {
            let value = value_at_key(param, index as usize, positions);
            poses.push((param.clone(), value));
        }
    }
    poses
}

impl Replica {
    pub(super) fn binding_cell_rows(
        &self,
        binding: &BindingInfo,
        params: &[ParamInfo],
        grid: &Grid,
    ) -> Vec<Vec<CellView>> {
        let key = BindingKey::of(binding);
        let deform = binding.target == BindingTarget::Deform;
        let unit = if in_degrees(binding.target) {
            " · degrees"
        } else {
            ""
        };
        (0..binding.height)
            .map(|y| {
                (0..binding.width)
                    .map(|x| {
                        let (row, column) = (y as usize, x as usize);
                        let authored = binding
                            .authored
                            .get(row)
                            .and_then(|r| r.get(column))
                            .copied()
                            .unwrap_or(false);
                        let value = binding
                            .keys
                            .get(row)
                            .and_then(|r| r.get(column))
                            .copied()
                            .flatten()
                            .map(|v| to_display(binding.target, v));
                        let wheres: Vec<String> = poses_at(binding, params, [x, y])
                            .into_iter()
                            .map(|(param, value)| format!("{}: {}", param.name, shown(value)))
                            .collect();
                        CellView {
                            cell: [x, y],
                            authored,
                            shown: value.map(shown).unwrap_or_default(),
                            value,
                            placeholder: match (deform, authored) {
                                (false, _) => "Auto",
                                (true, true) => "Set",
                                (true, false) => "—",
                            },
                            read_only: deform,
                            selected: grid
                                .selected
                                .as_ref()
                                .is_some_and(|s| s.binding == key && s.cell == [x, y]),
                            title: format!(
                                "{}{unit}{}",
                                wheres.join(" · "),
                                if authored {
                                    " · authored key"
                                } else {
                                    " · interpolated"
                                }
                            ),
                        }
                    })
                    .collect()
            })
            .collect()
    }

    /// The binding on the shown node.
    fn bound_binding(&self, binding: &BindingKey) -> Option<(NodeId, BindingInfo)> {
        let (node, _) = self.bindings_node()?;
        let info = bindings_of(self, &node)
            .into_iter()
            .find(|b| binding.matches(b))?;
        Some((node, info))
    }

    /// Arms a copy of the selected cell into the next cell clicked, or
    /// disarms it.
    pub fn toggle_cell_copy(&mut self) {
        if let Some(grid) = self.bindings_grid_mut() {
            grid.copying = if grid.copying.is_some() {
                None
            } else {
                grid.selected.clone()
            };
            self.changed();
        }
    }

    /// Reads cells of a binding, each as its authored value or, with
    /// `derived`, what the model derives there.
    fn read_binding_cells(
        &self,
        node: &NodeId,
        binding: &BindingKey,
        cells: Vec<[u32; 2]>,
        derived: bool,
    ) -> Vec<BindingCellWrite> {
        let answer = self.query(&Command::BindingCellsGet {
            session: self.session(),
            if_rev: None,
            params: binding.params(),
            node: node.clone(),
            target: binding.target,
            cells,
            include_derived: derived,
            vertices: None,
        });
        match answer.as_deref() {
            Ok(ResponseBody::BindingCells { cells, .. }) => cells
                .iter()
                .filter_map(|read| {
                    let value = read.value.clone().or_else(|| read.derived.clone())?;
                    Some(BindingCellWrite {
                        cell: read.cell,
                        value,
                    })
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

impl Workbench {
    fn write_binding_cells(
        &mut self,
        session: SessionId,
        node: NodeId,
        binding: &BindingKey,
        cells: Vec<BindingCellWrite>,
    ) -> Result<(), Refusal> {
        let Some(replica) = self.replica(session) else {
            return Ok(());
        };
        let command = Command::BindingCellsSet {
            session,
            if_rev: replica.rev(),
            params: binding.params(),
            edit: BindingCellsSetArgs {
                node,
                target: binding.target,
                cells,
            },
        };
        self.send(command).map(drop)
    }

    /// A click on a cell. With a copy armed, a cell of the same binding
    /// takes the copied value and anywhere else cancels; otherwise the cell
    /// is selected and its params are posed there.
    pub fn click_cell(
        &mut self,
        session: SessionId,
        binding: &BindingKey,
        cell: [u32; 2],
    ) -> Result<(), Refusal> {
        arranging_base(self, session)?;
        let Some(replica) = self.replica_mut(session) else {
            return Ok(());
        };
        let Some((node, info)) = replica.bound_binding(binding) else {
            return Ok(());
        };
        let copying = replica
            .bindings_grid_mut()
            .and_then(|grid| grid.copying.take());
        replica.changed();
        if let Some(from) = copying
            && &from.binding == binding
        {
            return self.copy_binding_cell(session, node, binding, from.cell, cell);
        }
        let params = params_of(replica);
        if let Some(grid) = replica.bindings_grid_mut() {
            grid.selected = Some(CellRef {
                binding: binding.clone(),
                cell,
            });
        }
        for (param, value) in poses_at(&info, &params, cell) {
            replica.set_param(&param.id, value);
        }
        Ok(())
    }

    fn copy_binding_cell(
        &mut self,
        session: SessionId,
        node: NodeId,
        binding: &BindingKey,
        from: [u32; 2],
        to: [u32; 2],
    ) -> Result<(), Refusal> {
        let Some(replica) = self.replica(session) else {
            return Ok(());
        };
        let Some(source) = replica
            .read_binding_cells(&node, binding, vec![from], true)
            .pop()
        else {
            self.notify(NoticeLevel::Error, Some(session), NOTHING_TO_COPY);
            return Err(Refusal::new(ErrorCode::BadRequest, NOTHING_TO_COPY));
        };
        let write = BindingCellWrite {
            cell: to,
            value: source.value,
        };
        self.write_binding_cells(session, node, binding, vec![write])
    }

    /// Commits a scalar cell's text, in its display units. Deform cells,
    /// and text that is no number or the value the cell holds, send
    /// nothing. A first key creates the binding in the same edit.
    pub fn commit_cell(
        &mut self,
        session: SessionId,
        binding: &BindingKey,
        cell: [u32; 2],
        text: &str,
    ) -> Result<(), Refusal> {
        arranging_base(self, session)?;
        let Some(replica) = self.replica(session) else {
            return Ok(());
        };
        if binding.target == BindingTarget::Deform {
            return Ok(());
        }
        let Some((node, info)) = replica.bound_binding(binding) else {
            return Ok(());
        };
        let held = info
            .keys
            .get(cell[1] as usize)
            .and_then(|row| row.get(cell[0] as usize))
            .copied()
            .flatten();
        // A derived cell holds no value, so any number is a change.
        let current = held.map_or(f32::NAN, |v| to_display(binding.target, v));
        let Some(value) = NumberRule::ANY.accept(text, current) else {
            return Ok(());
        };
        let batch = replica.batch(vec![
            EditOp::BindingAdd {
                params: binding.params(),
                edit: BindingAddArgs {
                    node: node.clone(),
                    target: binding.target,
                    key_positions: None,
                },
            },
            EditOp::BindingCellsSet {
                params: binding.params(),
                edit: BindingCellsSetArgs {
                    node,
                    target: binding.target,
                    cells: vec![BindingCellWrite {
                        cell,
                        value: BindingCellValue::Scalar(to_model(binding.target, value)),
                    }],
                },
            },
        ]);
        self.send(batch).map(drop)
    }

    /// The selected cell, if it is on the shown grid.
    fn selected_binding_cell(&self, session: SessionId) -> Option<(NodeId, BindingInfo, [u32; 2])> {
        let replica = self.replica(session)?;
        let (node, param) = self.bindings_shown(session).ok()??;
        let selected = replica.bindings_grid(&node, &param)?.selected.clone()?;
        let (_, info) = replica.bound_binding(&selected.binding)?;
        Some((node, info, selected.cell))
    }

    /// Authors the identity value in the selected cell: 1 for scale and
    /// opacity, no offset for a deform, 0 otherwise.
    pub fn reset_cell(&mut self, session: SessionId) -> Result<(), Refusal> {
        arranging_base(self, session)?;
        let Some((node, info, cell)) = self.selected_binding_cell(session) else {
            return Ok(());
        };
        let value = match info.identity {
            BindingIdentity::Scalar { scalar } => BindingCellValue::Scalar(scalar),
            BindingIdentity::Deform {
                offset,
                vertex_count,
            } => BindingCellValue::Offsets(vec![offset; vertex_count as usize]),
        };
        let binding = BindingKey::of(&info);
        self.write_binding_cells(
            session,
            node,
            &binding,
            vec![BindingCellWrite { cell, value }],
        )
    }

    /// Un-authors the selected cell, so the model derives it again.
    pub fn unset_cell(&mut self, session: SessionId) -> Result<(), Refusal> {
        arranging_base(self, session)?;
        let Some((node, info, cell)) = self.selected_binding_cell(session) else {
            return Ok(());
        };
        let Some(replica) = self.replica(session) else {
            return Ok(());
        };
        let binding = BindingKey::of(&info);
        let command = Command::BindingCellsUnset {
            session,
            if_rev: replica.rev(),
            params: binding.params(),
            edit: BindingCellsUnsetArgs {
                node,
                target: binding.target,
                cells: vec![cell],
            },
        };
        self.send(command).map(drop)
    }

    /// Negates every authored value of a binding, as one edit.
    pub fn invert_binding(
        &mut self,
        session: SessionId,
        binding: &BindingKey,
    ) -> Result<(), Refusal> {
        arranging_base(self, session)?;
        let Some(replica) = self.replica(session) else {
            return Ok(());
        };
        let Some((node, info)) = replica.bound_binding(binding) else {
            return Ok(());
        };
        let authored: Vec<[u32; 2]> = info
            .authored
            .iter()
            .zip(0..)
            .flat_map(|(row, y)| {
                row.iter()
                    .zip(0..)
                    .filter(|(authored, _)| **authored)
                    .map(move |(_, x)| [x, y])
            })
            .collect();
        if authored.is_empty() {
            return Ok(());
        }
        let cells = replica
            .read_binding_cells(&node, binding, authored, false)
            .into_iter()
            .map(|write| BindingCellWrite {
                cell: write.cell,
                value: match write.value {
                    BindingCellValue::Scalar(v) => BindingCellValue::Scalar(-v),
                    BindingCellValue::Offsets(offsets) => BindingCellValue::Offsets(
                        offsets.into_iter().map(|[x, y]| [-x, -y]).collect(),
                    ),
                },
            })
            .collect();
        self.write_binding_cells(session, node, binding, cells)
    }
}
