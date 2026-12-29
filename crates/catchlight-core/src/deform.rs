//! The offsets of a mesh's vertices in the evaluated frame.

use std::sync::atomic::{AtomicU64, Ordering};

use glam::{Mat4, Vec2, Vec4};

use crate::meshgroup::{Hold, Lattice};
use crate::points::LANES;

// Process-global, so that a clone, whose count goes on from the original's,
// can never reuse a generation the renderer already uploaded. 0 is never given.
static GENERATION: AtomicU64 = AtomicU64::new(1);

/// How far each vertex of one mesh is moved: the sum of what bindings, scratch,
/// the mesh group over it and its welds add.
#[derive(Clone, Default)]
pub struct Deform {
    vertices: usize,
    /// Filled up to a whole number of four vertices, as `own` is.
    offsets: Vec<Vec2>,
    /// What bindings and scratch add, which is where a mesh group moves the
    /// vertices on from. A mesh under no group has it in `offsets` instead.
    own: Vec<Vec2>,
    own_moves: bool,
    moves: bool,
    welded: bool,
    scratch: Option<Vec<Vec2>>,
    hold: Option<Hold>,
    span: (Vec2, Vec2),
    generation: u64,
}

impl std::fmt::Debug for Deform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deform")
            .field("vertices", &self.vertices)
            .field("moves", &self.moves)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl Deform {
    #[must_use]
    pub fn new(vertices: usize) -> Self {
        Self {
            vertices,
            offsets: vec![Vec2::ZERO; vertices.next_multiple_of(LANES)],
            ..Self::default()
        }
    }

    /// One per vertex.
    #[must_use]
    pub fn offsets(&self) -> &[Vec2] {
        &self.offsets[..self.vertices]
    }

    /// Whether anything acts on the mesh. If not, every offset is zero.
    #[must_use]
    pub const fn moves(&self) -> bool {
        self.moves || self.welded
    }

    /// The least and the greatest offset per axis: a box no vertex of a part
    /// is moved out of. A mesh group is never drawn, and has none.
    #[must_use]
    pub const fn span(&self) -> (Vec2, Vec2) {
        self.span
    }

    /// Differs whenever the offsets of a part do, across all puppets; zero
    /// until they first change.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn set_hold(&mut self, hold: Option<Hold>) {
        self.hold = hold;
    }

    pub(crate) const fn hold(&self) -> Option<&Hold> {
        self.hold.as_ref()
    }

    /// Takes where the mesh is in the space of the group that holds it. Whether
    /// it is somewhere else there than before.
    pub(crate) fn place(&mut self, to_group: Option<Mat4>) -> bool {
        self.hold.as_mut().is_some_and(|hold| hold.place(to_group))
    }

    pub(crate) fn scratch(&self) -> Option<&[Vec2]> {
        self.scratch.as_deref()
    }

    /// Takes an edit in progress. Vertices it does not name do not move.
    pub(crate) fn set_scratch(&mut self, offsets: Option<&[Vec2]>) {
        self.scratch = offsets.map(|offsets| {
            let named = offsets.len().min(self.vertices);
            let mut scratch = vec![Vec2::ZERO; self.offsets.len()];
            scratch[..named].copy_from_slice(&offsets[..named]);
            scratch
        });
    }

    /// Sums what bindings add, each cell by its share, and scratch. Whether
    /// that is another sum than before.
    pub(crate) fn sum(&mut self, cells: &[(f32, &[Vec2])]) -> bool {
        let moves = !cells.is_empty() || self.scratch.is_some();
        if !moves && !self.own_moves {
            return false;
        }
        let sum = if self.hold.is_some() {
            self.own.resize(self.offsets.len(), Vec2::ZERO);
            &mut self.own
        } else {
            self.moves = moves;
            &mut self.offsets
        };
        sum.fill(Vec2::ZERO);
        add_cells(sum, cells);
        if let Some(scratch) = &self.scratch {
            add_cells(sum, &[(1.0, scratch)]);
        }
        self.own_moves = moves;
        true
    }

    /// Moves the vertices on with the mesh group over them. Whether the
    /// offsets may differ from before.
    pub(crate) fn follow(&mut self, group: &Self, lattice: &Lattice) -> bool {
        let Some(hold) = &mut self.hold else {
            return false;
        };
        let moved = self.moves;
        let follows = group.moves && hold.is_placed();
        self.moves = self.own_moves || follows;
        if follows {
            self.own.resize(self.offsets.len(), Vec2::ZERO);
            let still = !self.own_moves;
            hold.follow(lattice, &group.offsets, &self.own, still, &mut self.offsets);
        } else if self.own_moves {
            self.offsets.copy_from_slice(&self.own);
        } else if moved {
            self.offsets.fill(Vec2::ZERO);
        }
        moved || self.moves
    }

    /// Lets go of what welds hold: the vertices they pulled have been put back.
    pub(crate) const fn unweld(&mut self) {
        self.welded = false;
    }

    /// Welds pull single vertices, after everything else has moved them.
    pub(crate) fn pull(&mut self, vertex: u32, by: Vec2) {
        if by != Vec2::ZERO
            && let Some(offset) = self.offsets[..self.vertices].get_mut(vertex as usize)
        {
            *offset += by;
            self.welded = true;
        }
    }

    pub(crate) fn offset_mut(&mut self, vertex: u32) -> Option<&mut Vec2> {
        self.offsets[..self.vertices].get_mut(vertex as usize)
    }

    /// Ends a frame that changed the offsets.
    pub(crate) fn settle(&mut self) {
        self.span = span_of(self.offsets());
        self.generation = GENERATION.fetch_add(1, Ordering::Relaxed);
    }
}

