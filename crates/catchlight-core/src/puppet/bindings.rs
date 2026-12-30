//! A model's bindings, compiled so that a tick reads each node's in turn.

use std::sync::Arc;

use glam::Vec2;
use smallvec::SmallVec;

use crate::components::{Node, NodeIdx, NodeKind};
use crate::interpolate::{InterpolateMode, Keys, read_cells, read_value};
use crate::model::{BindingTarget, DeformCells, DenseGrid, ModelBinding, ScalarTarget};
use crate::rank::sort_by_rank;

use super::ScratchTransform;
use super::params::Params;

/// One param read against one set of key positions, for every binding that
/// does so in the same mode.
struct Axis {
    slot: u32,
    positions: Box<[f32]>,
    mode: InterpolateMode,
}

/// What a param's value reads of an axis.
#[derive(Debug, Clone, Copy)]
pub(super) struct Located {
    value: f32,
    /// Whether the last evaluation read something else.
    moved: bool,
    keys: Keys,
}

/// How a binding reads its grid.
#[derive(Clone, Copy)]
struct Reading {
    x: u32,
    y: Option<u32>,
    width: u32,
}

impl Reading {
    fn moved(&self, located: &[Located]) -> bool {
        located[self.x as usize].moved || self.y.is_some_and(|y| located[y as usize].moved)
    }

    fn keys<'a>(&self, located: &'a [Located]) -> (usize, &'a Keys, &'a Keys) {
        let y = self.y.map_or(&Keys::FIRST, |y| &located[y as usize].keys);
        (self.width as usize, &located[self.x as usize].keys, y)
    }
}

struct ScalarBinding {
    reading: Reading,
    target: ScalarTarget,
    cells: Arc<[f32]>,
}

struct DeformBinding {
    reading: Reading,
    cells: DeformCells,
}

/// A list of items for every node, one list after another.
struct ByNode<T> {
    items: Vec<T>,
    /// Where each node's list starts, then where the last one ends.
    starts: Vec<u32>,
}

impl<T> ByNode<T> {
    /// Items that share a node keep their order.
    fn new(nodes: usize, mut items: Vec<(NodeIdx, T)>) -> Self {
        sort_by_rank(&mut items, |(node, _)| node.0.into());
        let start = |node| items.partition_point(|(of, _)| of.0 < node) as u32;
        Self {
            starts: (0..=nodes as u32).map(start).collect(),
            items: items.into_iter().map(|(_, item)| item).collect(),
        }
    }

    fn of(&self, node: NodeIdx) -> &[T] {
        let node = node.0 as usize;
        &self.items[self.starts[node] as usize..self.starts[node + 1] as usize]
    }
}

pub struct Bindings {
    axes: Vec<Axis>,
    scalars: ByNode<ScalarBinding>,
    deforms: ByNode<DeformBinding>,
}

/// A binding whose node and params the bake found.
pub(super) struct Bound<'a> {
    pub(super) node: NodeIdx,
    pub(super) x: u32,
    pub(super) y: Option<u32>,
    pub(super) binding: &'a ModelBinding,
    pub(super) grid: &'a DenseGrid,
}

impl Bindings {
    pub(super) fn none(nodes: usize) -> Self {
        Self {
            axes: Vec::new(),
            scalars: ByNode::new(nodes, Vec::new()),
            deforms: ByNode::new(nodes, Vec::new()),
        }
    }

