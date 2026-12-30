//! Compile reachability at activation time. All lists use the model's dense slots.
use super::{Model, NodeId, NodeIdx, NodeKind, Puppet, bake::BindingInput};
use crate::{DenseSet, ModelNodeKind, ResponseSource, SortedMap, TextureIdx, sort_by_rank};
use std::sync::Arc;

#[derive(Clone, Default)]
pub(super) struct Activity {
    pub overrides: SortedMap<NodeId, bool>,
    visible: Vec<bool>,
    evaluated: Vec<bool>,
    draw: Vec<NodeIdx>,
    resources: Arc<[NodeIdx]>,
    textures: Arc<[TextureIdx]>,
    pub responses: DenseSet,
}

impl Puppet {
    /// Replace this instance's overrides. Tick before querying the new pose.
    pub fn set_enabled_overrides(&mut self, model: &Model, overrides: SortedMap<NodeId, bool>) {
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
        self.frame
            .active
            .iter()
            .copied()
            .filter(|&i| {
                !self.is_visible(i)
                    && self
                        .frame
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

    pub(super) fn activate(&mut self, model: &Model) {
        let plan = &*self.plan;
        let frame = &mut self.frame;
        let state = &mut self.activity;
        for (id, enabled) in &state.overrides {
            if let Some(idx) = self.node_of_id.get(id) {
                frame.nodes[idx.0 as usize].enabled = *enabled;
            }
        }
        state.draw.clear();
        state.visible.clear();
        state.responses.clear();
        let mut required = DenseSet::default();
        let mut gpu = DenseSet::default();
        let mut drivers = Vec::new();
        for (idx, node) in frame.iter() {
            let visible = node.enabled
                && frame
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
                    .and_then(|id| self.params.slot(id));
                drivers.push((idx, config, output));
            }
            if !visible {
                continue;
            }
            state.draw.push(idx);
            required.insert(idx.0);
            let masks = match &node.kind {
                NodeKind::Part(p) => {
                    gpu.insert(idx.0);
                    &p.masks
                }
                NodeKind::Composite(c) => &c.masks,
                _ => continue,
            };
            for mask in masks {
                required.insert(mask.source.0);
                if matches!(
                    frame.nodes[mask.source.0 as usize].kind,
                    NodeKind::Composite(_)
                ) {
                    for child in frame.tree.descendants(mask.source) {
                        if matches!(frame.nodes[child.0 as usize].kind, NodeKind::Part(_)) {
                            gpu.insert(child.0);
                            required.insert(child.0);
                        }
                    }
                } else {
                    gpu.insert(mask.source.0);
                }
            }
        }
        let bound: DenseSet = plan.inputs.iter().flat_map(BindingInput::slots).collect();
        let mut slots = DenseSet::default();
        loop {
            let before = (required.len(), slots.len(), state.responses.len());
            for idx in required.iter().collect::<Vec<_>>() {
                let mut parent = frame.tree.get_parent(NodeIdx(idx));
                while let Some(p) = parent {
                    if !required.insert(p.0) {
                        break;
                    }
                    parent = frame.tree.get_parent(p);
                }
            }
            for w in frame.welds.iter() {
                if (required.contains(w.a.0) || required.contains(w.b.0))
                    && frame.nodes[w.a.0 as usize].enabled
                    && frame.nodes[w.b.0 as usize].enabled
                {
                    required.extend([w.a.0, w.b.0]);
                }
            }
            for binding in plan.inputs.iter().filter(|b| required.contains(b.node.0)) {
                slots.extend(binding.slots());
            }
            for &(idx, config, output) in drivers.iter().rev() {
                // Standalone responses expose a public trace even without bindings.
                if !state.responses.contains(idx.0)
                    && !output.is_some_and(|s| slots.contains(s))
                    && !(state.visible[idx.0 as usize] && output.is_none_or(|s| !bound.contains(s)))
                {
                    continue;
                }
                state.responses.insert(idx.0);
                required.insert(idx.0);
                for input in &config.inputs {
                    match &input.source {
                        ResponseSource::Parent => {
                            let parent = frame.tree.get_parent(idx);
                            state.responses.extend(parent.map(|parent| parent.0));
                        }
                        ResponseSource::PartSlot { part, .. } => {
                            required.extend(self.node_of_id.get(part).map(|part| part.0));
                        }
                        ResponseSource::PoseParam { param } => {
                            slots.extend(self.params.slot(param));
                        }
                    }
                }
            }
            if before == (required.len(), slots.len(), state.responses.len()) {
                break;
            }
        }
        state.evaluated = frame
            .active
            .iter()
            .map(|idx| required.contains(idx.0))
            .collect();
        state.resources = frame
            .active
            .iter()
            .copied()
            .filter(|idx| gpu.contains(idx.0))
            .collect();
        let mut textures: Vec<_> = state
            .resources
            .iter()
            .filter_map(|idx| match &frame.nodes[idx.0 as usize].kind {
                NodeKind::Part(p) => p.albedo_texture,
                _ => None,
            })
            .collect();
        sort_by_rank(&mut textures, |texture| texture.0.into());
        textures.dedup();
        state.textures = textures.into();
        let (nodes, used) = (frame.nodes.len(), |id: NodeIdx| required.contains(id.0));
        frame.bindings = if state.overrides.is_empty() {
            plan.authored(model, nodes, used)
        } else {
            Arc::new(plan.compile(model, nodes, used, &[]))
        };
        if required.len() < nodes {
            frame.retain(used);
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
            assert_eq!(p.frame.active.len(), 2);
            assert_eq!(p.frame.bindings.len(), 1);
            assert_eq!(p.frame.bindings.axes(), 1);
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