/// Adds to `sum` each cell times its share. All are as long as `sum`, which is
/// a whole number of four vertices.
pub(crate) fn add_cells(sum: &mut [Vec2], cells: &[(f32, &[Vec2])]) {
    let (fours, rest) = cells.as_chunks::<4>();
    for four in fours {
        add_together(sum, *four);
    }
    match *rest {
        [] => {}
        [a] => add_together(sum, [a]),
        [a, b] => add_together(sum, [a, b]),
        [a, b, c, ..] => add_together(sum, [a, b, c]),
    }
}

/// Several at once, so `sum` is read and written once for all of them.
#[inline(always)]
fn add_together<const N: usize>(sum: &mut [Vec2], cells: [(f32, &[Vec2]); N]) {
    let sum: &mut [[f32; 4]] = bytemuck::cast_slice_mut(sum);
    let count = sum.len();
    let cells = cells.map(|(share, cell)| {
        let cell: &[[f32; 4]] = bytemuck::cast_slice(cell);
        (Vec4::splat(share), &cell[..count])
    });
    for (i, sum) in sum.iter_mut().enumerate() {
        let mut total = Vec4::from_array(*sum);
        for (share, cell) in &cells {
            total += *share * Vec4::from_array(cell[i]);
        }
        *sum = total.to_array();
    }
}

