use catchlight_core::InterpolateMode;
use catchlight_core::formats::clm::{ClmBinding, ClmBindingValues};
use glam::{DVec2, Vec2};

use super::layers::{HairPiece, Rect, Stack};
use super::parts::{PartMesh, row_triangles};
use super::tree::{Binding, Group, Model, Node, Placed};
use super::{meshing, motion_response};
use crate::clm::NodeKind;
use crate::error::Result;
use crate::grid::Rgba8;
use crate::ops::mesh::Triangle;
use crate::ops::pil;

const OFFSET_ERROR: f64 = 0.01;
const HALF_MAX: f64 = 65504.0;

pub fn png(image: &Rgba8) -> Result<Vec<u8>> {
    let clean = |&pixel: &[u8; 4]| if pixel[3] == 0 { [0; 4] } else { pixel };
    pil::encode_small_png(&image.map(clean))
}

fn half(value: f32) -> f32 {
    let value = f64::from(value);
    let exponent = value.abs().log2().floor().max(-14.0);
    let unit = (exponent - 10.0).exp2();
    let rounded = (value / unit).round_ties_even() * unit;
    if rounded.abs() > HALF_MAX {
        return f32::INFINITY.copysign(rounded as f32);
    }
    rounded as f32
}

pub fn bindings(bindings: &mut [ClmBinding]) {
    for binding in bindings {
        let size: usize = binding.key_positions.iter().map(Vec::len).product();
        let ClmBindingValues::Deform(deform) = &mut binding.values else {
            continue;
        };
        if binding.interpolate_mode != InterpolateMode::Linear || deform.cells.len() != size {
            continue;
        }
        let values = deform.cells.iter_mut().map(|cell| &mut cell.value);
        for offset in values.flat_map(|value| value.as_chunks_mut::<2>().0) {
            let short = [half(offset[0]), half(offset[1])];
            let gap = |i: usize| f64::from(short[i]) - f64::from(offset[i]);
            if gap(0).hypot(gap(1)) <= OFFSET_ERROR {
                offset.copy_from_slice(&short);
            }
        }
    }
}

fn keep_triangles<'a>(
    mesh: &mut PartMesh,
    bindings: impl IntoIterator<Item = &'a mut Binding>,
    tris: Vec<Triangle>,
    pins: &[usize],
) {
    let (smaller, kept) = PartMesh::indexed(&mesh.verts, &mesh.uvs, tris, pins);
    for binding in bindings {
        let ClmBindingValues::Deform(cells) = &mut binding.values else {
            continue;
        };
        for cell in &mut cells.cells {
            let offsets = cell.value.as_chunks::<2>().0;
            cell.value = kept.iter().flat_map(|&i| offsets[i]).collect();
        }
    }
    *mesh = smaller;
}

// The depth projection needs full rows and columns. Only after sampling
// can we discard cells outside the hair, where no child can ever bind.
// Front locks can acquire their own spring offsets later in the fit.
pub(super) fn trim_hair(
    group: &Group<'_>,
    placed: &Placed,
    mesh: &mut PartMesh,
    bindings: &mut [Binding],
) {
    let [Node::Part(part)] = &group.children[..] else {
        return;
    };
    if !part.deforms.is_empty()
        || !matches!(
            HairPiece::of(part.layer),
            Some(HairPiece::Back | HairPiece::Ponytail)
        )
        || group.guide_points.is_some()
        || group.mesh_error.is_some()
        || group.cells == Group::TRIANGLE
    {
        return;
    }
    let cols = group.cells.0;
    let rows = placed.verts.len() / (cols + 1) - 1;
    let across = &placed.verts[..=cols];
    let down: Vec<_> = placed
        .verts
        .chunks_exact(cols + 1)
        .map(|row| row[0].y)
        .collect();
    let cell = |p: DVec2| {
        let x = across.partition_point(|v| v.x < p.x);
        let y = down.partition_point(|&v| v < p.y);
        (x.saturating_sub(1), y.saturating_sub(1))
    };
    let mut covered = vec![false; cols * rows];
    // Keep a cell on either side of grid lines so f32 edge ties pick
    // the same triangle in the player.
    let mut cover = |lo: DVec2, hi: DVec2| {
        let (x0, y0) = cell(lo);
        let (x1, y1) = cell(hi);
        for y in y0.saturating_sub(1)..rows.min(y1 + 2) {
            let start = y * cols;
            covered[start + x0.saturating_sub(1)..start + cols.min(x1 + 2)].fill(true);
        }
    };
    let points = &part.mesh.verts;
    for &p in points {
        cover(p, p);
    }
    for t in &part.mesh.tris {
        let [a, b, c] = t.map(|i| points[i]);
        cover(a.min(b).min(c), a.max(b).max(c));
    }
    let tris = mesh
        .tris
        .as_chunks::<2>()
        .0
        .iter()
        .zip(covered)
        .filter(|(_, keep)| *keep)
        .flat_map(|(pair, _)| pair.iter().copied())
        .collect();
    keep_triangles(mesh, bindings, tris, &[]);
}

