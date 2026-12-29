//! Mesh groups: a mesh whose deform moves the geometry beneath it.
//!
//! Each vertex beneath a group follows the triangle of the group's mesh that
//! it is in once its own deforms have moved it.

mod lattice;

use std::sync::Arc;

use glam::{Affine2, Mat2, Mat4, Vec2, swizzles::Vec4Swizzles};

use crate::components::{Mesh, Node, NodeIdx, NodeKind};
use crate::node::NodeTree;
use crate::points::{LANES, Points};

pub use lattice::Lattice;
use lattice::Weights;

/// A group's hold on each vertex of one mesh beneath it, found at rest.
#[derive(Debug)]
pub struct Pins {
    /// The vertices in their own node's space, four at a time. The last ones
    /// repeat to fill the last four.
    rest: Vec<Points>,
    triangles: Vec<[u32; LANES]>,
    /// All zero for a vertex outside the group.
    weights: Vec<Weights>,
    to_group: Affine2,
}

impl Pins {
    pub fn new(lattice: &Lattice, mesh: &Mesh, to_group: Affine2) -> Self {
        let count = mesh.vertices.len().div_ceil(LANES);
        let mut pins = Self {
            rest: Vec::with_capacity(count),
            triangles: Vec::with_capacity(count),
            weights: Vec::with_capacity(count),
            to_group,
        };
        // A vertex most often is next to the one before it.
        let mut ids = [0; LANES];
        for four in mesh.vertices.chunks(LANES) {
            let four = std::array::from_fn(|k| four[k.min(four.len() - 1)] - mesh.origin);
            let at = four.map(|p| to_group.transform_point2(p));
            let at = Points::load(&at);
            let held = Lattice::held(lattice.weights(&ids, at));
            let weights = lattice.search(&mut ids, at, held);
            pins.rest.push(Points::load(&four));
            pins.triangles.push(ids);
            pins.weights.push(weights);
        }
        pins
    }

    pub const fn to_group(&self) -> Affine2 {
        self.to_group
    }
}

/// How one mesh follows the group over it.
#[derive(Debug, Clone)]
pub struct Hold {
    pins: Arc<Pins>,
    /// From the mesh's space into the group's, and displacements back; `None`
    /// while either node is scaled away.
    place: Option<(Affine2, Mat2)>,
    /// The triangle each vertex was last in, where the next frame looks first.
    triangles: Vec<[u32; LANES]>,
}

impl Hold {
    pub fn new(pins: Pins) -> Self {
        Self {
            pins: Arc::new(pins),
            place: None,
            triangles: Vec::new(),
        }
    }

    pub fn pins(&self) -> &Pins {
        &self.pins
    }

    /// Takes where the mesh now is in its group's space. Whether it moved.
    pub fn place(&mut self, to_group: Option<Mat4>) -> bool {
        let place = to_group.map(affine2_from_mat4).and_then(|to_group| {
            let determinant = to_group.matrix2.determinant();
            let sound = determinant.is_finite() && determinant.abs() >= 1e-12;
            sound.then(|| (to_group, to_group.matrix2.inverse()))
        });
        let moved = place != self.place;
        self.place = place;
        moved
    }

    pub const fn is_placed(&self) -> bool {
        self.place.is_some()
    }

    /// Writes the mesh's offsets once the group, whose corners go by
    /// `corners`, has moved it on from its `own` offsets. `still` says that
    /// those are all zero.
    pub fn follow(
        &mut self,
        lattice: &Lattice,
        corners: &[Vec2],
        own: &[Vec2],
        still: bool,
        out: &mut [Vec2],
    ) {
        let Some((to_group, from_group)) = self.place else {
            return;
        };
        let pins = &*self.pins;
        let out = out.as_chunks_mut::<LANES>().0;
        if still && to_group == pins.to_group {
            for ((ids, weights), out) in pins.triangles.iter().zip(&pins.weights).zip(out) {
                let moved = lattice.offsets(corners, ids, *weights);
                *out = moved.turned(&from_group).store();
            }
            return;
        }
        // Where triangles overlap, a vertex would otherwise stay in the one it
        // came from, and the frame would depend on the frames before it.
        if self.triangles.is_empty() || lattice.overlaps() {
            self.triangles.clone_from(&pins.triangles);
        }
        let own = own.as_chunks::<LANES>().0;
        let vertices = pins.rest.iter().zip(own).zip(&mut self.triangles);
        for (((rest, own), ids), out) in vertices.zip(out) {
            let own = Points::load(own);
            let at = (*rest + own).placed(&to_group);
            let mut weights = lattice.weights(ids, at);
            let held = Lattice::held(weights);
            if held != 0b1111 {
                weights = lattice.search(ids, at, held);
            }
            let moved = lattice.offsets(corners, ids, weights);
            *out = (own + moved.turned(&from_group)).store();
        }
    }
}

/// Not `Mat3::from_mat4` + `Affine2::from_mat3`: that round-trip reads the
/// translation from the Z column and drops it.
pub fn affine2_from_mat4(m: Mat4) -> Affine2 {
    Affine2::from_cols(m.x_axis.xy(), m.y_axis.xy(), m.w_axis.xy())
}

/// The mesh group that reaches each node, and so moves it: a mesh by its
/// vertices, a plain group as a whole. The reach goes on through parts, motion
/// responses and composites that let it, and ends at the next mesh group and at
/// any plain group.
pub fn groups_over(nodes: &[Node], tree: &NodeTree) -> Vec<Option<NodeIdx>> {
    let mut over = Vec::with_capacity(nodes.len());
    // What reaches the children of each node.
    let mut beneath: Vec<Option<NodeIdx>> = Vec::with_capacity(nodes.len());
    for (index, node) in nodes.iter().enumerate() {
        let index = NodeIdx(index as u32);
        let parent = tree.get_parent(index);
        let reaching = parent.and_then(|parent| beneath[parent.0 as usize]);
        beneath.push(match &node.kind {
            NodeKind::MeshGroup(_) => Some(index),
            NodeKind::Part(_) | NodeKind::MotionResponse => reaching,
            NodeKind::Composite(composite) => reaching.filter(|_| composite.propagate_mesh_group),
            NodeKind::Group => None,
        });
        over.push(reaching);
    }
    over
}
