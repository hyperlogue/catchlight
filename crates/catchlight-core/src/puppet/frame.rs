//! The evaluated frame, and the one pass over the nodes that evaluates it.

use std::sync::Arc;

use glam::{Mat4, Vec2, Vec4, Vec4Swizzles as _};

use crate::components::{
    Mesh, MeshGroupData, MeshIndices, Node, NodeIdx, NodeKind, checked_affine_inverse,
};
use crate::deform::Deform;
use crate::dense_set::DenseSet;
use crate::meshgroup::{Hold, Lattice, Pins, affine2_from_mat4, groups_over};
use crate::node::NodeTree;
use crate::sorted_map::SortedMap;
use crate::weld::{Seam, Weld, close_seams, seams_of};

use super::ScratchTransform;
use super::bindings::{Bindings, Located};
use super::params::Params;

/// Global transforms indexed by `NodeIdx.0`.
#[derive(Debug, Clone, Default)]
pub struct GlobalTransforms {
    transforms: Vec<Mat4>,
}

impl GlobalTransforms {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            transforms: Vec::new(),
        }
    }

    #[must_use]
    pub fn get(&self, id: NodeIdx) -> Mat4 {
        self.transforms
            .get(id.0 as usize)
            .copied()
            .unwrap_or(Mat4::IDENTITY)
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.transforms.is_empty()
    }
}

/// Where a node is.
#[derive(Debug, Clone, Copy, Default)]
pub struct Place {
    /// In the space that places it: its parent's, or the model's for a node
    /// locked to the root.
    local: Mat4,
    pub model: Mat4,
    /// In the space of the mesh group that reaches it; `None` while it has
    /// none, or the group is scaled away. This is not worked out by way of the
    /// model, so not a bit of it changes while the two move together, and
    /// nothing has to follow the group again.
    group: Option<Mat4>,
    pub changed: Changed,
}

/// What the evaluation under way, or the last one, moved.
#[derive(Debug, Clone, Copy, Default)]
pub struct Changed {
    pub model: bool,
    group: bool,
    /// The offsets of its vertices.
    pub deform: bool,
}

/// The nodes of a puppet as they were last evaluated.
///
/// Every list of nodes is ascending, which puts a node after its ancestors:
/// the tree is numbered in pre-order.
#[derive(Clone)]
pub struct Frame {
    /// Indexed by `NodeIdx.0`, as `groups` and `places` are.
    pub(super) nodes: Vec<Node>,
    pub(super) tree: Arc<NodeTree>,
    /// Solve order is list order.
    pub(super) welds: Arc<Vec<Weld>>,
    pub(super) bindings: Arc<Bindings>,
    /// The nodes in use.
    pub(super) active: Vec<NodeIdx>,
    /// Those of them with a mesh.
    pub(super) meshed: Vec<NodeIdx>,
    /// Sparse: a drag holds one or two entries.
    pub(super) edits: SortedMap<NodeIdx, ScratchTransform>,
    /// The mesh group that reaches each node.
    groups: Arc<Vec<Option<NodeIdx>>>,
    located: Vec<Located>,
    places: Vec<Place>,
    seams: Vec<Seam>,
    /// Something other than a param changed, so nothing that was worked out
    /// before can stay.
    stale: bool,
}

impl Frame {
    /// Holds only a root.
    pub(crate) fn new() -> Self {
        Self {
            nodes: vec![Node::default()],
            tree: Arc::new(NodeTree::new()),
            welds: Arc::default(),
            bindings: Arc::new(Bindings::none(1)),
            active: vec![NodeIdx(0)],
            meshed: Vec::new(),
            edits: SortedMap::new(),
            groups: Arc::new(vec![None]),
            located: Vec::new(),
            places: vec![Place::default()],
            seams: Vec::new(),
            stale: true,
        }
    }

