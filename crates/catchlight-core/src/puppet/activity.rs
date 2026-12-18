//! Compile reachability at activation time. All lists use the model's dense slots.
use super::{HashSet, Model, NodeId, NodeIdx, NodeKind, Puppet};
use crate::{ModelNodeKind, ResponseSource};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Default)]
pub(super) struct Activity {
    pub overrides: BTreeMap<NodeId, bool>,
    visible: Vec<bool>,
    evaluated: Vec<bool>,
    draw: Vec<NodeIdx>,
    resources: Arc<[NodeIdx]>,
    pub slots: Vec<u32>,
    pub responses: HashSet<NodeIdx>,
}

impl Puppet {
    /// Replace this instance's overrides. Tick before querying the new pose.
    pub fn set_enabled_overrides(&mut self, model: &Model, overrides: BTreeMap<NodeId, bool>) {
        assert_eq!(self.model_identity(), model.identity());
        if self.activity.overrides == overrides {
            self.sync(model);
            return;
        }
        self.activity.overrides = overrides;
        self.rebake(model);
    }

    #[must_use]
    pub fn is_visible(&self, index: NodeIdx) -> bool {
        self.activity
            .visible
            .get(index.0 as usize)
            .copied()
            .unwrap_or(false)
    }

    #[must_use]
    pub fn is_evaluated(&self, index: NodeIdx) -> bool {
        self.activity
            .evaluated
            .get(index.0 as usize)
            .copied()
            .unwrap_or(false)
    }

    /// Parent-first traversal, excluding dependencies used solely for evaluation or masking.
    #[must_use]
    pub fn visible_nodes(&self) -> &[NodeIdx] {
        &self.activity.draw
    }

    /// Colour and stencil geometry required by this instance. Stable until rebake.
    #[must_use]
    pub const fn render_nodes(&self) -> &Arc<[NodeIdx]> {
        &self.activity.resources
    }

    pub(super) fn activate(&mut self, model: &Model) {
        let arena = &mut self.arena;
        let state = &mut self.activity;
        for (id, enabled) in &state.overrides {
            if let Some(idx) = self.node_of_id.get(id) {
                arena.nodes[idx.0 as usize].enabled = *enabled;
            }
        }
        state.draw.clear();
        state.visible.clear();
        state.responses.clear();
        let mut required = HashSet::new();
        let mut gpu = HashSet::new();
        let mut drivers = Vec::new();
        for (idx, node) in arena.iter() {
            let visible = node.enabled
                && arena
                    .tree
                    .get_parent(idx)
                    .is_none_or(|p| state.visible[p.0 as usize]);
            state.visible.push(visible);
            if matches!(node.kind, NodeKind::MotionResponse)
                && let Some(authored) = model.node(&self.id_of_node[idx.0 as usize])
                && let ModelNodeKind::MotionResponse(config) = &authored.kind
            {
                let output = config
                    .output_param
                    .as_ref()
                    .and_then(|id| self.slot_of_param.get(id));
                drivers.push((idx, config, output));
            }
            if !visible {
                continue;
            }
            state.draw.push(idx);
            required.insert(idx);
            let masks = match &node.kind {
                NodeKind::Part(p) => {
                    gpu.insert(idx);
                    &p.masks
                }
                NodeKind::Composite(c) => &c.masks,
                _ => continue,
            };
            for mask in masks {
                required.insert(mask.source);
                if matches!(
                    arena.nodes[mask.source.0 as usize].kind,
                    NodeKind::Composite(_)
                ) {
                    for child in arena.tree.descendants(mask.source) {
                        if matches!(arena.nodes[child.0 as usize].kind, NodeKind::Part(_)) {
                            gpu.insert(child);
                            required.insert(child);
                        }
                    }
                } else {
                    gpu.insert(mask.source);
                }
            }
        }
        let bound: HashSet<_> = self
            .bindings
            .iter()
            .flat_map(|b| std::iter::once(b.x).chain(b.y))
            .collect();
        let mut slots = HashSet::new();
        loop {
            let before = (required.len(), slots.len(), state.responses.len());
            for idx in required.iter().copied().collect::<Vec<_>>() {
                let mut parent = arena.tree.get_parent(idx);
                while let Some(p) = parent {
                    if !required.insert(p) {
                        break;
                    }
                    parent = arena.tree.get_parent(p);
                }
            }
            for w in arena.welds.iter() {
                if (required.contains(&w.a) || required.contains(&w.b))
                    && arena.nodes[w.a.0 as usize].enabled
                    && arena.nodes[w.b.0 as usize].enabled
                {
                    required.extend([w.a, w.b]);
                }
            }
            for binding in self.bindings.iter().filter(|b| required.contains(&b.node)) {
                slots.insert(binding.x);
                slots.extend(binding.y);
            }
            for &(idx, config, output) in drivers.iter().rev() {
                // Standalone responses expose a public trace even without bindings.
                if !state.responses.contains(&idx)
                    && !output.is_some_and(|s| slots.contains(s))
                    && !(state.visible[idx.0 as usize] && output.is_none_or(|s| !bound.contains(s)))
                {
                    continue;
                }
                state.responses.insert(idx);
                required.insert(idx);
                for input in &config.inputs {
                    match &input.source {
                        ResponseSource::Parent => {
                            state.responses.extend(arena.tree.get_parent(idx));
                        }
                        ResponseSource::PartSlot { part, .. } => {
                            required.extend(self.node_of_id.get(part).copied());
                        }
                        ResponseSource::PoseParam { param } => {
                            slots.extend(self.slot_of_param.get(param).copied());
                        }
                    }
                }
            }
            if before == (required.len(), slots.len(), state.responses.len()) {
                break;
            }
        }
        state.slots = slots.into_iter().collect();
        state.slots.sort_unstable();
        state.evaluated = arena
            .active
            .iter()
            .map(|idx| required.contains(idx))
            .collect();
        state.resources = arena
            .active
            .iter()
            .copied()
            .filter(|idx| gpu.contains(idx))
            .collect();
        if required.len() == arena.len() {
            return;
        }
        arena.active.retain(|idx| required.contains(idx));
        arena.deform_node_ids.retain(|idx| required.contains(idx));
        arena
            .mesh_group_node_ids
            .retain(|idx| required.contains(idx));
        Arc::make_mut(&mut arena.welds)
            .retain(|w| required.contains(&w.a) && required.contains(&w.b));
        for &idx in &arena.mesh_group_node_ids {
            if let NodeKind::MeshGroup(group) = &mut arena.nodes[idx.0 as usize].kind {
                Arc::make_mut(&mut group.pins)
                    .per_child
                    .retain(|id, _| required.contains(id));
            }
        }
        Arc::make_mut(&mut self.bindings).retain(|b| required.contains(&b.node));
    }
}
