//! Compiling a [`Model`] into what a puppet evaluates.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use glam::{Vec2, Vec3};

use crate::components::{
    CompositeData, Mask, Mesh, MeshGroupData, MeshIndices, Node, NodeIdx, NodeKind, PartData,
    TextureIdx, Transform,
};
use crate::deform::Deform;
use crate::formats::clm::{ClmIndices, ClmMesh};
use crate::id::{NodeId, ParamId};
use crate::model::{Model, ModelNodeKind};

use super::bindings::{Bindings, Bound};
use super::frame::Frame;
use super::params::{BakedParam, ParamLimits};

#[derive(Clone)]
pub(super) struct Baked {
    pub(super) frame: Frame,
    pub(super) node_of_id: Arc<HashMap<NodeId, NodeIdx>>,
    pub(super) id_of_node: Arc<Vec<NodeId>>,
    pub(super) params: Arc<Vec<BakedParam>>,
    pub(super) slot_of_param: Arc<HashMap<ParamId, u32>>,
    pub(super) bindings: Arc<BindingPlan>,
}

/// A model's bake, held by the model it was baked from. [`Model::bump`]
/// clears it; a clone of the model carries it.
#[derive(Clone, Default)]
pub struct BakeMemo(OnceLock<Arc<Baked>>);

impl BakeMemo {
    pub(crate) fn clear(&mut self) {
        self.0.take();
    }

    /// `self` must be `model`'s own memo.
    pub(super) fn get_or_bake(&self, model: &Model) -> Baked {
        Baked::clone(self.0.get_or_init(|| Arc::new(bake(model))))
    }
}

impl std::fmt::Debug for BakeMemo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.0.get() {
            Some(_) => "BakeMemo(baked)",
            None => "BakeMemo(empty)",
        })
    }
}

