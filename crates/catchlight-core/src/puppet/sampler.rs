//! The pose as motion responses read it: without what they do to it, and
//! evaluated no further than the points they watch need.

use std::sync::Arc;

use glam::Vec2;

use crate::components::{Node, NodeIdx, NodeKind};
use crate::dense_set::DenseSet;
use crate::model::Model;
use crate::rank::sort_by_rank;
use crate::weld::Weld;

use super::Puppet;
use super::frame::Frame;
use super::params::Params;

/// A vertex of a part that a motion response reads.
#[derive(Debug, Clone)]
pub(super) struct Point {
    pub(super) part: NodeIdx,
    /// `None` while its slot is empty.
    pub(super) vertex: Option<u32>,
    /// In the model's space.
    pub(super) position: Option<Vec2>,
    /// The params that can move it, ascending.
    pub(super) params: Vec<u32>,
}

/// What all points together depend on.
#[derive(Debug, Default)]
pub(super) struct Watched {
    nodes: DenseSet,
    /// By node, the vertices of a part that matter, ascending.
    vertices: Vec<Option<Vec<u32>>>,
}

/// Finds what each point depends on.
pub(super) fn watch(puppet: &Puppet, points: &mut [Point]) -> Watched {
    let mut params_of = vec![Vec::new(); puppet.len()];
    for input in &puppet.plan.inputs {
        if input.moves_geometry() && puppet.is_evaluated(input.node) {
            let slots = input.slots().filter(|s| !puppet.params.is_reserved(*s));
            params_of[input.node.0 as usize].extend(slots);
        }
    }
    let mut watched = DenseSet::default();
    let is_part = |node: &Node| matches!(node.kind, NodeKind::Part(_));
    let parts = puppet.frame.nodes.iter().map(is_part);
    let mut vertices: Vec<_> = parts.map(|part| part.then(Vec::new)).collect();
    for point in points {
        let Some(vertex) = point.vertex else { continue };
        let mut nodes = DenseSet::default();
        for (part, vertex) in pulling(&puppet.frame.welds, point.part, vertex) {
            vertices[part.0 as usize]
                .get_or_insert_default()
                .push(vertex);
            let mut above = Some(part);
            while let Some(node) = above.filter(|node| nodes.insert(node.0)) {
                above = puppet.frame.tree.get_parent(node);
            }
        }
        let params = nodes.iter().flat_map(|node| &params_of[node as usize]);
        point.params = params.copied().collect();
        sort_by_rank(&mut point.params, |slot| (*slot).into());
        point.params.dedup();
        watched.extend(nodes.iter());
    }
    for vertices in vertices.iter_mut().flatten() {
        sort_by_rank(vertices, |vertex| (*vertex).into());
        vertices.dedup();
    }
    Watched {
        nodes: watched,
        vertices,
    }
}

/// A vertex, and all that welds can pull it by.
fn pulling(welds: &[Weld], part: NodeIdx, vertex: u32) -> Vec<(NodeIdx, u32)> {
    let rank = |(part, vertex): &(NodeIdx, u32)| u64::from(part.0) << 32 | u64::from(*vertex);
    let mut vertices = vec![(part, vertex)];
    for weld in welds.iter().rev() {
        let pulls = |vertex| vertices.binary_search_by_key(&rank(&vertex), rank).is_ok();
        // Pairs in a record all read the pose before that record.
        let more: Vec<_> = weld
            .pairs
            .iter()
            .flat_map(|pair| {
                let (a, b) = ((weld.a, pair.a_vert), (weld.b, pair.b_vert));
                [
                    (pulls(a) && pair.weight != 1.).then_some(b),
                    (pulls(b) && pair.weight != 0.).then_some(a),
                ]
            })
            .flatten()
            .collect();
        vertices.extend(more);
        sort_by_rank(&mut vertices, rank);
        vertices.dedup();
    }
    vertices
}

#[derive(Clone)]
pub(super) struct Sampler {
    frame: Frame,
    params: Params,
    /// The params that can move a point.
    slots: Vec<u32>,
    watched: Arc<Watched>,
    evaluated: Option<u64>,
}

impl Sampler {
    pub(super) fn new(
        puppet: &Puppet,
        model: &Model,
        points: &[Point],
        watched: &Arc<Watched>,
    ) -> Self {
        let Watched { nodes, vertices } = &**watched;
        let mut frame = puppet.frame.clone();
        frame.cut_down(nodes, vertices);
        let used = |node: NodeIdx| nodes.contains(node.0);
        let bindings = puppet
            .plan
            .compile(model, frame.nodes.len(), used, vertices);
        frame.bindings = Arc::new(bindings);
        let mut slots: Vec<_> = points.iter().flat_map(|p| &p.params).copied().collect();
        sort_by_rank(&mut slots, |slot| (*slot).into());
        slots.dedup();
        Self {
            frame,
            params: puppet.params.only_posed(),
            slots,
            watched: Arc::clone(watched),
            evaluated: None,
        }
    }

    /// Takes over an edit in progress to a node's vertices.
    pub(super) fn set_scratch_deform(&mut self, id: NodeIdx, offsets: Option<&[Vec2]>) {
        let node = self.frame.nodes.get_mut(id.0 as usize);
        let Some(deform) = node.and_then(Node::deform_mut) else {
            return;
        };
        match (offsets, &self.watched.vertices[id.0 as usize]) {
            (Some(offsets), Some(vertices)) => {
                let offset = |v: &u32| offsets.get(*v as usize).copied().unwrap_or_default();
                let offsets: Vec<_> = vertices.iter().map(offset).collect();
                deform.set_scratch(Some(&offsets));
            }
            _ => deform.set_scratch(offsets),
        }
        self.frame.invalidate();
    }

    /// Finds where the points are now.
    pub(super) fn sample(&mut self, puppet: &Puppet, points: &mut [Point]) {
        self.params.copy_posed(&puppet.params, &self.slots);
        if self.frame.edits != puppet.frame.edits {
            self.frame.edits.clone_from(&puppet.frame.edits);
            self.frame.invalidate();
        }
        let evaluated = Some(self.params.generation());
        if self.evaluated == evaluated && !self.frame.is_stale() {
            return;
        }
        self.evaluated = evaluated;
        self.frame.evaluate(&self.params);
        for point in points {
            point.position = point.vertex.and_then(|vertex| {
                let vertices = self.watched.vertices[point.part.0 as usize].as_ref()?;
                let kept = vertices.binary_search(&vertex).ok()?;
                self.frame.position(point.part, kept as u32)
            });
        }
    }
}