    /// `kept` lists by node the vertices that are wanted where not all are. A
    /// binding whose cells fit neither its target nor its node's mesh is left
    /// out, so that the rest of the frame is drawn.
    pub(super) fn new<'a>(
        nodes: usize,
        bound: impl Iterator<Item = Bound<'a>>,
        kept: &[Option<Vec<u32>>],
    ) -> Self {
        let mut axes = Axes::default();
        let (mut scalars, mut deforms) = (Vec::new(), Vec::new());
        for Bound {
            node,
            x,
            y,
            binding,
            grid,
        } in bound
        {
            let [x_keys, more @ ..] = binding.key_positions() else {
                continue;
            };
            let y_keys = more.first();
            let (width, height) = (x_keys.len(), y_keys.map_or(1, Vec::len));
            if width == 0 || height == 0 {
                continue;
            }
            let mode = binding.interpolate_mode();
            let reading = Reading {
                x: axes.index(x, x_keys, mode),
                y: y.zip(y_keys)
                    .map(|(slot, keys)| axes.index(slot, keys, mode)),
                width: width as u32,
            };
            match (grid, binding.target()) {
                (DenseGrid::Scalar(cells), BindingTarget::Scalar(target))
                    if cells.len() >= width * height =>
                {
                    let scalar = ScalarBinding {
                        reading,
                        target,
                        cells: Arc::clone(cells),
                    };
                    scalars.push((node, scalar));
                }
                (DenseGrid::Deform(cells), BindingTarget::Deform)
                    if cells.len() >= width * height && names_every_vertex(binding, cells) =>
                {
                    let kept = kept.get(node.0 as usize).and_then(Option::as_ref);
                    let cells = kept.map_or_else(|| cells.clone(), |v| cells.of_vertices(v));
                    deforms.push((node, DeformBinding { reading, cells }));
                }
                _ => {}
            }
        }
        Self {
            axes: axes.axes,
            scalars: ByNode::new(nodes, scalars),
            deforms: ByNode::new(nodes, deforms),
        }
    }

    /// Finds where every param now is. With `fresh`, all count as moved.
    pub(super) fn locate(&self, params: &Params, located: &mut Vec<Located>, fresh: bool) {
        let start = Located {
            value: f32::NAN,
            moved: false,
            keys: Keys::FIRST,
        };
        located.resize(self.axes.len(), start);
        for (axis, located) in self.axes.iter().zip(located) {
            let value = params.resolved(axis.slot);
            if !fresh && value == located.value {
                located.moved = false;
                continue;
            }
            let keys = Keys::find(
                &axis.positions,
                params.normalized(axis.slot, value),
                value == 0.0 && params.is_reserved(axis.slot),
                axis.mode,
            );
            *located = Located {
                value,
                moved: fresh || keys != located.keys,
                keys,
            };
        }
    }

    pub(super) fn properties_moved(&self, id: NodeIdx, located: &[Located]) -> bool {
        let mut scalars = self.scalars.of(id).iter();
        scalars.any(|binding| binding.reading.moved(located))
    }

    pub(super) fn deforms_moved(&self, id: NodeIdx, located: &[Located]) -> bool {
        let mut deforms = self.deforms.of(id).iter();
        deforms.any(|binding| binding.reading.moved(located))
    }

    /// Poses a node's properties from its base values. An edit in progress
    /// has the last word.
    pub(super) fn pose(
        &self,
        id: NodeIdx,
        node: &mut Node,
        located: &[Located],
        edit: Option<&ScratchTransform>,
    ) {
        node.transform = node.base_transform;
        node.z_order = node.base_z_order;
        match &mut node.kind {
            NodeKind::Part(p) => {
                (p.opacity, p.tint, p.screen_tint) =
                    (p.base_opacity, p.base_tint, p.base_screen_tint);
            }
            NodeKind::Composite(c) => {
                (c.opacity, c.tint, c.screen_tint) =
                    (c.base_opacity, c.base_tint, c.base_screen_tint);
            }
            _ => {}
        }
        for binding in self.scalars.of(id) {
            let (width, x, y) = binding.reading.keys(located);
            let value = read_value(&binding.cells, width, x, y);
            if value != binding.target.identity() {
                write_property(node, binding.target, value);
            }
        }
        if let Some(edit) = edit {
            edit.write(node);
        }
    }

    /// The cells of offsets that a node's own deform is made of, each with its
    /// share in the sum.
    pub(super) fn deform_shares(
        &self,
        id: NodeIdx,
        located: &[Located],
    ) -> SmallVec<[(f32, &[Vec2]); 32]> {
        let mut shares = SmallVec::new();
        for binding in self.deforms.of(id) {
            let (width, x, y) = binding.reading.keys(located);
            read_cells(width, x, y, |cell, share| {
                if let Some(cell) = binding.cells.moving(cell) {
                    shares.push((share, cell));
                }
            });
        }
        shares
    }

    #[cfg(test)]
    pub(super) const fn len(&self) -> usize {
        self.scalars.items.len() + self.deforms.items.len()
    }

    #[cfg(test)]
    pub(super) const fn axes(&self) -> usize {
        self.axes.len()
    }
}

