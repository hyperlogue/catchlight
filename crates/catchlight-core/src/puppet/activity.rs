//! Compile reachability at activation time. All lists use the model's dense slots.
use super::{HashSet, Model, NodeId, NodeIdx, NodeKind, Puppet};
use crate::{ModelNodeKind, ResponseSource, TextureIdx};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Default)]
pub(super) struct Activity {
    pub overrides: BTreeMap<NodeId, bool>,
    visible: Vec<bool>,
    evaluated: Vec<bool>,
    draw: Vec<NodeIdx>,
    resources: Arc<[NodeIdx]>,
    textures: Arc<[TextureIdx]>,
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

    /// Disabled roots that remain dependencies of live geometry or motion.
    pub fn hidden_dependencies(&self) -> impl Iterator<Item = &NodeId> {
        self.arena
            .active
            .iter()
            .copied()
            .filter(|&i| {
                !self.is_visible(i)
                    && self
                        .arena
                        .tree
                        .get_parent(i)
                        .is_none_or(|p| self.is_visible(p))
            })
            .filter_map(|i| self.node_id(i))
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

    /// Model texture slots used by colour or stencil draws, in model order.
    #[must_use]
    pub fn render_textures(&self) -> &[TextureIdx] {
        &self.activity.textures
    }

    pub(super) fn activate(&mut self, model: &Model, plan: &super::bake::BindingPlan) {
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
        let bound: HashSet<_> = plan
            .inputs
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
            for binding in plan.inputs.iter().filter(|b| required.contains(&b.node)) {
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
        let mut textures: Vec<_> = state
            .resources
            .iter()
            .filter_map(|idx| match &arena.nodes[idx.0 as usize].kind {
                NodeKind::Part(p) => p.albedo_texture,
                _ => None,
            })
            .collect();
        textures.sort_unstable_by_key(|t| t.0);
        textures.dedup();
        state.textures = textures.into();
        self.bindings = plan.compile(model, &state.evaluated, state.overrides.is_empty());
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BindingKey, BindingTarget, ModelNode, ModelParam, ModelPart, Name, ParamId, ScalarTarget,
        formats::clm::{ClmIndices, ClmMesh},
    };

    fn fixture(hidden: usize) -> (Model, Puppet, ParamId) {
        let mut model = Model::new();
        let root = model.root().unwrap().clone();
        let room = NodeId::new("room").unwrap();
        if hidden > 0 {
            let group = ModelNode::new("room", ModelNodeKind::Group);
            model.add_node_with_id(room.clone(), &root, group).unwrap();
            model.update_node(&room, |n| n.enabled = false).unwrap();
        }
        let drive = ParamId::new("pan").unwrap();
        model
            .add_param_with_id(
                drive.clone(),
                ModelParam::new(Name::truncated("pan"), -1., 1., 0.),
            )
            .unwrap();
        for i in 0..=hidden {
            let node = NodeId::new(format!("part{i}")).unwrap();
            let mesh = ClmMesh {
                verts: vec![0., 0., 1., 0., 0., 1.],
                uvs: vec![0., 0., 1., 0., 0., 1.],
                indices: ClmIndices::U16(vec![0, 1, 2]),
                origin: [0.; 2],
            };
            model
                .add_node_with_id(
                    node.clone(),
                    if i == 0 { &root } else { &room },
                    ModelNode::new("part", ModelNodeKind::Part(ModelPart::new(mesh))),
                )
                .unwrap();
            let param = if i == 0 {
                drive.clone()
            } else {
                let id = ParamId::new(format!("hidden{i}")).unwrap();
                model
                    .add_param_with_id(
                        id.clone(),
                        ModelParam::new(Name::truncated(format!("hidden{i}")), -1., 1., 0.),
                    )
                    .unwrap();
                id
            };
            model
                .add_binding(&BindingKey::new(
                    param,
                    node,
                    BindingTarget::Scalar(ScalarTarget::Tx),
                ))
                .unwrap();
        }
        let mut puppet = Puppet::new(&model);
        puppet.tick(&model, 0.);
        (model, puppet, drive)
    }

    #[test]
    fn inactive_art_adds_no_pose_visits_or_bindings() {
        for count in [0, 128] {
            let (m, mut p, param) = fixture(count);
            p.set_param_value(&param, 0.8);
            p.tick(&m, 1. / 60.);
            assert_eq!(p.arena.active.len(), 2);
            assert_eq!(p.bindings.len(), 1);
            assert_eq!(p.activity.slots.len(), 1);
            assert_eq!(p.visible_nodes().len(), 2);
            assert_eq!(p.render_nodes().len(), 1);
            assert_eq!(p.iter_deform_nodes().count(), 1);
        }
    }

    #[test]
    #[ignore = "release-mode timing comparison, run without competing workloads"]
    fn time_inactive_scenery() {
        use std::{hint::black_box, time::Instant};
        let mut cases = [fixture(0), fixture(1000)];
        const FRAMES: u32 = 100_000;
        let mut samples = [Vec::new(), Vec::new()];
        for round in 0..11 {
            for i in [round % 2, 1 - round % 2] {
                let (model, puppet, param) = &mut cases[i];
                let start = Instant::now();
                for frame in 0..FRAMES {
                    puppet.set_param_value(param, (frame % 60) as f32 / 60.);
                    black_box(puppet.tick(model, 1. / 60.));
                }
                samples[i].push(start.elapsed() / FRAMES);
            }
        }
        for (i, sample) in samples.iter_mut().enumerate() {
            sample.sort_unstable();
            println!(
                "{} hidden parts and bindings, median {:?} per tick",
                i * 1000,
                sample[sample.len() / 2]
            );
        }
    }
}