fn span_of(offsets: &[Vec2]) -> (Vec2, Vec2) {
    // Not `Vec2::min`: a comparison is cheaper than a minimum that orders NaN,
    // and this runs over every vertex of every part that moved. No comparison
    // admits a NaN, so one is left out of the box.
    fn widen<const N: usize>(least: &mut [f32; N], most: &mut [f32; N], at: &[f32; N]) {
        for k in 0..N {
            least[k] = if at[k] < least[k] { at[k] } else { least[k] };
            most[k] = if at[k] > most[k] { at[k] } else { most[k] };
        }
    }
    let (mut least, mut most) = ([f32::INFINITY; 4], [f32::NEG_INFINITY; 4]);
    let (pairs, last) = offsets.as_chunks::<2>();
    for pair in pairs {
        widen(&mut least, &mut most, bytemuck::cast_ref(pair));
    }
    if let [last] = last {
        widen(&mut least, &mut most, bytemuck::cast_ref(&[*last; 2]));
    }
    let axis = |k: usize| {
        let (least, most) = (least[k].min(least[k + 2]), most[k].max(most[k + 2]));
        // An axis no offset gave a number for.
        if least > most {
            (0.0, 0.0)
        } else {
            (least, most)
        }
    };
    let (x, y) = (axis(0), axis(1));
    (Vec2::new(x.0, y.0), Vec2::new(x.1, y.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deform(offsets: &[Vec2]) -> Deform {
        let mut deform = Deform::new(offsets.len());
        deform.set_scratch(Some(offsets));
        assert!(deform.sum(&[]));
        deform.settle();
        deform
    }

    #[test]
    fn a_sum_takes_each_cell_by_its_share() {
        for count in 1..=9 {
            let cells: Vec<Vec<Vec2>> = (0..count)
                .map(|c| (0..8).map(|v| Vec2::new(v as f32, c as f32)).collect())
                .collect();
            let shared: Vec<_> = cells
                .iter()
                .enumerate()
                .map(|(c, cell)| (c as f32 * 0.5, cell.as_slice()))
                .collect();
            let mut deform = Deform::new(7);
            assert!(deform.sum(&shared));
            for (v, offset) in deform.offsets().iter().enumerate() {
                let expected = (0..count).fold(Vec2::ZERO, |sum, c| {
                    sum + Vec2::new(v as f32, c as f32) * (c as f32 * 0.5)
                });
                assert!((*offset - expected).length() < 1e-4, "{count} cells");
            }
        }
    }

    #[test]
    fn scratch_adds_to_bindings_and_leaves_with_its_writer() {
        let cell = [Vec2::X; 4];
        let mut deform = Deform::new(3);
        deform.set_scratch(Some(&[Vec2::Y]));
        assert!(deform.sum(&[(2.0, &cell)]));
        let (moved, still) = (Vec2::new(2.0, 1.0), Vec2::new(2.0, 0.0));
        assert_eq!(deform.offsets(), &[moved, still, still]);
        deform.set_scratch(None);
        assert!(deform.sum(&[]), "the sum changed back");
        assert_eq!(deform.offsets(), &[Vec2::ZERO; 3]);
        assert!(!deform.moves());
        assert!(!deform.sum(&[]), "nothing acted before or after");
    }

    #[test]
    fn the_span_boxes_the_offsets() {
        assert_eq!(Deform::new(3).span(), (Vec2::ZERO, Vec2::ZERO));
        let deform = deform(&[
            Vec2::new(1.0, -4.0),
            Vec2::new(-2.0, 3.0),
            Vec2::new(0.5, 1.0),
        ]);
        assert_eq!(deform.span(), (Vec2::new(-2.0, -4.0), Vec2::new(1.0, 3.0)));
        let one = self::deform(&[Vec2::new(5.0, 6.0)]);
        assert_eq!(one.span(), (Vec2::new(5.0, 6.0), Vec2::new(5.0, 6.0)));
    }

    #[test]
    fn the_span_leaves_out_offsets_that_are_not_numbers() {
        let some = deform(&[
            Vec2::new(f32::NAN, 2.0),
            Vec2::new(-1.0, f32::NAN),
            Vec2::new(3.0, -5.0),
        ]);
        assert_eq!(some.span(), (Vec2::new(-1.0, -5.0), Vec2::new(3.0, 2.0)));
        assert_eq!(deform(&[Vec2::NAN; 3]).span(), (Vec2::ZERO, Vec2::ZERO));
    }

    #[test]
    fn a_clone_does_not_reuse_a_prior_generation() {
        let original = deform(&[Vec2::X]);
        let mut cloned = original.clone();
        assert_eq!(cloned.generation(), original.generation());
        cloned.settle();
        assert_ne!(cloned.generation(), original.generation());
    }
}
