//! A puppet: a model being animated.
//!
//! Hot paths address nodes and params by `NodeIdx` / param slot resolved at
//! bake, never by `Arc<str>` Id; Ids appear only at the API edge.

mod activity;
mod bake;
mod bindings;
mod frame;
mod params;
mod response;
mod sampler;
pub use response::{ResponseClock, ResponseInputSample, ResponseTrace};

pub use frame::GlobalTransforms;
pub use params::ParamLimits;

pub(crate) use bake::BakeMemo;
pub(crate) use frame::Place;
#[cfg(test)]
pub(crate) use frame::{Frame, testing};

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use glam::{Mat4, Vec2, Vec3};

use crate::components::{Node, NodeIdx, NodeKind};
use crate::id::{NodeId, ParamId};
use crate::model::{Model, Pose};
use crate::node::NodeTree;

use bake::{Baked, BindingPlan};
#[cfg(not(test))]
use frame::Frame;
use params::Params;

/// A live edit to one node's properties, applied on top of its bindings.
///
/// Values are absolute, not deltas, so the previewed number is the committed
/// one; `None` keeps what the bindings made of it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ScratchTransform {
    /// Local translation, in the parent's frame.
    pub translation: Option<Vec3>,
    /// Euler XYZ radians.
    pub rotation: Option<Vec3>,
    /// Z is not scaled.
    pub scale: Option<Vec2>,
    pub z_order: Option<f32>,
    /// Ignored on nodes that carry no opacity — only parts and composites do.
    pub opacity: Option<f32>,
}

impl ScratchTransform {
    fn write(&self, node: &mut Node) {
        let transform = &mut node.transform;
        transform.translation = self.translation.unwrap_or(transform.translation);
        transform.rotation = self.rotation.unwrap_or(transform.rotation);
        transform.scale = self.scale.unwrap_or(transform.scale);
        node.z_order = self.z_order.unwrap_or(node.z_order);
        let opacity = match &mut node.kind {
            NodeKind::Part(part) => &mut part.opacity,
            NodeKind::Composite(composite) => &mut composite.opacity,
            _ => return,
        };
        *opacity = self.opacity.unwrap_or(*opacity);
    }
}

/// Self-driven motion still in progress after a [`Puppet::tick`]. Pose,
/// scratch and model edits are not motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Motion {
    pub motion_responses: bool,
}

/// A model being animated. Bake-derived data is shared through `Arc`, so a
/// clone copies only the frame.
#[derive(Clone)]
pub struct Puppet {
    model_identity: u64,
    baked_generation: u64,
    activity: activity::Activity,
    frame: Frame,
    transforms: GlobalTransforms,
    /// What places the model in `transforms`.
    placed_by: Mat4,

    node_of_id: Arc<HashMap<NodeId, NodeIdx>>,
    /// Indexed by `NodeIdx.0`.
    id_of_node: Arc<Vec<NodeId>>,
    plan: Arc<BindingPlan>,

    params: Params,
    /// The params' generation at the last evaluation.
    evaluated: Option<u64>,
    responses: response::Responses,
    motion_responses_enabled: bool,

    /// Params whose last change was a discontinuity, consumed by the next
    /// tick after it syncs.
    jumps: Vec<ParamId>,
}

impl std::fmt::Debug for Puppet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Puppet")
            .field("model_identity", &self.model_identity)
            .field("baked_generation", &self.baked_generation)
            .field("nodes", &self.len())
            .field("params", &self.params.len())
            .field("param_generation", &self.params.generation())
            .finish_non_exhaustive()
    }
}

impl Puppet {
    /// The model caches the first bake per generation; later puppets share it.
    pub fn new(model: &Model) -> Self {
        let mut puppet = Self {
            model_identity: model.identity(),
            baked_generation: model.generation(),
            activity: activity::Activity::default(),
            frame: Frame::new(),
            transforms: GlobalTransforms::new(),
            placed_by: Mat4::IDENTITY,
            node_of_id: Arc::default(),
            id_of_node: Arc::default(),
            plan: Arc::default(),
            params: Params::default(),
            evaluated: None,
            responses: response::Responses::default(),
            motion_responses_enabled: true,
            jumps: Vec::new(),
        };
        puppet.rebake(model);
        puppet
    }

