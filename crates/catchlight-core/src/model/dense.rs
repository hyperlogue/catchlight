//! A binding's grid with a value in every cell, as a puppet reads it.

use std::sync::Arc;

use glam::Vec2;

use crate::points::LANES;

/// Row-major. A clone shares the cells.
#[derive(Debug, Clone, PartialEq)]
pub enum DenseGrid {
    Scalar(Arc<[f32]>),
    Deform(DeformCells),
}

/// The cells of a deform binding: in each, an offset for every vertex. A clone
/// shares them.
#[derive(Clone, PartialEq)]
pub struct DeformCells {
    vertices: usize,
    cells: usize,
    /// Zeros fill each cell up to a whole number of [`LANES`].
    offsets: Arc<[Vec2]>,
    /// A bit for each cell that moves no vertex. Only the first cells have one.
    still: u128,
}

impl std::fmt::Debug for DeformCells {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeformCells")
            .field("vertices", &self.vertices)
            .field("cells", &self.cells)
            .finish_non_exhaustive()
    }
}

impl DeformCells {
    /// From flat `[dx, dy, …]` cells. A vertex that a cell is too short to
    /// name does not move in it.
    pub(crate) fn new<C: AsRef<[f32]>>(
        vertices: usize,
        cells: impl ExactSizeIterator<Item = C>,
    ) -> Self {
        Self::collect(vertices, cells, |cell, into| {
            let into: &mut [f32] = bytemuck::cast_slice_mut(into);
            let cell = cell.as_ref();
            let whole = into.len().min(cell.len() & !1);
            into[..whole].copy_from_slice(&cell[..whole]);
        })
    }

    /// The same cells for some of the vertices.
    pub(crate) fn of_vertices(&self, kept: &[u32]) -> Self {
        Self::collect(kept.len(), self.iter(), |cell, into| {
            for (into, vertex) in into.iter_mut().zip(kept) {
                *into = cell.get(*vertex as usize).copied().unwrap_or_default();
            }
        })
    }

    /// `fill` writes a cell over zeros.
    fn collect<C>(
        vertices: usize,
        cells: impl ExactSizeIterator<Item = C>,
        fill: impl Fn(C, &mut [Vec2]),
    ) -> Self {
        let (count, stride) = (cells.len(), vertices.next_multiple_of(LANES));
        let mut offsets: Arc<[Vec2]> = std::iter::repeat_n(Vec2::ZERO, count * stride).collect();
        let mut still = 0;
        // The only reference yet, so this copies nothing.
        let into = Arc::make_mut(&mut offsets).chunks_mut(stride.max(1));
        for (index, (cell, into)) in cells.zip(into).enumerate() {
            let into = &mut into[..vertices];
            fill(cell, into);
            if into.iter().all(|offset| *offset == Vec2::ZERO) {
                still |= 1u128.checked_shl(index as u32).unwrap_or(0);
            }
        }
        Self {
            vertices,
            cells: count,
            offsets,
            still,
        }
    }

    /// Offsets in each cell.
    #[must_use]
    pub const fn vertex_count(&self) -> usize {
        self.vertices
    }

    /// Cells in the grid.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.cells
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.cells == 0
    }

    #[must_use]
    pub fn cell(&self, index: usize) -> Option<&[Vec2]> {
        (index < self.len()).then(|| &self.padded(index)[..self.vertices])
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &[Vec2]> {
        (0..self.len()).map(|index| &self.padded(index)[..self.vertices])
    }

    /// The cell with the zeros that fill it up; `None` when it is known to move
    /// nothing.
    #[inline]
    pub(crate) fn moving(&self, index: usize) -> Option<&[Vec2]> {
        let still = self.still.checked_shr(index as u32).unwrap_or(0) & 1 != 0;
        (!still).then(|| self.padded(index))
    }

    fn padded(&self, index: usize) -> &[Vec2] {
        let stride = self.vertices.next_multiple_of(LANES);
        &self.offsets[index * stride..][..stride]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_read_back_without_what_fills_them_up() {
        let cells = [vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0], vec![0.0; 6], vec![7.0]];
        let grid = DeformCells::new(3, cells.iter());
        assert_eq!((grid.len(), grid.vertex_count()), (3, 3));
        let first = [
            Vec2::new(1.0, 2.0),
            Vec2::new(3.0, 4.0),
            Vec2::new(5.0, 6.0),
        ];
        assert_eq!(grid.cell(0), Some(&first[..]));
        assert_eq!(grid.cell(2), Some(&[Vec2::ZERO; 3][..]));
        assert_eq!(grid.cell(3), None);
        assert_eq!(grid.moving(0).map(<[Vec2]>::len), Some(4));
        assert_eq!(grid.moving(1), None);
        let last = grid.of_vertices(&[2]);
        assert_eq!(last.cell(0), Some(&first[2..]));
        assert_eq!(last.moving(1), None);
    }

    #[test]
    fn a_grid_of_many_cells_is_read_to_its_end() {
        let cells = (0..200).map(|i| [if i % 2 == 0 { 0.0 } else { i as f32 }; 2]);
        let grid = DeformCells::new(1, cells);
        for i in 0..200 {
            let moved = grid.moving(i).map_or(0.0, |cell| cell[0].x);
            assert_eq!(moved, if i % 2 == 0 { 0.0 } else { i as f32 });
        }
        assert!(grid.moving(0).is_none() && grid.moving(126).is_none());
    }
}