    pub(super) fn get(&self, id: NodeIdx) -> Option<&Node> {
        self.nodes.get(id.0 as usize)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (NodeIdx, &Node)> {
        (0..).map(NodeIdx).zip(&self.nodes)
    }

    pub(super) const fn invalidate(&mut self) {
        self.stale = true;
    }

    pub(super) const fn is_stale(&self) -> bool {
        self.stale
    }

    /// The only supported way to grow the frame, so that the nodes and the
    /// tree stay in step.
    pub(crate) fn insert_child(&mut self, parent: NodeIdx, node: Node) -> NodeIdx {
        // Only a bake grows the frame, and it holds the only reference.
        let tree = Arc::make_mut(&mut self.tree);
        let id = tree.push_child(parent).unwrap_or_else(|err| {
            tracing::warn!("insert_child: {err}; attached to the root instead");
            tree.push_root_child()
        });
        self.nodes.push(node);
        id
    }

    /// Takes every node into use, and pins the meshes under a mesh group to it
    /// at rest. Call it once all nodes are inserted.
    pub(crate) fn settle(&mut self) {
        let count = self.nodes.len();
        self.active = (0..count as u32).map(NodeIdx).collect();
        self.places = vec![Place::default(); count];
        self.groups = Arc::new(groups_over(&self.nodes, &self.tree));
        self.bindings = Arc::new(Bindings::none(count));
        self.retain(|_| true);
        for node in &mut self.nodes {
            if let NodeKind::MeshGroup(group) = &mut node.kind {
                group.lattice = Arc::new(Lattice::new(&group.mesh));
            }
        }
        // Nothing is bound yet, so this finds where every node rests.
        self.evaluate(&Params::default());
        for index in 0..count {
            let hold = self.hold_at_rest(NodeIdx(index as u32));
            if let Some(deform) = self.nodes[index].deform_mut() {
                deform.set_hold(hold);
            }
        }
        self.stale = true;
    }

    fn hold_at_rest(&self, id: NodeIdx) -> Option<Hold> {
        let index = id.0 as usize;
        let lattice = &mesh_group(&self.nodes, self.groups[index]?)?.lattice;
        let to_group = affine2_from_mat4(self.places[index].group?);
        let mesh = self.nodes[index].mesh()?;
        let holds = !lattice.is_empty() && !mesh.vertices.is_empty();
        holds.then(|| Hold::new(Pins::new(lattice, mesh, to_group)))
    }

    /// Goes on with only the nodes that `keep` holds for, which it does for
    /// all above them too.
    pub(super) fn retain(&mut self, keep: impl Fn(NodeIdx) -> bool) {
        self.active.retain(|id| keep(*id));
        self.meshed.clone_from(&self.active);
        self.meshed
            .retain(|id| self.nodes[id.0 as usize].mesh().is_some());
        if !self.welds.iter().all(|w| keep(w.a) && keep(w.b)) {
            Arc::make_mut(&mut self.welds).retain(|w| keep(w.a) && keep(w.b));
        }
        self.seams = seams_of(&self.welds);
        self.stale = true;
    }

    /// Goes on with only `nodes`, which hold all above them too, and of the
    /// mesh of each part among them only the `vertices` listed for that node,
    /// which are ascending.
    pub(super) fn cut_down(&mut self, nodes: &DenseSet, vertices: &[Option<Vec<u32>>]) {
        for (index, vertices) in vertices.iter().enumerate() {
            let (above, node) = self.nodes.split_at_mut(index);
            if !nodes.contains(index as u32) {
                node[0].kind = NodeKind::Group;
            }
            let (NodeKind::Part(part), Some(vertices)) = (&mut node[0].kind, vertices) else {
                continue;
            };
            let pick = |from: &[Vec2]| vertices.iter().map(|v| from[*v as usize]).collect();
            let mesh = Mesh::new(
                pick(&part.mesh.vertices),
                Vec::new(),
                MeshIndices::default(),
                part.mesh.origin,
            );
            let hold = self.groups[index].and_then(|over| {
                let lattice = &mesh_group(above, over)?.lattice;
                let to_group = part.deform.hold()?.pins().to_group();
                Some(Hold::new(Pins::new(lattice, &mesh, to_group)))
            });
            let scratch: Option<Vec<_>> = part.deform.scratch().map(pick);
            part.deform = Deform::new(vertices.len());
            part.deform.set_hold(hold);
            part.deform.set_scratch(scratch.as_deref());
            part.mesh = Arc::new(mesh);
        }
        let of_node = |node: NodeIdx| vertices[node.0 as usize].as_ref();
        let welds = self.welds.iter().filter_map(|weld| {
            let (a, b) = (of_node(weld.a)?, of_node(weld.b)?);
            let mut weld = weld.clone();
            weld.pairs.retain_mut(|pair| {
                let found = (a.binary_search(&pair.a_vert), b.binary_search(&pair.b_vert));
                if let (Ok(a), Ok(b)) = found {
                    (pair.a_vert, pair.b_vert) = (a as u32, b as u32);
                }
                found.0.is_ok() && found.1.is_ok()
            });
            Some(weld)
        });
        self.welds = Arc::new(welds.collect());
        self.retain(|id| nodes.contains(id.0));
    }

    /// Evaluates every node in use after all that it depends on: those above
    /// it, one of which may be the mesh group that moves it.
    ///
    /// Only what an input changed is worked out again.
    pub(super) fn evaluate(&mut self, params: &Params) {
        let _span = tracing::trace_span!("evaluate").entered();
        let fresh = std::mem::take(&mut self.stale);
        self.bindings.locate(params, &mut self.located, fresh);
        for at in 0..self.active.len() {
            let id = self.active[at];
            self.place_node(id, fresh);
            self.deform_mesh(id, fresh);
        }
        close_seams(
            &self.welds,
            &mut self.seams,
            &mut self.nodes,
            &mut self.places,
        );
        for id in &self.meshed {
            if self.places[id.0 as usize].changed.deform
                && let NodeKind::Part(part) = &mut self.nodes[id.0 as usize].kind
            {
                part.deform.settle();
            }
        }
    }

    /// Poses a node and finds where that puts it.
    fn place_node(&mut self, id: NodeIdx, fresh: bool) {
        let index = id.0 as usize;
        let (nodes, node) = self.nodes.split_at_mut(index);
        let (places, place) = self.places.split_at_mut(index);
        let (node, place) = (&mut node[0], &mut place[0]);
        let above = |id: NodeIdx| &places[id.0 as usize];
        place.changed = Changed {
            model: fresh,
            group: fresh,
            deform: false,
        };

        if fresh || self.bindings.properties_moved(id, &self.located) {
            let before = node.transform;
            let edit = self.edits.get(&id);
            self.bindings.pose(id, node, &self.located, edit);
            if fresh || node.transform != before {
                place.local = node.transform.to_matrix();
                (place.changed.model, place.changed.group) = (true, true);
            }
        }

        let parent = self.tree.get_parent(id).filter(|_| !node.lock_to_root);
        if let Some(over) = self.groups[index]
            && let Some(group) = mesh_group(nodes, over)
        {
            place.changed.group |= match parent {
                Some(parent) => parent != over && above(parent).changed.group,
                None => above(over).changed.model,
            };
            // From the space that places the node to the group's.
            let base = || match parent {
                Some(parent) if parent == over => Some(Mat4::IDENTITY),
                Some(parent) => above(parent).group,
                None => checked_affine_inverse(above(over).model),
            };
            if !matches!(node.kind, NodeKind::Group) {
                if place.changed.group {
                    place.group = base().map(|base| base * place.local);
                }
            } else if place.changed.group || above(over).changed.deform {
                let mut local = node.transform.to_matrix();
                let carried = carried(group, base(), local.w_axis.xy());
                local.w_axis += Vec4::new(carried.x, carried.y, 0.0, 0.0);
                place.changed.model |= local != place.local;
                place.local = local;
            }
        }

        let parent = parent.map(above);
        place.changed.model |= parent.is_some_and(|parent| parent.changed.model);
        if place.changed.model {
            place.model = parent.map_or(place.local, |parent| parent.model * place.local);
        }
    }

    /// Moves the vertices of a node's mesh by its own deforms, then on with the
    /// mesh group that reaches it.
    fn deform_mesh(&mut self, id: NodeIdx, fresh: bool) {
        let index = id.0 as usize;
        let (nodes, node) = self.nodes.split_at_mut(index);
        let (places, place) = self.places.split_at_mut(index);
        let (Some(deform), changed) = (node[0].deform_mut(), &mut place[0].changed) else {
            return;
        };
        if fresh || self.bindings.deforms_moved(id, &self.located) {
            changed.deform = deform.sum(&self.bindings.deform_shares(id, &self.located));
        }
        if let Some(over) = self.groups[index]
            && let Some(group) = mesh_group(nodes, over)
        {
            let slid = changed.group && deform.place(place[0].group);
            if changed.deform || slid || places[over.0 as usize].changed.deform {
                changed.deform |= deform.follow(&group.deform, &group.lattice);
            }
        }
    }

    /// Writes where the nodes are once `root` has placed the model: every one
    /// in use, or only those that the last evaluation moved.
    pub(super) fn project(&self, root: Mat4, every: bool, out: &mut GlobalTransforms) {
        out.transforms.resize(self.nodes.len(), Mat4::IDENTITY);
        for id in &self.active {
            let place = &self.places[id.0 as usize];
            if every || place.changed.model {
                out.transforms[id.0 as usize] = root * place.model;
            }
        }
    }

    /// Where a vertex of a node's mesh is in the model.
    pub(super) fn position(&self, id: NodeIdx, vertex: u32) -> Option<Vec2> {
        let (node, vertex) = (self.get(id)?, vertex as usize);
        let mesh = node.mesh()?;
        let at = mesh.vertices.get(vertex)? - mesh.origin + node.deform()?.offsets().get(vertex)?;
        let model = self.places[id.0 as usize].model;
        Some(model.transform_point3(at.extend(0.0)).truncate())
    }
}

fn mesh_group(nodes: &[Node], id: NodeIdx) -> Option<&MeshGroupData> {
    match &nodes.get(id.0 as usize)?.kind {
        NodeKind::MeshGroup(group) => Some(group),
        _ => None,
    }
}

/// How far a mesh group carries a node without vertices that is at `at` in the
/// space that places it, from which `base` leads to the group's.
fn carried(group: &MeshGroupData, base: Option<Mat4>, at: Vec2) -> Vec2 {
    let carried = || {
        let to_group = affine2_from_mat4(base?);
        let at = to_group.transform_point2(at);
        let offset = group.lattice.offset_at(group.deform.offsets(), at)?;
        let shift = to_group.matrix2.inverse() * offset;
        shift.is_finite().then_some(shift)
    };
    if group.translate_children && group.deform.moves() {
        carried().unwrap_or(Vec2::ZERO)
    } else {
        Vec2::ZERO
    }
}

impl Node {
    pub(crate) const fn mesh(&self) -> Option<&Arc<Mesh>> {
        match &self.kind {
            NodeKind::Part(part) => Some(&part.mesh),
            NodeKind::MeshGroup(group) => Some(&group.mesh),
            _ => None,
        }
    }