fn bake(model: &Model) -> Baked {
    let mut frame = Frame::new();
    let root = frame.tree.root();
    let mut node_of_id = HashMap::with_capacity(model.node_count());
    let mut id_of_node = Vec::with_capacity(model.node_count());

    // The root is slot 0 already. An addon fragment has no single root,
    // so it bakes to a puppet holding only that empty slot.
    let Some(root_id) = model.root().cloned() else {
        return Baked {
            frame,
            node_of_id: Arc::new(node_of_id),
            id_of_node: Arc::new(id_of_node),
            params: Arc::default(),
            slot_of_param: Arc::default(),
            bindings: Arc::default(),
        };
    };
    if let Some(node) = model.node(&root_id) {
        frame.nodes[0] = build_node(model, node);
    }
    node_of_id.insert(root_id.clone(), root);
    id_of_node.push(root_id.clone());

    // Pre-order, so a node's parent always has a slot before it does.
    let mut stack: Vec<(NodeId, NodeIdx)> = Vec::new();
    let push_children =
        |stack: &mut Vec<(NodeId, NodeIdx)>, node: &crate::model::ModelNode, idx| {
            for child in node.children().iter().rev() {
                stack.push((child.clone(), idx));
            }
        };
    if let Some(node) = model.node(&root_id) {
        push_children(&mut stack, node, root);
    }
    while let Some((id, parent)) = stack.pop() {
        let Some(node) = model.node(&id) else {
            continue;
        };
        let idx = frame.insert_child(parent, build_node(model, node));
        node_of_id.insert(id.clone(), idx);
        id_of_node.push(id.clone());
        push_children(&mut stack, node, idx);
    }
    // Last, because a mask may name a node after its target in the walk.
    for (slot, id) in id_of_node.iter().enumerate() {
        let Some(model_node) = model.node(id) else {
            continue;
        };
        let sources: Vec<Mask> = model_masks(model_node)
            .iter()
            .filter_map(|m| {
                node_of_id.get(m.source()).map(|&idx| Mask {
                    source: idx,
                    mode: m.mode(),
                })
            })
            .collect();
        match &mut frame.nodes[slot].kind {
            NodeKind::Part(p) => p.masks = sources,
            NodeKind::Composite(c) => c.masks = sources,
            _ => {}
        }
    }

    // A slot not refilled since the part was re-meshed drops out rather than
    // pulling a vertex that now means something else.
    frame.welds = Arc::new(
        model
            .welds()
            .iter()
            .filter_map(|w| {
                Some(crate::weld::Weld {
                    a: *node_of_id.get(w.a())?,
                    b: *node_of_id.get(w.b())?,
                    pairs: w
                        .resolve(model)
                        .into_iter()
                        .map(|p| crate::weld::WeldPair {
                            a_vert: p.a_vert,
                            b_vert: p.b_vert,
                            weight: p.weight,
                        })
                        .collect(),
                })
            })
            .collect(),
    );

    frame.settle();

    let mut params = Vec::with_capacity(model.param_ids().len());
    let mut slot_of_param = HashMap::with_capacity(model.param_ids().len());
    for id in model.param_ids() {
        let Some(p) = model.param(id) else { continue };
        slot_of_param.insert(id.clone(), params.len() as u32);
        params.push(BakedParam {
            id: id.clone(),
            limits: ParamLimits {
                min: p.min,
                max: p.max,
                default: p.default,
            },
            reserved: false,
        });
    }
    for id in &id_of_node {
        if let Some(ModelNodeKind::MotionResponse(response)) = model.node(id).map(|n| &n.kind)
            && let Some(output) = &response.output_param
            && let Some(&slot) = slot_of_param.get(output)
        {
            params[slot as usize].reserved = true;
        }
    }

    let mut bindings = BindingPlan::default();
    for (at, b) in model.bindings().enumerate() {
        let key = b.key();
        let (Some(&node), Some(&x)) =
            (node_of_id.get(&key.node), slot_of_param.get(key.params.x()))
        else {
            continue;
        };
        let y = if let Some(p) = key.params.y() {
            let Some(&slot) = slot_of_param.get(p) else {
                continue;
            };
            Some(slot)
        } else {
            None
        };
        bindings.inputs.push(BindingInput {
            node,
            x,
            y,
            at,
            moves_geometry: key.target.moves_geometry(),
        });
    }

    Baked {
        frame,
        node_of_id: Arc::new(node_of_id),
        id_of_node: Arc::new(id_of_node),
        params: Arc::new(params),
        slot_of_param: Arc::new(slot_of_param),
        bindings: Arc::new(bindings),
    }
}

fn model_masks(node: &crate::model::ModelNode) -> &[crate::model::ModelMask] {
    match &node.kind {
        ModelNodeKind::Part(p) => p.masks(),
        ModelNodeKind::Composite(c) => c.masks(),
        _ => &[],
    }
}

/// Reachability only needs the endpoints. Expanding grids for hidden art can
/// otherwise allocate a vertex array at every interpolation key.
#[derive(Default)]
pub(super) struct BindingPlan {
    pub(super) inputs: Vec<BindingInput>,
    authored: OnceLock<Arc<Bindings>>,
}

pub(super) struct BindingInput {
    pub(super) node: NodeIdx,
    pub(super) x: u32,
    pub(super) y: Option<u32>,
    /// Its place among the bindings of the model.
    at: usize,
    moves_geometry: bool,
}

impl BindingInput {
    /// The params that drive it.
    pub(super) fn slots(&self) -> impl Iterator<Item = u32> {
        std::iter::once(self.x).chain(self.y)
    }

    pub(super) const fn moves_geometry(&self) -> bool {
        self.moves_geometry
    }
}

impl BindingPlan {
    /// The bindings of the nodes in use as the model authors it, compiled once
    /// for every puppet.
    pub(super) fn authored(
        &self,
        model: &Model,
        nodes: usize,
        used: impl Fn(NodeIdx) -> bool,
    ) -> Arc<Bindings> {
        let compile = || Arc::new(self.compile(model, nodes, used, &[]));
        Arc::clone(self.authored.get_or_init(compile))
    }