/// The distinct axes found so far.
#[derive(Default)]
struct Axes {
    axes: Vec<Axis>,
    /// Those of each param.
    of_slot: Vec<Vec<u32>>,
}

impl Axes {
    fn index(&mut self, slot: u32, positions: &[f32], mode: InterpolateMode) -> u32 {
        /// How many of a param's to look through, so that a file with many
        /// loads as fast. One that is missed is only there twice.
        const LAST: usize = 16;
        let at = slot as usize;
        if self.of_slot.len() <= at {
            self.of_slot.resize(at + 1, Vec::new());
        }
        let mut last = self.of_slot[at].iter().rev().take(LAST).copied();
        let known = last.find(|&axis| {
            let axis = &self.axes[axis as usize];
            axis.mode == mode && *axis.positions == *positions
        });
        known.unwrap_or_else(|| {
            let new = self.axes.len() as u32;
            self.of_slot[at].push(new);
            self.axes.push(Axis {
                slot,
                positions: positions.into(),
                mode,
            });
            new
        })
    }
}

/// Cells that all stop short of the mesh are of another mesh.
fn names_every_vertex(binding: &ModelBinding, cells: &DeformCells) -> bool {
    let authored = binding.values().deform_cells().unwrap_or_default();
    authored
        .iter()
        .any(|cell| cell.value.len() / 2 >= cells.vertex_count())
}

fn write_property(node: &mut Node, target: ScalarTarget, value: f32) {
    let transform = &mut node.transform;
    let colour = match &mut node.kind {
        NodeKind::Part(p) => Some((&mut p.opacity, &mut p.tint, &mut p.screen_tint)),
        NodeKind::Composite(c) => Some((&mut c.opacity, &mut c.tint, &mut c.screen_tint)),
        _ => None,
    };
    match (target, colour) {
        (ScalarTarget::Tx, _) => transform.translation.x += value,
        (ScalarTarget::Ty, _) => transform.translation.y += value,
        (ScalarTarget::Tz, _) => transform.translation.z += value,
        (ScalarTarget::Sx, _) => transform.scale.x *= value,
        (ScalarTarget::Sy, _) => transform.scale.y *= value,
        (ScalarTarget::Rx, _) => transform.rotation.x += value,
        (ScalarTarget::Ry, _) => transform.rotation.y += value,
        (ScalarTarget::Rz, _) => transform.rotation.z += value,
        (ScalarTarget::ZOrder, _) => node.z_order += value,
        (ScalarTarget::Opacity, Some((opacity, ..))) => *opacity *= value,
        (ScalarTarget::TintR, Some((_, tint, _))) => tint.x *= value,
        (ScalarTarget::TintG, Some((_, tint, _))) => tint.y *= value,
        (ScalarTarget::TintB, Some((_, tint, _))) => tint.z *= value,
        (ScalarTarget::ScreenTintR, Some((.., screen))) => screen.x += value,
        (ScalarTarget::ScreenTintG, Some((.., screen))) => screen.y += value,
        (ScalarTarget::ScreenTintB, Some((.., screen))) => screen.z += value,
        (_, None) => {}
    }
}