    pub(crate) const fn deform(&self) -> Option<&Deform> {
        match &self.kind {
            NodeKind::Part(part) => Some(&part.deform),
            NodeKind::MeshGroup(group) => Some(&group.deform),
            _ => None,
        }
    }

    pub(crate) const fn deform_mut(&mut self) -> Option<&mut Deform> {
        match &mut self.kind {
            NodeKind::Part(part) => Some(&mut part.deform),
            NodeKind::MeshGroup(group) => Some(&mut group.deform),
            _ => None,
        }
    }
}

/// A frame built and moved by hand.
#[cfg(test)]
pub mod testing {
    use super::*;
    use crate::components::{PartData, Transform};

    pub fn placed(kind: NodeKind, at: Transform) -> Node {
        Node {
            base_transform: at,
            kind,
            ..Node::default()
        }
    }

    pub fn at(x: f32, y: f32) -> Transform {
        Transform {
            translation: Vec2::new(x, y).extend(0.0),
            ..Transform::default()
        }
    }

    fn mesh(vertices: &[Vec2], indices: Vec<u16>) -> Arc<Mesh> {
        let indices = MeshIndices::U16(indices);
        Arc::new(Mesh::new(vertices.to_vec(), vec![], indices, Vec2::ZERO))
    }

    pub fn part(vertices: &[Vec2]) -> NodeKind {
        NodeKind::Part(Box::new(PartData {
            mesh: mesh(vertices, vec![]),
            deform: Deform::new(vertices.len()),
            ..PartData::default()
        }))
    }