    /// See [`Bindings::new`] for `kept`.
    pub(super) fn compile(
        &self,
        model: &Model,
        nodes: usize,
        used: impl Fn(NodeIdx) -> bool,
        kept: &[Option<Vec<u32>>],
    ) -> Bindings {
        let bindings = model.bindings().as_slice();
        let bound = self.inputs.iter().filter(|input| used(input.node));
        let bound = bound.map(|input| {
            let binding = &bindings[input.at];
            Bound {
                node: input.node,
                x: input.x,
                y: input.y,
                binding,
                grid: model.grid_of(binding),
            }
        });
        Bindings::new(nodes, bound, kept)
    }
}

fn build_node(model: &Model, node: &crate::model::ModelNode) -> Node {
    let transform = Transform {
        translation: Vec3::from_array(node.properties.transform.translation),
        rotation: Vec3::from_array(node.properties.transform.rotation),
        scale: Vec2::from_array(node.properties.transform.scale),
    };
    let kind = match &node.kind {
        ModelNodeKind::MotionResponse(_) => NodeKind::MotionResponse,
        ModelNodeKind::Group => NodeKind::Group,
        ModelNodeKind::Part(p) => {
            let mesh = Arc::new(build_mesh(p.mesh()));
            let deform = Deform::new(mesh.vertices.len());
            NodeKind::Part(Box::new(PartData {
                mesh,
                albedo_texture: p
                    .albedo()
                    .and_then(|t| model.texture_ids().iter().position(|x| x == t))
                    .map(|i| TextureIdx(i as u32)),
                opacity: p.opacity,
                base_opacity: p.opacity,
                tint: Vec3::from_array(p.tint),
                base_tint: Vec3::from_array(p.tint),
                screen_tint: Vec3::from_array(p.screen_tint),
                base_screen_tint: Vec3::from_array(p.screen_tint),
                blend_mode: p.blend_mode,
                masks: Vec::new(),
                mask_threshold: p.mask_threshold,
                deform,
            }))
        }
        ModelNodeKind::Composite(c) => NodeKind::Composite(Box::new(CompositeData {
            opacity: c.opacity,
            base_opacity: c.opacity,
            tint: Vec3::from_array(c.tint),
            base_tint: Vec3::from_array(c.tint),
            screen_tint: Vec3::from_array(c.screen_tint),
            base_screen_tint: Vec3::from_array(c.screen_tint),
            blend_mode: c.blend_mode,
            masks: Vec::new(),
            propagate_mesh_group: c.propagate_meshgroup,
            mask_threshold: c.mask_threshold,
        })),
        ModelNodeKind::MeshGroup(mg) => {
            let mesh = Arc::new(build_mesh(mg.mesh()));
            let deform = Deform::new(mesh.vertices.len());
            NodeKind::MeshGroup(Box::new(MeshGroupData {
                mesh,
                translate_children: mg.translate_children,
                deform,
                lattice: Arc::default(),
            }))
        }
    };
    Node {
        name: node.properties.name.as_str().to_string(),
        enabled: node.properties.enabled,
        base_transform: transform,
        base_z_order: node.properties.z_order,
        transform,
        z_order: node.properties.z_order,
        lock_to_root: node.properties.lock_to_root,
        kind,
    }
}

fn build_mesh(m: &ClmMesh) -> Mesh {
    let vertices: Vec<Vec2> = m
        .verts
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| Vec2::new(c[0], c[1]))
        .collect();
    let uvs: Vec<Vec2> = m
        .uvs
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| Vec2::new(c[0], c[1]))
        .collect();
    let indices = match &m.indices {
        ClmIndices::U16(v) => MeshIndices::U16(v.clone()),
        ClmIndices::U32(v) => MeshIndices::U32(v.clone()),
    };
    Mesh::new(vertices, uvs, indices, Vec2::from_array(m.origin))
}
