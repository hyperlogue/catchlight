//! `deform`: exact deform offsets.

use anyhow::{Result, bail};
use catchlight_editor_protocol::{
    BindingCellRead, BindingCellValue, BindingCellWrite, BindingTarget, Command, EditOp, MeshInfo,
    NodeId,
};
use clap::Subcommand;

use crate::args::{parse_cell, parse_vec2, read_offsets};
use crate::commands::binding::{BindingParamsArg, authored_cells, cell_write};
use crate::route::Route;

#[derive(Subcommand)]
pub enum DeformCmd {
    /// Write a raw deform contribution around the rest mesh origin. An absent
    /// binding gets default endpoint axes.
    Set {
        #[command(flatten)]
        params: BindingParamsArg,
        #[arg(long)]
        node: NodeId,
        #[arg(long, value_parser = parse_cell)]
        cell: [u32; 2],
        #[arg(long, allow_hyphen_values = true, value_parser = parse_vec2, value_name = "X,Y")]
        translate: Option<[f32; 2]>,
        #[arg(long, allow_hyphen_values = true)]
        rotate: Option<f32>,
        #[arg(long, allow_hyphen_values = true, value_parser = parse_vec2, value_name = "X,Y")]
        scale: Option<[f32; 2]>,
    },
    /// Write exact per-vertex offsets from a JSON array; no pose conversion.
    Vertices {
        #[command(flatten)]
        params: BindingParamsArg,
        #[arg(long)]
        node: NodeId,
        #[arg(long, value_parser = parse_cell)]
        cell: [u32; 2],
        #[arg(long)]
        file: String,
    },
    /// Print the per-vertex offsets of a node's deform binding, such as a
    /// mesh group's, as JSON: every authored cell, or the one `--cell`
    /// names.
    Get {
        #[command(flatten)]
        params: BindingParamsArg,
        #[arg(long)]
        node: NodeId,
        #[arg(long, value_parser = parse_cell)]
        cell: Option<[u32; 2]>,
    },
    /// Scale the offsets of a node's deform binding, in one edit: every
    /// authored cell, or the one `--cell` names. `--by 0.5` halves the
    /// motion; `--by 1,0.5` halves only its vertical part.
    Scale {
        #[command(flatten)]
        params: BindingParamsArg,
        #[arg(long)]
        node: NodeId,
        #[arg(long, value_parser = parse_cell)]
        cell: Option<[u32; 2]>,
        #[arg(long, value_name = "F|FX,FY", allow_hyphen_values = true, value_parser = parse_factor)]
        by: [f32; 2],
    },
}

/// One factor for both axes, or one for each.
fn parse_factor(s: &str) -> Result<[f32; 2]> {
    if s.contains(',') {
        return parse_vec2(s);
    }
    let f: f32 = s.trim().parse()?;
    if !f.is_finite() {
        bail!("a factor is a finite number");
    }
    Ok([f, f])
}

/// `cells`' offsets times `by`, as writes; a cell holding no offsets is
/// refused.
fn scaled(cells: Vec<BindingCellRead>, by: [f32; 2]) -> Result<Vec<BindingCellWrite>> {
    cells
        .into_iter()
        .map(|read| match read.value {
            Some(BindingCellValue::Offsets(offsets)) => Ok(BindingCellWrite {
                cell: read.cell,
                value: BindingCellValue::Offsets(
                    offsets
                        .into_iter()
                        .map(|[x, y]| [x * by[0], y * by[1]])
                        .collect(),
                ),
            }),
            _ => bail!(
                "cell {},{} holds no authored offsets",
                read.cell[0],
                read.cell[1]
            ),
        })
        .collect()
}