    pub fn group(vertices: &[Vec2], indices: Vec<u16>) -> NodeKind {
        NodeKind::MeshGroup(Box::new(MeshGroupData {
            mesh: mesh(vertices, indices),
            deform: Deform::new(vertices.len()),
            ..MeshGroupData::default()
        }))
    }

    /// Two triangles over `0..side` on both axes, which share the diagonal
    /// from the first corner to the third.
    pub fn square(side: f32) -> NodeKind {
        let corners = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];
        group(&corners.map(|c| c * side), vec![0, 1, 2, 0, 2, 3])
    }

    impl Frame {
        pub(crate) fn add(&mut self, parent: NodeIdx, node: Node) -> NodeIdx {
            self.insert_child(parent, node)
        }

        pub(crate) fn weld(&mut self, welds: Vec<Weld>) {
            self.welds = Arc::new(welds);
        }

        pub(crate) fn node_mut(&mut self, id: NodeIdx) -> &mut Node {
            self.stale = true;
            &mut self.nodes[id.0 as usize]
        }

        /// Moves the vertices of one mesh, as a scratch deform.
        pub(crate) fn push(&mut self, id: NodeIdx, offsets: &[Vec2]) {
            self.node_mut(id)
                .deform_mut()
                .unwrap()
                .set_scratch(Some(offsets));
        }