    #[must_use]
    pub const fn baked_generation(&self) -> u64 {
        self.baked_generation
    }

    #[must_use]
    pub const fn model_identity(&self) -> u64 {
        self.model_identity
    }

    /// Rebake if `model` moved since the last bake, carrying the pose across by
    /// Id. Driver claims are not carried; responses republish on their next step.
    ///
    /// `model` must be the model this puppet was built from; only debug builds
    /// assert it.
    pub fn sync(&mut self, model: &Model) {
        debug_assert_eq!(
            self.model_identity,
            model.identity(),
            "a puppet was driven against a model it was not built from; \
             a puppet animates the model it was baked from",
        );
        if self.baked_generation == model.generation() {
            return;
        }
        self.rebake(model);
    }

    fn rebake(&mut self, model: &Model) {
        let Baked {
            mut frame,
            node_of_id,
            id_of_node,
            params,
            slot_of_param,
            bindings,
        } = model.bake_memo().get_or_bake(model);
        for (idx, edit) in &self.frame.edits {
            let id = self.id_of_node.get(idx.0 as usize);
            if let Some(&idx) = id.and_then(|id| node_of_id.get(id)) {
                frame.edits.insert(idx, *edit);
            }
        }
        self.frame = frame;
        self.node_of_id = node_of_id;
        self.id_of_node = id_of_node;
        self.plan = bindings;
        self.params.rebake(params, slot_of_param);
        self.activate(model);
        self.transforms = GlobalTransforms::new();
        let responses = std::mem::take(&mut self.responses);
        self.responses = response::Responses::bake(self, model, responses);
        self.baked_generation = model.generation();
    }

    #[must_use]
    pub fn root(&self) -> NodeIdx {
        self.tree().root()
    }

    #[must_use]
    pub fn tree(&self) -> &NodeTree {
        &self.frame.tree
    }

    #[must_use]
    pub const fn len(&self) -> usize {
        self.frame.nodes.len()
    }

