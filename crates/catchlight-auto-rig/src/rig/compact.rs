use catchlight_core::InterpolateMode;
use catchlight_core::formats::clm::{ClmBinding, ClmBindingValues};
use glam::{DMat2, DVec2, Vec2, dvec2};

use super::layers::{HairPiece, Layer, Rect, Stack};
use super::parts::{PartMesh, row_triangles};
use super::tree::{Binding, Group, Model, Node, Placed};
use super::{interior, meshing, motion_response};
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

// A texel influences bilinear samples up to one texel from its centre.
// Include some room for quantization of the exported geometry as well.
const MARGIN: f64 = 1.25;

fn lid_bounds(layer: &Layer, uv: &[DVec2], stride: usize, columns: &[usize]) -> Vec<(f64, f64)> {
    let mut bounds = vec![(1., 0.); columns.len()];
    let origin = uv[0] * layer.size();
    let basis = DMat2::from_cols(
        uv[stride - 1] * layer.size() - origin,
        uv[uv.len() - stride] * layer.size() - origin,
    );
    if basis.determinant().abs() < 1e-9 {
        return bounds;
    }
    let aligned = basis.inverse();
    let margin = MARGIN * (aligned.x_axis.abs() + aligned.y_axis.abs());
    let x = |col: usize| col as f64 / (stride - 1) as f64;
    for (row, col, pixel) in layer.image.cells() {
        if pixel[3] == 0 {
            continue;
        }
        let p = aligned * (dvec2(col as f64 + 0.5, row as f64 + 0.5) - origin);
        // Cover both ends of every span touched by the rotated texel.
        let first = columns
            .partition_point(|&i| x(i) < p.x - margin.x)
            .saturating_sub(1);
        let last = columns
            .partition_point(|&i| x(i) <= p.x + margin.x)
            .min(columns.len() - 1);
        for (top, bottom) in &mut bounds[first..=last] {
            *top = top.min(p.y - margin.y);
            *bottom = bottom.max(p.y + margin.y);
        }
    }
    bounds
}

fn band_stride(mesh: &PartMesh) -> Option<usize> {
    let &[0, 1, diagonal] = mesh.tris.first()? else {
        return None;
    };
    // In row_mesh the first diagonal ends one column into the second row.
    let stride = diagonal.saturating_sub(1);
    if stride < 3 || !mesh.verts.len().is_multiple_of(stride) {
        return None;
    }
    let rows = mesh.verts.len() / stride;
    if rows < 2 || mesh.tris != row_triangles(stride, rows, &(0..stride).collect::<Vec<_>>()) {
        return None;
    }
    // Only band_mesh has rectangular outer rails in the aligned frame.
    // Brows already have a fitted outline with the same triangle ordering.
    for rail in [0, (rows - 1) * stride] {
        let start = mesh.uvs[rail];
        let end = mesh.uvs[rail + stride - 1];
        if (1..stride - 1).any(|i| {
            let t = i as f64 / (stride - 1) as f64;
            start.lerp(end, t).distance_squared(mesh.uvs[rail + i]) > 1e-16
        }) {
            return None;
        }
    }
    Some(stride)
}