        pub(crate) fn transform(&mut self, id: NodeIdx, to: Transform) {
            self.node_mut(id).base_transform = to;
        }

        pub(crate) fn run(&mut self) {
            self.evaluate(&Params::default());
        }

        pub(crate) fn deform(&self, id: NodeIdx) -> &Deform {
            self.get(id).unwrap().deform().unwrap()
        }

        pub(crate) fn offsets(&self, id: NodeIdx) -> &[Vec2] {
            self.deform(id).offsets()
        }

        pub(crate) fn at(&self, id: NodeIdx) -> Vec2 {
            self.places[id.0 as usize].model.w_axis.xy()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use crate::components::{CompositeData, Transform};
    use glam::{Affine2, DVec2, Mat2, Vec3};

    const ROOT: NodeIdx = NodeIdx(0);

    /// Pulls the third corner of a [`square`] of side 10.
    const PULL: [Vec2; 4] = [Vec2::ZERO, Vec2::ZERO, Vec2::new(4.0, 0.0), Vec2::ZERO];

    #[track_caller]
    fn assert_near(a: Vec2, b: Vec2) {
        assert!((a - b).length() < 1e-4, "{a} is not {b}");
    }

    #[test]
    fn a_group_moves_what_it_reaches_down_each_branch() {
        let mut frame = Frame::new();
        let composite = |propagate_mesh_group| {
            NodeKind::Composite(Box::new(CompositeData {
                propagate_mesh_group,
                ..CompositeData::default()
            }))
        };
        let mut add = |parent, kind| frame.add(parent, placed(kind, at(1.0, 0.0)));
        let dot = || part(&[Vec2::ZERO]);
        let over = add(ROOT, square(10.0));
        let art = add(over, dot());
        let anchor = add(art, NodeKind::Group);
        let in_anchor = add(anchor, dot());
        let closed = add(over, composite(false));
        let in_closed = add(closed, dot());
        let open = add(over, composite(true));
        let in_open = add(open, dot());
        let response = add(over, NodeKind::MotionResponse);
        let tip = add(response, NodeKind::MotionResponse);
        let on_tip = add(tip, dot());
        let nested = add(over, square(10.0));
        let beside = add(ROOT, dot());
        frame.settle();
        frame.push(over, &[Vec2::Y; 4]);
        frame.run();
        for id in [art, in_open, on_tip, nested] {
            assert_near(frame.offsets(id)[0], Vec2::Y);
        }
        for id in [over, in_anchor, in_closed, beside] {
            let own = if id == over { Vec2::Y } else { Vec2::ZERO };
            assert_near(frame.offsets(id)[0], own);
        }
        assert_near(frame.at(anchor), Vec2::new(3.0, 1.0));
        assert_near(frame.at(open), Vec2::new(2.0, 0.0));
    }

    #[test]
    fn a_mesh_follows_its_group_from_where_its_own_deform_left_it() {
        let mut frame = Frame::new();
        let over = frame.add(ROOT, placed(square(10.0), Transform::default()));
        let art = frame.add(
            over,
            placed(part(&[Vec2::splat(5.0)]), Transform::default()),
        );
        frame.settle();
        frame.push(
            over,
            &[Vec2::ZERO, Vec2::X * 2.0, Vec2::X * 4.0, Vec2::ZERO],
        );
        // At (7, 5) the corners weigh 0.3, 0.2 and 0.5, which moves it by 2.4.
        for (own, shift, expected) in [
            (2.0, 0.0, 4.4),
            (3.0, 0.0, 5.6),
            (3.0, 1.0, 5.8),
            (0.0, 0.0, 2.0),
            (0.0, 1.0, 2.2),
            (0.0, 8.0, 0.0),
        ] {
            frame.transform(art, at(shift, 0.0));
            frame.push(art, &[Vec2::X * own]);
            frame.run();
            assert_near(frame.offsets(art)[0], Vec2::X * expected);
        }
    }

    #[test]
    fn both_meshes_and_nodes_follow_the_fold_between_two_triangles() {
        let points = [
            Vec2::new(0.99, 0.97),
            Vec2::new(1.01, 0.97),
            Vec2::new(0.99, 0.971),
            Vec2::new(0.25, 0.75),
            Vec2::new(0.75, 0.25),
            Vec2::splat(2.5),
        ];
        let mut frame = Frame::new();
        let over = frame.add(ROOT, placed(square(2.0), Transform::default()));
        let art = frame.add(over, placed(part(&points), Transform::default()));
        let anchors = points.map(|p| frame.add(over, placed(NodeKind::Group, at(p.x, p.y))));
        frame.settle();
        frame.push(
            over,
            &[Vec2::ZERO, Vec2::X * 0.7, Vec2::ZERO, Vec2::Y * 0.5],
        );
        frame.run();
        for ((p, anchor), moved) in points.iter().zip(anchors).zip(frame.offsets(art)) {
            let expected = if p.x > 2.0 {
                Vec2::ZERO
            } else if p.x >= p.y {
                Vec2::X * 0.35 * (p.x - p.y)
            } else {
                Vec2::Y * 0.25 * (p.y - p.x)
            };
            assert_near(*moved, expected);
            assert_near(frame.at(anchor) - *p, expected);
        }
    }

    #[test]
    fn a_nested_group_passes_on_what_the_outer_one_does_to_it() {
        let mut frame = Frame::new();
        let outer = frame.add(ROOT, placed(square(20.0), Transform::default()));
        let inner = frame.add(outer, placed(square(10.0), Transform::default()));
        let art = frame.add(
            inner,
            placed(part(&[Vec2::splat(5.0)]), Transform::default()),
        );
        let anchor = frame.add(inner, placed(NodeKind::Group, at(5.0, 5.0)));
        frame.settle();
        frame.push(outer, &[Vec2::X * 4.0; 4]);
        frame.push(inner, &PULL);
        frame.run();
        assert_near(frame.offsets(art)[0], Vec2::X * 6.0);
        assert_near(frame.at(anchor), Vec2::new(11.0, 5.0));

        let mut gone = at(0.0, 0.0);
        gone.scale = Vec2::splat(1e-7);
        frame.transform(outer, gone);
        frame.push(inner, &[Vec2::ZERO; 4]);
        frame.run();
        assert!(frame.at(anchor).is_finite());
        assert!(frame.offsets(art)[0].is_finite());
    }

    #[test]
    fn a_group_that_does_not_translate_children_moves_only_meshes() {
        let mut frame = Frame::new();
        let over = frame.add(ROOT, placed(square(10.0), Transform::default()));
        let art = frame.add(
            over,
            placed(part(&[Vec2::splat(5.0)]), Transform::default()),
        );
        let anchor = frame.add(over, placed(NodeKind::Group, at(5.0, 5.0)));
        frame.settle();
        let NodeKind::MeshGroup(group) = &mut frame.node_mut(over).kind else {
            unreachable!("a mesh group")
        };
        group.translate_children = false;
        frame.push(over, &PULL);
        frame.run();
        assert_near(frame.offsets(art)[0], Vec2::X * 2.0);
        assert_near(frame.at(anchor), Vec2::splat(5.0));
    }

    #[test]
    fn a_carried_node_takes_its_children_along_and_is_put_back() {
        let mut frame = Frame::new();
        let turned = Transform {
            rotation: Vec3::Z * std::f32::consts::FRAC_PI_2,
            scale: Vec2::splat(2.0),
            ..at(30.0, 0.0)
        };
        let over = frame.add(ROOT, placed(square(10.0), turned));
        let anchor = frame.add(over, placed(NodeKind::Group, at(5.0, 5.0)));
        let art = frame.add(anchor, placed(part(&[Vec2::X]), Transform::default()));
        frame.settle();
        frame.run();
        assert_near(frame.at(art), Vec2::new(20.0, 10.0));
        frame.push(over, &PULL);
        frame.run();
        assert_near(frame.at(art), Vec2::new(20.0, 14.0));
        assert_eq!(frame.offsets(art), [Vec2::ZERO], "nothing moves it twice");
        frame.node_mut(over).deform_mut().unwrap().set_scratch(None);
        frame.run();
        assert_near(frame.at(art), Vec2::new(20.0, 10.0));
    }

    #[test]
    fn a_node_locked_to_the_root_is_reached_where_the_model_puts_it() {
        let mut frame = Frame::new();
        let holder = frame.add(ROOT, placed(NodeKind::Group, at(100.0, 0.0)));
        let over = frame.add(holder, placed(square(10.0), Transform::default()));
        let lock = |kind| Node {
            lock_to_root: true,
            ..placed(kind, at(105.0, 5.0))
        };
        let art = frame.add(over, lock(part(&[Vec2::ZERO])));
        let anchor = frame.add(over, lock(NodeKind::Group));
        frame.settle();
        frame.push(over, &PULL);
        frame.run();
        assert_near(frame.offsets(art)[0], Vec2::X * 2.0);
        assert_near(frame.at(anchor), Vec2::new(107.0, 5.0));
        frame.transform(holder, at(0.0, 0.0));
        frame.run();
        assert_near(frame.offsets(art)[0], Vec2::ZERO);
        assert_near(frame.at(anchor), Vec2::new(105.0, 5.0));
    }

    /// Every vertex of a mesh against the formula it stands for, in `f64` and
    /// with every triangle looked at.
    #[test]
    fn following_a_group_is_the_plain_formula() {
        const SIDE: usize = 9;
        let mut seed = 0x5bd1_e995_u32;
        let mut random = |from: f32, to: f32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            from + (to - from) * (seed as f32 / u32::MAX as f32)
        };
        for scale in [0.01, 1.0, 100.0] {
            let corners: Vec<Vec2> = (0..SIDE * SIDE)
                .map(|i| {
                    let cell = Vec2::new((i % SIDE) as f32, (i / SIDE) as f32);
                    (cell + Vec2::new(random(-0.3, 0.3), random(-0.3, 0.3))) * scale
                })
                .collect();
            let indices: Vec<u16> = (0..SIDE * (SIDE - 1))
                .filter(|i| i % SIDE != SIDE - 1)
                .flat_map(|i| [i, i + 1, i + SIDE + 1, i, i + SIDE + 1, i + SIDE])
                .map(|i| i as u16)
                .collect();
            // Odd, so that the last vertices do not fill a group of four.
            let rest: Vec<Vec2> = (0..403)
                .map(|_| Vec2::new(random(-3.0, 9.0), random(-3.0, 9.0)) * scale)
                .collect();
            let mut frame = Frame::new();
            let over = frame.add(
                ROOT,
                placed(group(&corners, indices.clone()), Transform::default()),
            );
            let art = frame.add(over, placed(part(&rest), Transform::default()));
            frame.settle();
            for pose in 0..8 {
                let mut offsets = |count: usize, most: f32| -> Vec<Vec2> {
                    let mut one = || random(-most, most) * scale;
                    (0..count).map(|_| Vec2::new(one(), one())).collect()
                };
                let (moved, own) = (offsets(corners.len(), 0.4), offsets(rest.len(), 0.8));
                frame.push(over, &moved);
                let own = if pose % 2 == 0 {
                    own
                } else {
                    vec![Vec2::ZERO; rest.len()]
                };
                frame.push(art, &own);
                let to_group = Affine2 {
                    matrix2: Mat2::from_angle(pose as f32 * 0.3) * (1.0 + pose as f32 * 0.1),
                    translation: Vec2::new(pose as f32, 1.0) * scale,
                };
                frame.transform(
                    art,
                    Transform {
                        rotation: Vec3::Z * (pose as f32 * 0.3),
                        scale: Vec2::splat(1.0 + pose as f32 * 0.1),
                        ..at(pose as f32 * scale, scale)
                    },
                );
                frame.run();
                let back = to_group.matrix2.inverse();
                let mut followed = 0;
                for (i, offset) in frame.offsets(art).iter().enumerate() {
                    let p = to_group.transform_point2(rest[i] + own[i]).as_dvec2();
                    let (mut push, mut nearest) = (DVec2::ZERO, f64::NEG_INFINITY);
                    for ids in indices.as_chunks::<3>().0 {
                        let [a, b, c] = ids.map(|i| corners[usize::from(i)].as_dvec2());
                        let area = (b - a).perp_dot(c - a);
                        let v = (p - a).perp_dot(c - a) / area;
                        let w = (b - a).perp_dot(p - a) / area;
                        let u = 1.0 - v - w;
                        let within = u.min(v).min(w);
                        if within > nearest {
                            nearest = within;
                            let [a, b, c] = ids.map(|i| moved[usize::from(i)].as_dvec2());
                            push = a * u + b * v + c * w;
                        }
                    }
                    if nearest.abs() < 1e-3 {
                        // On the outer edge either answer will do.
                        continue;
                    }
                    let push = if nearest > 0.0 {
                        push.as_vec2()
                    } else {
                        Vec2::ZERO
                    };
                    followed += usize::from(nearest > 0.0);
                    let expected = own[i] + back * push;
                    assert!(
                        (*offset - expected).length() < 2e-4 * scale,
                        "vertex {i} in pose {pose} at scale {scale}: {offset}, not {expected}"
                    );
                }
                assert!(followed > 50, "only {followed} vertices follow");
            }
        }
    }

    #[test]
    fn a_frame_does_not_depend_on_the_ones_before_where_triangles_overlap() {
        let corners = [
            Vec2::ZERO,
            Vec2::new(10.0, 0.0),
            Vec2::new(0.0, 10.0),
            Vec2::new(3.0, 0.0),
            Vec2::new(13.0, 0.0),
            Vec2::new(3.0, 10.0),
        ];
        let mut frame = Frame::new();
        let over = frame.add(
            ROOT,
            placed(group(&corners, (0..6).collect()), Transform::default()),
        );
        let art = placed(part(&[Vec2::new(6.0, 1.0)]), Transform::default());
        let art = frame.add(over, art);
        frame.settle();
        let (still, up) = (Vec2::ZERO, Vec2::Y);
        frame.push(over, &[still, still, still, up, up, up]);
        let mut posed = |own: Vec2| {
            frame.push(art, &[own]);
            frame.run();
            frame.offsets(art)[0]
        };
        assert_near(posed(Vec2::X * 5.5), Vec2::new(5.5, 1.0));
        assert_near(posed(Vec2::X * 0.1), Vec2::X * 0.1);
    }
}