    /// Whether the puppet holds nothing but its root slot, which every
    /// puppet has.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() <= 1
    }

    #[must_use]
    pub fn get(&self, id: NodeIdx) -> Option<&Node> {
        self.frame.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = (NodeIdx, &Node)> {
        self.frame.iter()
    }

    pub fn iter_deform_nodes(&self) -> impl Iterator<Item = (NodeIdx, &Node)> {
        let meshed = self.frame.meshed.iter();
        meshed.map(|&idx| (idx, &self.frame.nodes[idx.0 as usize]))
    }

    #[must_use]
    pub fn node_idx(&self, id: &NodeId) -> Option<NodeIdx> {
        self.node_of_id.get(id).copied()
    }

    #[must_use]
    pub fn node_id(&self, idx: NodeIdx) -> Option<&NodeId> {
        self.id_of_node.get(idx.0 as usize)
    }

    #[must_use]
    pub const fn transforms(&self) -> &GlobalTransforms {
        &self.transforms
    }

    /// The node's `z_order` plus every ancestor's, including disabled or
    /// transparent ones. Higher draws in front.
    #[must_use]
    pub fn accumulated_z(&self, idx: NodeIdx) -> f32 {
        let mut z = 0.0;
        let mut at = Some(idx);
        while let Some(id) = at {
            let Some(node) = self.get(id) else { break };
            z += node.z_order;
            at = self.tree().get_parent(id);
        }
        z
    }

    /// Not inherited: a non-opaque composite applies its opacity once, at the
    /// blit of its own target.
    #[must_use]
    pub fn opacity(&self, idx: NodeIdx) -> Option<f32> {
        match &self.get(idx)?.kind {
            NodeKind::Part(part) => Some(part.opacity),
            NodeKind::Composite(composite) => Some(composite.opacity),
            _ => None,
        }
    }

    /// The offset of each of the node's vertices; `None` for a node without a
    /// mesh.
    #[must_use]
    pub fn combined_deform(&self, id: NodeIdx) -> Option<&[Vec2]> {
        Some(self.get(id)?.deform()?.offsets())
    }

    /// Write the scratch deform, an edit in progress that every later frame
    /// keeps. It ends at [`Self::clear_scratch_deform`] or a rebake.
    pub fn set_scratch_deform(&mut self, id: NodeIdx, offsets: &[Vec2]) -> bool {
        self.write_scratch_deform(id, Some(offsets))
    }

    pub fn clear_scratch_deform(&mut self, id: NodeIdx) -> bool {
        self.write_scratch_deform(id, None)
    }

    fn write_scratch_deform(&mut self, id: NodeIdx, offsets: Option<&[Vec2]>) -> bool {
        let node = self.frame.nodes.get_mut(id.0 as usize);
        let Some(deform) = node.and_then(Node::deform_mut) else {
            return false;
        };
        deform.set_scratch(offsets);
        self.frame.invalidate();
        self.responses.set_scratch_deform(id, offsets);
        true
    }

    /// Write one node's scratch transform; `false` when the puppet has no such
    /// node. It overrides what the bindings make of the node.
    ///
    /// Ends only at [`Self::clear_scratch_transform`] or
    /// [`Self::clear_all_scratch`]. It survives a rebake, because the commit that
    /// ends a drag is a model edit and the node would otherwise flicker back.
    pub fn set_scratch_transform(&mut self, id: NodeIdx, edit: ScratchTransform) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        self.frame.edits.insert(id, edit);
        self.frame.invalidate();
        true
    }

    /// `false` when the node had none.
    pub fn clear_scratch_transform(&mut self, id: NodeIdx) -> bool {
        if self.frame.edits.remove(&id).is_none() {
            return false;
        }
        self.frame.invalidate();
        true
    }

    /// End every scratch transform and scratch deform.
    pub fn clear_all_scratch(&mut self) {
        self.frame.edits.clear();
        for idx in 0..self.len() as u32 {
            self.clear_scratch_deform(NodeIdx(idx));
        }
        self.frame.invalidate();
    }

    #[must_use]
    pub fn scratch_transform(&self, id: NodeIdx) -> Option<&ScratchTransform> {
        self.frame.edits.get(&id)
    }

    pub fn param_ids(&self) -> impl Iterator<Item = &ParamId> {
        self.params.ids()
    }

    /// The posed value with driver claims applied; `None` when nothing posed or
    /// claims it.
    #[must_use]
    pub fn param_value(&self, param: &ParamId) -> Option<f32> {
        self.params.value(param)
    }

    /// The posed value, ignoring driver claims. `None` means the model default.
    #[must_use]
    pub fn param_value_posed(&self, param: &ParamId) -> Option<f32> {
        self.params.posed(param)
    }

    /// A non-finite `value` is ignored: the param keeps what it had.
    pub fn set_param_value(&mut self, param: &ParamId, value: f32) {
        self.params.set(param, value);
    }

    pub fn clear_param_value(&mut self, param: &ParamId) {
        self.params.clear(param);
    }

    /// Restore every param to its default, then apply `pose` as an overlay.
    pub fn apply_pose(&mut self, pose: &Pose) {
        self.params.apply(pose);
    }

    #[must_use]
    pub fn pose(&self) -> Pose {
        (0..)
            .zip(self.params.ids())
            .map(|(slot, id)| (id.clone(), self.params.resolved(slot)))
            .collect()
    }

    /// Marks a change to `param` as a discontinuity, such as a loop wrap, so
    /// motion responses reading it restart there instead of springing across
    /// it. Taken by the next tick.
    pub fn mark_jump(&mut self, param: &ParamId) {
        if !self.jumps.contains(param) {
            self.jumps.push(param.clone());
        }
    }

    /// Whether a motion response owns `param`, so a pose written to it would
    /// be overridden.
    #[must_use]
    pub fn is_driven(&self, param: &ParamId) -> bool {
        let slot = self.params.slot(param);
        self.motion_responses_enabled && slot.is_some_and(|slot| self.params.is_reserved(slot))
    }

    #[must_use]
    pub fn param_limits(&self, param: &ParamId) -> Option<ParamLimits> {
        Some(self.params.limits(self.params.slot(param)?))
    }

    fn take_jumps(&mut self) {
        if self.jumps.is_empty() {
            return;
        }
        let slots: smallvec::SmallVec<[u32; 4]> = self
            .jumps
            .drain(..)
            .filter_map(|p| self.params.slot(&p))
            .collect();
        self.responses.reset_changed_inputs(&slots);
    }

    /// Release motion-response outputs and evaluate only the authored pose.
    pub fn set_motion_responses_enabled(&mut self, enabled: bool) {
        self.motion_responses_enabled = enabled;
        if !enabled {
            self.params.drop_claims();
            self.responses.reset();
        }
    }

    #[must_use]
    pub const fn motion_responses_enabled(&self) -> bool {
        self.motion_responses_enabled
    }

    /// Evaluate the next frame, rebaking first if `model` moved.
    pub fn tick(&mut self, model: &Model, dt: f32) -> Motion {
        self.tick_with_root(model, Mat4::IDENTITY, dt)
    }

    /// Advance the same drivers as [`Self::tick`] without evaluating the
    /// output meshes. Parameter values are current, but geometry and
    /// transforms still describe the last full tick.
    pub fn tick_responses(&mut self, model: &Model, dt: f32) -> Motion {
        self.sync(model);
        self.take_jumps();
        Motion {
            motion_responses: self.advance_responses(model, dt, false),
        }
    }

    /// Drivers still sample the model-local pose, independent of `root`.
    pub fn tick_with_root(&mut self, model: &Model, root: Mat4, dt: f32) -> Motion {
        let _span = tracing::trace_span!("tick").entered();
        let motion = self.tick_responses(model, dt);
        self.evaluate_under(root);
        motion
    }

    /// Evaluate the pose and scratch edits as they are, without advancing any
    /// driver. A tick does this itself.
    pub fn evaluate(&mut self) {
        self.evaluate_under(self.placed_by);
    }

    fn evaluate_under(&mut self, root: Mat4) {
        let generation = Some(self.params.generation());
        let evaluate = self.frame.is_stale() || self.evaluated != generation;
        let everywhere = self.placed_by != root || self.transforms.is_empty();
        if evaluate {
            self.frame.evaluate(&self.params);
            self.evaluated = generation;
        }
        if evaluate || everywhere {
            self.frame.project(root, everywhere, &mut self.transforms);
            self.placed_by = root;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A holder that `turn` rotates, with a mesh group under it that `bend`
    /// deforms and a part under that.
    fn held_rig() -> (Model, NodeId, [ParamId; 2]) {
        use crate::formats::clm::{ClmIndices, ClmMesh};
        use crate::model::{
            BindingKey, BindingTarget, ModelMeshGroup, ModelNode, ModelNodeKind, ModelParam,
            ModelPart, ScalarTarget,
        };

        let mut model = Model::new();
        let id = |name: &str| NodeId::new(name).unwrap();
        let root = model.root().unwrap().clone();
        let mesh = |side: f32| ClmMesh {
            verts: vec![0.0, 0.0, side, 0.0, side, side, 0.0, side],
            uvs: vec![0.0; 8],
            indices: ClmIndices::U16(vec![0, 1, 2, 0, 2, 3]),
            origin: [0.0, 0.0],
        };
        for (name, parent, kind) in [
            ("holder", root, ModelNodeKind::Group),
            (
                "over",
                id("holder"),
                ModelNodeKind::MeshGroup(ModelMeshGroup::new(mesh(10.0))),
            ),
            (
                "art",
                id("over"),
                ModelNodeKind::Part(ModelPart::new(mesh(4.0))),
            ),
        ] {
            let mut node = ModelNode::new(name, kind);
            node.properties.transform.translation = [0.3, 0.7, 0.0];
            model.add_node_with_id(id(name), &parent, node).unwrap();
        }
        let params = ["turn", "bend"].map(|name| ParamId::new(name).unwrap());
        for param in &params {
            let range = ModelParam::new(crate::Name::truncated(param.as_str()), 0.0, 1.0, 0.0);
            model.add_param_with_id(param.clone(), range).unwrap();
        }
        let [turn, bend] = params.clone();
        let turn = BindingKey::new(turn, id("holder"), BindingTarget::Scalar(ScalarTarget::Rz));
        model.set_binding_key(&turn, [0, 0], 0.0).unwrap();
        model.set_binding_key(&turn, [1, 0], 1.0).unwrap();
        let bend = BindingKey::new(bend, id("over"), BindingTarget::Deform);
        model
            .set_deform_vertices(&bend, [0, 0], vec![0.0; 8])
            .unwrap();
        model
            .set_deform_vertices(&bend, [1, 0], vec![2.0; 8])
            .unwrap();
        (model, id("art"), params)
    }

    #[test]
    fn a_mesh_is_worked_out_again_only_when_something_moves_it_in_its_group() {
        let (model, art, [turn, bend]) = held_rig();
        let mut puppet = Puppet::new(&model);
        let art = puppet.node_idx(&art).unwrap();
        let mut posed = |param: &ParamId, value: f32| {
            puppet.set_param_value(param, value);
            puppet.tick(&model, 0.0);
            let deform = puppet.get(art).unwrap().deform().unwrap();
            let offset = deform.offsets()[0];
            (deform.generation(), offset, puppet.transforms().get(art))
        };
        let bent = posed(&bend, 0.5);
        assert_eq!(bent.1, Vec2::ONE);
        let turned = posed(&turn, 0.3);
        assert_ne!(turned.2, bent.2, "the part turns with its holder");
        assert_eq!(
            (turned.0, turned.1),
            (bent.0, bent.1),
            "nothing deformed it"
        );
        assert_ne!(posed(&bend, 1.0).0, bent.0);
    }

    #[test]
    fn a_frame_that_reuses_the_last_one_is_the_frame_worked_out_anew() {
        let model = Model::from_clm_bytes(
            &std::fs::read(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/characters/lan.clm"
            ))
            .unwrap(),
        )
        .unwrap();
        let mut puppet = Puppet::new(&model);
        let params: Vec<_> = puppet
            .param_ids()
            .filter(|id| !puppet.is_driven(id))
            .cloned()
            .collect();
        for (step, param) in params.iter().enumerate() {
            let limits = puppet.param_limits(param).unwrap();
            let share = (step * 7 % 11) as f32 / 10.0;
            puppet.set_param_value(param, limits.min + (limits.max - limits.min) * share);
            puppet.tick(&model, 1.0 / 60.0);
            let mut anew = puppet.clone();
            anew.frame.invalidate();
            anew.evaluate();
            for (idx, node) in puppet.iter_deform_nodes() {
                assert_eq!(puppet.transforms.get(idx), anew.transforms.get(idx));
                let offsets = anew.combined_deform(idx).unwrap();
                for (a, b) in node.deform().unwrap().offsets().iter().zip(offsets) {
                    assert!((*a - *b).length() < 0.05, "{} on {param}", node.name);
                }
            }
        }
    }

    /// Unedited models share generation 0, so identity is what catches a mismatch.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "a puppet was driven against a model it was not built from")]
    fn ticking_against_another_model_at_the_same_generation_is_a_programmer_error() {
        let a = Model::new();
        let b = Model::new();
        assert_eq!(a.generation(), b.generation());
        let mut puppet = Puppet::new(&a);
        puppet.tick(&b, 0.0);
    }

    #[test]
    fn a_scratch_deform_outlives_a_tick_and_dies_with_the_bake() {
        use crate::formats::clm::{ClmIndices, ClmMesh};
        use crate::id::SeededHex;
        use crate::model::{ModelNode, ModelNodeKind, ModelPart};

        let mut model = Model::new();
        let mut hex = SeededHex::new(11);
        let root = model.root().expect("a fresh model has one root").clone();
        let part = model
            .add_node(
                &root,
                ModelNode::new(
                    "part",
                    ModelNodeKind::Part(ModelPart::new(ClmMesh {
                        verts: vec![-1.0, -1.0, 1.0, -1.0, 1.0, 1.0],
                        uvs: vec![0.0; 6],
                        indices: ClmIndices::U16(vec![0, 1, 2]),
                        origin: [0.0, 0.0],
                    })),
                ),
                &mut hex,
            )
            .expect("add part");

        let mut puppet = Puppet::new(&model);
        puppet.tick(&model, 0.0);
        let idx = puppet.node_idx(&part).expect("part baked");

        let drag = [Vec2::new(3.0, -4.0); 3];
        assert!(puppet.set_scratch_deform(idx, &drag));
        puppet.evaluate();
        assert_eq!(puppet.combined_deform(idx), Some(&drag[..]));

        puppet.tick(&model, 0.016);
        assert_eq!(
            puppet.combined_deform(idx),
            Some(&drag[..]),
            "a tick must not swallow an edit in progress",
        );

        assert!(puppet.clear_scratch_deform(idx));
        puppet.evaluate();
        assert_eq!(puppet.combined_deform(idx), Some(&[Vec2::ZERO; 3][..]));

        assert!(puppet.set_scratch_deform(idx, &drag));
        puppet.evaluate();
        model
            .update_node(&part, |n| n.z_order = 1.0)
            .expect("edit the part");
        puppet.tick(&model, 0.0);
        assert_eq!(
            puppet.combined_deform(idx),
            Some(&[Vec2::ZERO; 3][..]),
            "a rebake starts from the model, so the drag is gone",
        );
    }

    #[test]
    fn a_part_without_a_texture_bakes_no_texture_index() {
        use crate::components::TextureIdx;
        use crate::formats::clm::{ClmIndices, ClmMesh, TextureAlpha, TextureEncoding};
        use crate::id::SeededHex;
        use crate::model::{ModelNode, ModelNodeKind, ModelPart, ModelTexture};

        let mut model = Model::new();
        let mut hex = SeededHex::new(5);
        let root = model.root().expect("a fresh model has one root").clone();
        let mut part = |name: &str, model: &mut Model| {
            let mesh = ClmMesh {
                verts: vec![-1.0, -1.0, 1.0, -1.0, 1.0, 1.0],
                uvs: vec![0.0; 6],
                indices: ClmIndices::U16(vec![0, 1, 2]),
                origin: [0.0, 0.0],
            };
            let node = ModelNode::new(name, ModelNodeKind::Part(ModelPart::new(mesh)));
            model.add_node(&root, node, &mut hex).expect("add part")
        };
        let bare = part("bare", &mut model);
        let drawn = part("drawn", &mut model);
        let texture = ModelTexture {
            encoding: TextureEncoding::Png,
            alpha: TextureAlpha::Straight,
            data: [0x89, b'P', b'N', b'G'][..].into(),
        };
        model
            .add_texture(&drawn, texture, &mut SeededHex::new(6))
            .expect("add texture");

        let puppet = Puppet::new(&model);
        let albedo = |id: &NodeId| match puppet.node_idx(id).and_then(|i| puppet.get(i)) {
            Some(Node {
                kind: NodeKind::Part(p),
                ..
            }) => p.albedo_texture,
            _ => panic!("{id} is not a baked part"),
        };
        assert_eq!(albedo(&bare), None);
        assert_eq!(albedo(&drawn), Some(TextureIdx(0)));
    }

    /// A clone is the same model, as an undo snapshot is.
    #[test]
    fn a_clone_of_the_model_still_drives_the_puppet() {
        let model = Model::new();
        let snapshot = model.clone();
        let mut puppet = Puppet::new(&model);
        puppet.tick(&snapshot, 0.0);
        assert_eq!(puppet.model_identity(), snapshot.identity());
    }

    #[test]
    fn a_scratch_transform_outlives_ticks_and_rebakes_and_dies_with_its_writer() {
        use crate::id::SeededHex;
        use crate::model::{ModelNode, ModelNodeKind};

        let mut model = Model::new();
        let mut hex = SeededHex::new(5);
        let root = model.root().expect("a fresh model has one root").clone();
        let parent = model
            .add_node(
                &root,
                ModelNode::new("parent", ModelNodeKind::Group),
                &mut hex,
            )
            .expect("add parent");
        let child = model
            .add_node(
                &parent,
                ModelNode::new("child", ModelNodeKind::Group),
                &mut hex,
            )
            .expect("add child");

        let mut puppet = Puppet::new(&model);
        puppet.tick(&model, 0.0);
        let parent_idx = puppet.node_idx(&parent).expect("parent baked");
        let child_idx = puppet.node_idx(&child).expect("child baked");
        let at_rest = puppet.transforms().get(child_idx).w_axis.x;

        let drag = ScratchTransform {
            translation: Some(Vec3::new(25.0, 0.0, 0.0)),
            ..ScratchTransform::default()
        };
        assert!(puppet.set_scratch_transform(parent_idx, drag));
        assert_eq!(puppet.scratch_transform(parent_idx), Some(&drag));

        // The second tick finds nothing changed.
        for _ in 0..2 {
            puppet.tick(&model, 0.016);
            assert!(
                (puppet.transforms().get(parent_idx).w_axis.x - 25.0).abs() < 1e-4,
                "a tick must not swallow an edit in progress",
            );
            assert!(
                (puppet.transforms().get(child_idx).w_axis.x - at_rest - 25.0).abs() < 1e-4,
                "the child must follow its previewed parent",
            );
        }

        model
            .update_node(&child, |n| n.z_order = 1.0)
            .expect("edit the model");
        puppet.tick(&model, 0.0);
        let parent_idx = puppet.node_idx(&parent).expect("parent still baked");
        let child_idx = puppet.node_idx(&child).expect("child still baked");
        assert!(
            (puppet.transforms().get(child_idx).w_axis.x - at_rest - 25.0).abs() < 1e-4,
            "a rebake re-keys the scratch by Id rather than dropping it",
        );

        assert!(puppet.clear_scratch_transform(parent_idx));
        assert!(!puppet.clear_scratch_transform(parent_idx), "already gone");
        assert_eq!(puppet.scratch_transform(parent_idx), None);
        puppet.tick(&model, 0.0);
        assert!(
            (puppet.transforms().get(child_idx).w_axis.x - at_rest).abs() < 1e-4,
            "a cleared edit leaves nothing behind",
        );

        assert!(puppet.set_scratch_transform(parent_idx, drag));
        puppet.clear_all_scratch();
        assert_eq!(puppet.scratch_transform(parent_idx), None);
        puppet.tick(&model, 0.0);
        assert!(
            (puppet.transforms().get(child_idx).w_axis.x - at_rest).abs() < 1e-4,
            "clear_all_scratch ends every edit in progress",
        );
    }

    #[test]
    fn puppets_of_one_generation_share_a_bake() {
        use crate::Name;
        use crate::id::SeededHex;
        use crate::model::ScalarTarget;
        use crate::model::{BindingKey, BindingTarget, ModelNode, ModelNodeKind, ModelParam};

        let mut hex = SeededHex::new(5);
        let mut model = Model::new();
        let param = model
            .add_param(
                ModelParam {
                    name: Name::truncated("slide"),
                    min: 0.0,
                    max: 1.0,
                    default: 0.0,
                },
                &mut hex,
            )
            .expect("add param");
        let root = model.root().expect("a fresh model has one root").clone();
        let group = model
            .add_node(&root, ModelNode::new("g", ModelNodeKind::Group), &mut hex)
            .expect("add group");
        let key = BindingKey::new(
            param.clone(),
            group.clone(),
            BindingTarget::Scalar(ScalarTarget::Tx),
        );
        model.set_binding_key(&key, [0, 0], 0.0).expect("key");
        model.set_binding_key(&key, [1, 0], 40.0).expect("key");

        let shared = |a: &Puppet, b: &Puppet| {
            Arc::ptr_eq(&a.frame.bindings, &b.frame.bindings)
                && Arc::ptr_eq(&a.frame.tree, &b.frame.tree)
                && Arc::ptr_eq(&a.node_of_id, &b.node_of_id)
        };
        let mut first = Puppet::new(&model);
        let mut second = Puppet::new(&model);
        assert!(shared(&first, &second));
        let snapshot = model.clone();
        assert!(shared(&first, &Puppet::new(&snapshot)));

        let idx = first.node_idx(&group).expect("group baked");
        let tx = |p: &Puppet| p.get(idx).expect("node").transform.translation.x;
        first.set_param_value(&param, 1.0);
        first.tick(&model, 0.0);
        second.tick(&model, 0.0);
        assert_eq!((tx(&first), tx(&second)), (40.0, 0.0));

        model.set_binding_key(&key, [1, 0], 10.0).expect("key");
        let after = Puppet::new(&model);
        assert!(!shared(&first, &after));
        first.sync(&model);
        assert!(shared(&first, &after));
        first.tick(&model, 0.0);
        assert_eq!(tx(&first), 10.0, "the pose crossed the rebake");
        let mut old = Puppet::new(&snapshot);
        old.set_param_value(&param, 1.0);
        old.tick(&snapshot, 0.0);
        assert_eq!(tx(&old), 40.0);
    }

    #[test]
    fn a_clone_shares_the_baked_model_and_owns_its_frame() {
        use crate::Name;
        use crate::formats::clm::{ClmIndices, ClmMesh};
        use crate::id::SeededHex;
        use crate::model::{BindingKey, BindingTarget, ModelNode, ModelNodeKind, ModelParam};
        use crate::model::{ModelPart, ScalarTarget};

        let mut hex = SeededHex::new(3);
        let mut model = Model::new();
        let param = model
            .add_param(
                ModelParam {
                    name: Name::truncated("slide"),
                    min: 0.0,
                    max: 1.0,
                    default: 0.0,
                },
                &mut hex,
            )
            .expect("add param");
        let root = model.root().expect("a fresh model has one root").clone();
        let mesh = ClmMesh {
            verts: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
            uvs: vec![0.0; 6],
            indices: ClmIndices::U16(vec![0, 1, 2]),
            origin: [0.0, 0.0],
        };
        let part = model
            .add_node(
                &root,
                ModelNode::new("art", ModelNodeKind::Part(ModelPart::new(mesh))),
                &mut hex,
            )
            .expect("add part");
        let key = BindingKey::new(
            param.clone(),
            part.clone(),
            BindingTarget::Scalar(ScalarTarget::Tx),
        );
        // A lone cell would fill the whole axis.
        model.set_binding_key(&key, [0, 0], 0.0).expect("key");
        model.set_binding_key(&key, [1, 0], 40.0).expect("key");

        let mut original = Puppet::new(&model);
        original.tick(&model, 0.0);
        let mut fork = original.clone();
        let idx = original.node_idx(&part).expect("part baked");

        let mesh_of = |p: &Puppet| match &p.get(idx).expect("node").kind {
            NodeKind::Part(part) => Arc::clone(&part.mesh),
            _ => unreachable!("the node is a part"),
        };
        assert!(Arc::ptr_eq(&mesh_of(&original), &mesh_of(&fork)));
        assert!(Arc::ptr_eq(&original.frame.bindings, &fork.frame.bindings));
        assert!(Arc::ptr_eq(&original.frame.tree, &fork.frame.tree));
        assert!(Arc::ptr_eq(&original.id_of_node, &fork.id_of_node));

        fork.set_param_value(&param, 1.0);
        fork.tick(&model, 0.0);
        let tx = |p: &Puppet| p.get(idx).expect("node").transform.translation.x;
        assert_eq!(tx(&fork), 40.0);
        assert_eq!(tx(&original), 0.0, "the original's frame is its own");
    }
}