pub(super) fn simplify_lid(layer: &Layer, mesh: &mut PartMesh, bindings: &mut [Binding]) {
    let Some(stride) = band_stride(mesh) else {
        return;
    };
    let rows = mesh.verts.len() / stride;
    let mut cells: Vec<_> = bindings
        .iter_mut()
        .filter_map(|b| match &mut b.values {
            ClmBindingValues::Deform(d) => Some(&mut d.cells),
            _ => None,
        })
        .flatten()
        .map(|c| c.value.as_chunks_mut::<2>().0)
        .collect();
    // Both cuts can fall on the same original edge, so always interpolate
    // from the unmodified keys.
    let poses: Vec<Vec<DVec2>> = cells
        .iter()
        .map(|d| d.iter().map(|&p| Vec2::from(p).as_dvec2()).collect())
        .collect();
    let columns = meshing::band_columns(&mesh.verts, stride, &poses);
    let mut tris = row_triangles(stride, rows, &columns);
    let bounds = lid_bounds(layer, &mesh.uvs, stride, &columns);
    let mut remap: Vec<_> = (0..mesh.verts.len()).collect();
    for (&col, (top, bottom)) in columns.iter().zip(bounds) {
        let (top, bottom) = (top.max(0.), bottom.min(1.));
        if top >= bottom {
            continue;
        }
        let origin = mesh.verts[col];
        let (uv0, uv1) = (mesh.uvs[col], mesh.uvs[col + (rows - 1) * stride]);
        let down = mesh.verts[col + (rows - 1) * stride] - origin;
        if down.length_squared() < 1e-16 {
            continue;
        }
        let heights: Vec<_> = (0..rows)
            .map(|j| (mesh.verts[col + j * stride] - origin).dot(down) / down.length_squared())
            .collect();
        // A sub-texel sliver against the cut can invert as the lid closes.
        let texel = ((uv1 - uv0) * layer.size())
            .length()
            .recip()
            .min((bottom - top) * 0.5);
        let clip = |y: f64| {
            if y <= top + texel {
                top
            } else if y >= bottom - texel {
                bottom
            } else {
                y
            }
        };
        for (r, &y) in heights.iter().enumerate() {
            let i = col + r * stride;
            let t = clip(y);
            if r > 0 && t == clip(heights[r - 1]) {
                remap[i] = remap[i - stride];
                continue;
            }
            if t == y {
                continue;
            }
            let b = heights.partition_point(|&v| v < t).clamp(1, rows - 1);
            let a = col + (b - 1) * stride;
            let weight = (t - heights[b - 1]) / (heights[b] - heights[b - 1]);
            mesh.verts[i] = origin + down * t;
            mesh.uvs[i] = uv0.lerp(uv1, t);
            for (offsets, pose) in cells.iter_mut().zip(&poses) {
                let d = pose[a].lerp(pose[a + stride], weight);
                offsets[i] = d.as_vec2().to_array();
            }
        }
    }
    for i in tris.as_flattened_mut() {
        *i = remap[*i];
    }
    tris.retain(|&[a, b, c]| a != b && b != c && a != c);
    if !tris.is_empty() {
        keep_triangles(mesh, bindings, tris, &[]);
    }
}

fn painted(layer: &Layer, [a, b, c]: [DVec2; 3]) -> bool {
    let arm = layer.arm_side().is_some();
    let lo = a.y.min(b.y).min(c.y) - MARGIN;
    let hi = a.y.max(b.y).max(c.y) + MARGIN;
    for y in lo as usize..(hi.ceil() as usize).min(layer.image.h()) {
        let v = y as f64 + 0.5;
        let mut left = f64::INFINITY;
        let mut right = f64::NEG_INFINITY;
        // Slice the triangle by the filter footprint of this scanline.
        for (p, q) in [(a, b), (b, c), (c, a)] {
            if p.y.max(q.y) < v - MARGIN || p.y.min(q.y) > v + MARGIN {
                continue;
            }
            let (x0, x1) = if p.y == q.y {
                (p.x, q.x)
            } else {
                let x = |row: f64| p.x + (q.x - p.x) * ((row - p.y) / (q.y - p.y)).clamp(0., 1.);
                (x(v - MARGIN), x(v + MARGIN))
            };
            left = left.min(x0.min(x1));
            right = right.max(x0.max(x1));
        }
        let start = (left - MARGIN) as usize;
        let end = ((right + MARGIN).ceil() as usize).min(layer.image.w());
        if start >= end {
            continue;
        }
        // Split arm copies exchange paint on an identical moving mesh.
        let covered = if arm {
            layer.alpha.row(y)[start..end].iter().any(|&v| v > 0.)
        } else {
            layer.image.row(y)[start..end].iter().any(|p| p[3] != 0)
        };
        if covered {
            return true;
        }
    }
    false
}