pub(super) fn simplify_lid(mesh: &mut PartMesh, bindings: &mut [Binding]) {
    let Some(&[0, 1, diagonal]) = mesh.tris.first() else {
        return;
    };
    // In row_mesh the first diagonal ends one column into the second row.
    let stride = diagonal.saturating_sub(1);
    if stride < 3 || !mesh.verts.len().is_multiple_of(stride) {
        return;
    }
    let rows = mesh.verts.len() / stride;
    if rows < 2 || mesh.tris != row_triangles(stride, rows, &(0..stride).collect::<Vec<_>>()) {
        return;
    }
    let poses: Vec<Vec<DVec2>> = bindings
        .iter()
        .filter_map(|binding| binding.values.deform_cells())
        .flatten()
        .map(|cell| {
            cell.value
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&p| Vec2::from(p).as_dvec2())
                .collect()
        })
        .collect();
    let columns = meshing::band_columns(&mesh.verts, stride, &poses);
    if columns.len() == stride {
        return;
    }
    let tris = row_triangles(stride, rows, &columns);
    keep_triangles(mesh, bindings, tris, &[]);
}

// Refill can leave isolated vertices. They still determine the placement
// of the parent grid and can anchor a spring, so prune only after flattening.
pub(super) fn prune_unused_vertices(model: &mut Model, stack: &Stack) {
    let mut anchors = vec![Vec::new(); model.nodes.len()];
    for (_, sensor) in &model.sensors {
        if let Some((part, vertex)) = motion_response::nearest_hair(model, stack, sensor) {
            anchors[part].push(vertex);
        }
    }
    for (index, node) in model.nodes.iter_mut().enumerate() {
        let NodeKind::Part(part) = &mut node.kind else {
            continue;
        };
        let mesh = &mut part.mesh;
        if mesh.tris.is_empty() || model.welds.iter().any(|w| w.parts.contains(&node.name)) {
            continue;
        }
        let mut used = vec![false; mesh.verts.len()];
        for &v in mesh.tris.as_flattened() {
            used[v] = true;
        }
        if used.iter().all(|&v| v) {
            continue;
        }
        let pins = &mut anchors[index];
        // The hair fitter rasterizes in a frame spanning the painted parts.
        if HairPiece::of(&stack.layers[part.albedo]).is_some() {
            let bounds = Rect::of(&mesh.verts);
            for (i, p) in mesh.verts.iter().enumerate() {
                if p.x == bounds.x0 || p.x == bounds.x1 || p.y == bounds.y0 || p.y == bounds.y1 {
                    pins.push(i);
                }
            }
        }
        let bindings = model.bindings.iter_mut().filter(|b| b.node == index);
        let tris = std::mem::take(&mut mesh.tris);
        keep_triangles(mesh, bindings, tris, pins);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use catchlight_core::formats::clm::{ClmCell, ClmCells};
    use catchlight_core::{NodeId, ParamId};

    #[test]
    fn halves_match_ieee() {
        for (value, want) in [
            (0.0, 0.0),
            (0.1, 0.099_975_586),
            (1.000_488_3, 1.0),
            (1.001_464_8, 1.001_953_1),
            (-33.33, -33.343_75),
            (1e-7, 1.192_092_9e-7),
            (2e-8, 0.0),
            (6.1e-5, 6.097_555e-5),
            (65_519.0, 65_504.0),
            (-65_520.0, f32::NEG_INFINITY),
        ] {
            assert_eq!(half(value), want, "{value}");
        }
        assert!(half(-0.0).is_sign_negative());
    }

    #[test]
    fn only_small_rounding_is_taken() {
        let values = vec![0.1, 33.33, 20.005, 0.25];
        let binding = |cells: usize| ClmBinding {
            params: vec![ParamId::new("open").unwrap()],
            key_positions: vec![vec![0.0, 1.0]],
            node: NodeId::new("mouth").unwrap(),
            interpolate_mode: InterpolateMode::Linear,
            values: ClmBindingValues::Deform(ClmCells {
                cells: (0..cells as u32)
                    .map(|x| ClmCell {
                        x,
                        y: 0,
                        value: values.clone(),
                    })
                    .collect(),
            }),
        };
        let mut rows = [binding(2), binding(1)];
        bindings(&mut rows);
        let ClmBindingValues::Deform(deform) = &rows[0].values else {
            unreachable!()
        };
        assert_eq!(deform.cells[1].value, [0.1, 33.33, 20.0, 0.25]);
        assert_eq!(rows[1], binding(1));
    }

    #[test]
    fn hidden_colours_are_dropped() {
        let mut image = Rgba8::new(2, 2, [1, 2, 3, 4]);
        image[(0, 1)] = [9, 9, 9, 0];
        let small = pil::decode_rgba(&png(&image).unwrap()).unwrap();
        image[(0, 1)] = [0; 4];
        assert_eq!(small, image);
    }
}