pub fn route(action: &DeformCmd) -> Route<'_> {
    match action {
        DeformCmd::Get { params, node, cell } => Route::composed(move |remote| {
            let wire = params.wire();
            let cells = match cell {
                Some(cell) => vec![*cell],
                None => authored_cells(&remote.binding(node, &wire, BindingTarget::Deform)?),
            };
            Ok(Command::BindingCellsGet {
                session: remote.session,
                if_rev: Some(remote.guard()?),
                node: node.clone(),
                params: wire,
                target: BindingTarget::Deform,
                cells,
                include_derived: false,
                vertices: None,
            })
        }),
        DeformCmd::Scale {
            params,
            node,
            cell,
            by,
        } => Route::composed(move |remote| {
            let wire = params.wire();
            let cells = match cell {
                Some(cell) => vec![*cell],
                None => authored_cells(&remote.binding(node, &wire, BindingTarget::Deform)?),
            };
            if cells.is_empty() {
                bail!("the deform binding has no authored cells to scale");
            }
            let read = remote.cells(node, wire.clone(), BindingTarget::Deform, cells, false)?;
            let writes: Vec<EditOp> = vec![cell_write(
                node,
                wire,
                BindingTarget::Deform,
                scaled(read, *by)?,
            )];
            remote.batch(writes)
        }),
        DeformCmd::Set { .. } | DeformCmd::Vertices { .. } => write(action),
    }
}

fn write(action: &DeformCmd) -> Route<'_> {
    Route::composed(move |remote| {
        let (params, node, cell, offsets) = match action {
            DeformCmd::Vertices {
                params,
                node,
                cell,
                file,
            } => (params, node, *cell, read_offsets(file)?),
            DeformCmd::Set {
                params,
                node,
                cell,
                translate,
                rotate,
                scale,
            } => {
                let mesh = remote.mesh(node)?;
                let offsets = affine_offsets(
                    &mesh,
                    translate.unwrap_or([0.0; 2]),
                    rotate.unwrap_or(0.0),
                    scale.unwrap_or([1.0; 2]),
                );
                (params, node, *cell, offsets)
            }
            DeformCmd::Get { .. } | DeformCmd::Scale { .. } => {
                unreachable!("routed apart")
            }
        };
        remote.batch(vec![cell_write(
            node,
            params.wire(),
            BindingTarget::Deform,
            vec![BindingCellWrite {
                cell,
                value: BindingCellValue::Offsets(offsets),
            }],
        )])
    })
}

fn affine_offsets(
    mesh: &MeshInfo,
    translate: [f32; 2],
    rotate: f32,
    scale: [f32; 2],
) -> Vec<[f32; 2]> {
    let (sin, cos) = rotate.sin_cos();
    mesh.verts
        .iter()
        .map(|&[x, y]| {
            let dx = (x - mesh.origin[0]) * scale[0];
            let dy = (y - mesh.origin[1]) * scale[1];
            [
                dx * cos - dy * sin + mesh.origin[0] + translate[0] - x,
                dx * sin + dy * cos + mesh.origin[1] + translate[1] - y,
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaling_multiplies_each_offset_and_refuses_a_scalar() {
        let read = |value| BindingCellRead {
            cell: [1, 0],
            authored: true,
            value: Some(value),
            derived: None,
        };
        let writes = scaled(
            vec![read(BindingCellValue::Offsets(vec![
                [2.0, -4.0],
                [0.5, 1.0],
            ]))],
            [0.5, 0.25],
        )
        .unwrap();
        assert_eq!(writes[0].cell, [1, 0]);
        assert_eq!(
            writes[0].value,
            BindingCellValue::Offsets(vec![[1.0, -1.0], [0.25, 0.25]])
        );
        assert!(scaled(vec![read(BindingCellValue::Scalar(1.0))], [2.0, 2.0]).is_err());
        assert_eq!(parse_factor("0.5").unwrap(), [0.5, 0.5]);
        assert_eq!(parse_factor("-1,2").unwrap(), [-1.0, 2.0]);
    }

    #[test]
    fn affine_offsets_respect_the_authored_pivot() {
        let mesh = MeshInfo {
            verts: vec![[12.0, 5.0], [10.0, 8.0]],
            uvs: vec![],
            indices: vec![],
            origin: [10.0, 5.0],
        };
        let offsets = affine_offsets(&mesh, [3.0, 4.0], std::f32::consts::FRAC_PI_2, [2.0, 1.0]);
        assert!((offsets[0][0] - 1.0).abs() < 1e-5);
        assert!((offsets[0][1] - 8.0).abs() < 1e-5);
        assert!(offsets[1][0].abs() < 1e-5);
        assert!((offsets[1][1] - 1.0).abs() < 1e-5);
    }
}