// Refill can leave isolated vertices. They still determine the placement
// of the parent grid and can anchor a spring, so prune only after flattening.
pub(super) fn compact_parts(model: &mut Model, stack: &Stack) {
    let mut anchors = vec![Vec::new(); model.nodes.len()];
    for (_, sensor) in &model.sensors {
        if let Some((part, vertex)) = motion_response::nearest_hair(model, stack, sensor) {
            anchors[part].push(vertex);
        }
    }
    for (index, pins) in anchors.iter_mut().enumerate() {
        let node = &model.nodes[index];
        let NodeKind::Part(part) = &node.kind else {
            continue;
        };
        let mesh = &part.mesh;
        if mesh.tris.is_empty() || model.welds.iter().any(|w| w.parts.contains(&node.name)) {
            continue;
        }
        let layer = &stack.layers[part.albedo];
        let hair = HairPiece::of(layer);
        if hair.is_some() {
            // The hair fitter rasterizes in a frame spanning the painted parts.
            let bounds = Rect::of(&mesh.verts);
            for (i, p) in mesh.verts.iter().enumerate() {
                if p.x == bounds.x0 || p.x == bounds.x1 || p.y == bounds.y0 || p.y == bounds.y1 {
                    pins.push(i);
                }
            }
        }
        let texels: Vec<_> = mesh.uvs.iter().map(|&uv| uv * layer.size()).collect();
        let mut tris: Vec<_> = mesh
            .tris
            .iter()
            .copied()
            .filter(|tri| painted(layer, tri.map(|i| texels[i])))
            .collect();
        if tris.is_empty() {
            continue;
        }
        // The short side locks flex near the cheek and are sensitive to
        // even small changes in spring calibration.
        let sheet = matches!(
            hair,
            Some(HairPiece::Front | HairPiece::Back | HairPiece::Fringe | HairPiece::Ponytail)
        );
        if sheet || layer.tag == "neck" {
            interior::thin(model, index, &mesh.verts, &mut tris, pins);
        }
        let NodeKind::Part(part) = &mut model.nodes[index].kind else {
            unreachable!()
        };
        let bindings = model.bindings.iter_mut().filter(|b| b.node == index);
        keep_triangles(&mut part.mesh, bindings, tris, pins);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use catchlight_core::formats::clm::{ClmCell, ClmCells};
    use catchlight_core::{NodeId, ParamId};

    #[test]
    fn the_filter_footprint_keeps_faint_ink_but_not_the_empty_half_of_a_cell() {
        let mut image = Rgba8::new(20, 20, [0; 4]);
        image[(3, 4)] = [20, 10, 0, 1];
        let layer = Layer::new("ink", [0., 0., 20., 20.], image);
        let (a, b, c, d) = (
            DVec2::ZERO,
            DVec2::X * 20.,
            DVec2::splat(20.),
            DVec2::Y * 20.,
        );
        assert!(painted(&layer, [a, b, d]));
        assert!(!painted(&layer, [d, c, b]));
        assert!(painted(&layer, [a, d, dvec2(4., 0.)]));
    }

    #[test]
    fn a_rotated_lash_keeps_its_paint_and_interpolates_the_blink_at_the_cut() {
        use crate::ops::math::linspace;
        use crate::ops::mesh::Locator;
        use crate::rig::frame::Roll;
        use crate::rig::parts::row_mesh;

        let roll = Roll {
            angle: 0.3,
            pivot: DVec2::splat(50.),
        };
        let image = Rgba8::from_fn(100, 100, |y, x| {
            let p = roll.to_aligned(dvec2(x as f64 + 0.5, y as f64 + 0.5));
            let arc = 45. + (p.x - 50.).powi(2) * 0.01;
            let ink = (15.0..85.0).contains(&p.x) && (p.y - arc).abs() < 1.5;
            [0, 0, 0, if ink { 1 } else { 0 }]
        });
        let layer = Layer::new("eyelash-l", [0., 0., 100., 100.], image);
        let xs = linspace(10., 90., 129);
        let ys = [20., 35., 45., 55., 65., 80.].map(|y| vec![y; xs.len()]);
        let mut mesh = row_mesh(&layer, &roll, &xs, &ys);
        let value = mesh
            .verts
            .iter()
            .flat_map(|p| p.as_vec2().to_array())
            .collect();
        let mut keys = [Binding {
            node: 0,
            axes: Vec::new(),
            values: ClmBindingValues::Deform(ClmCells {
                cells: vec![ClmCell { x: 0, y: 0, value }],
            }),
        }];
        simplify_lid(&layer, &mut mesh, &mut keys);
        assert!(mesh.verts.len() < xs.len());
        let offsets = &keys[0].values.deform_cells().unwrap()[0].value;
        assert_eq!(offsets.len(), 2 * mesh.verts.len());
        for (i, &p) in mesh.verts.iter().enumerate() {
            assert!(p.distance(mesh.uvs[i] * layer.size()) < 1e-8);
            assert!(
                p.distance(dvec2(
                    f64::from(offsets[2 * i]),
                    f64::from(offsets[2 * i + 1])
                )) < 1e-5
            );
            assert!((35.0..65.0).contains(&roll.to_aligned(p).y));
        }
        let locator = Locator::new(&mesh.verts, &mesh.tris, 1e-8);
        for p in layer.solid_points(1. / 255.) {
            for x in [-1., 1.] {
                for y in [-1., 1.] {
                    assert!(locator.find(p + dvec2(x, y)).is_some());
                }
            }
        }
    }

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
