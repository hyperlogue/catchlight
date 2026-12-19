//! A re-rig's hand edits as a three-way merge over the model: `base` is what
//! the last rig made (with the live tuning selections set on it), `live` the
//! model as it was edited since, `ours` the new rig. Each difference between
//! `base` and `live` is set on `ours` where its target is there by Id, as
//! the edit batch that redoes it, so what the reply shows is what was done.

use std::collections::{BTreeMap, HashSet};

use catchlight_core::formats::clm::{ClmIndices, ClmMesh};
use catchlight_core::{
    BindingKey, BindingTarget as CoreTarget, Model, ModelBinding, ModelMask, ModelNode,
    ModelNodeKind, NodeId,
};
use catchlight_diff::{Kind as DiffKind, What};
use catchlight_editor_protocol::{
    BindingAddArgs, BindingCellValue, BindingCellWrite, BindingCellsSetArgs, BindingDeleteArgs,
    BindingInterpolationSetArgs, BindingParams, EditOp, HandEdit, HandEditKind, MaskAddArgs,
    MaskDeleteArgs, MeshSetArgs, NodeKindArg, NodePatch, NodeReorderArgs, NodeReparentArgs,
    SlotFillArgs,
};
use catchlight_extension_animations::{Animations, Clip};

/// One hand edit, with the items of the model's diff it answers for.
#[derive(Debug, Clone)]
pub struct Found {
    pub edit: HandEdit,
    covers: Vec<Cover>,
}

/// An item of [`catchlight_diff::files`]: `kind` `None` for any kind of the
/// item, `fields` empty for all of its fields.
#[derive(Debug, Clone)]
struct Cover {
    kind: Option<DiffKind>,
    item: String,
    fields: &'static [&'static str],
}

impl Cover {
    fn whole(kind: Option<DiffKind>, item: impl Into<String>) -> Self {
        Self {
            kind,
            item: item.into(),
            fields: &[],
        }
    }

    fn answers(&self, kind: DiffKind, item: &str, field: Option<&str>) -> bool {
        self.kind.is_none_or(|k| k == kind)
            && self.item == item
            && (self.fields.is_empty()
                || field.is_some_and(|f| {
                    self.fields
                        .iter()
                        .any(|p| f == *p || f.strip_prefix(p).is_some_and(|r| r.starts_with('.')))
                }))
    }
}

/// What the merge kept and what it could not.
#[derive(Debug, Default)]
pub struct Merged {
    pub kept: Vec<Found>,
    pub not_kept: Vec<Found>,
}

impl Merged {
    /// Applies `ops` to `ours` as one: all of them or, at the first that
    /// fails, none.
    fn apply(
        &mut self,
        ours: &mut Model,
        kind: HandEditKind,
        target: String,
        ops: Vec<EditOp>,
        over_rig: bool,
        covers: Vec<Cover>,
    ) {
        let mut trial = ours.clone();
        let why = match crate::edit::execute(&mut trial, ops.clone()) {
            Ok(_) => {
                *ours = trial;
                None
            }
            Err(error) => Some(error.to_string()),
        };
        self.push(kind, target, ops, over_rig, covers, why);
    }

    fn push(
        &mut self,
        kind: HandEditKind,
        target: String,
        edit: Vec<EditOp>,
        over_rig: bool,
        covers: Vec<Cover>,
        why: Option<String>,
    ) {
        let kept = why.is_none();
        let found = Found {
            edit: HandEdit {
                kind,
                target,
                edit,
                over_rig: over_rig && kept,
                why,
            },
            covers,
        };
        if kept {
            self.kept.push(found);
        } else {
            self.not_kept.push(found);
        }
    }
}

/// Sets on `ours` what was changed by hand from `base` to `live`.
pub fn merge(base: &Model, live: &Model, ours: &mut Model) -> Merged {
    let mut out = Merged::default();
    // Whether the rig changed a field is told on the rig as it came, not
    // after an edit kept here refitted it.
    let rig = ours.clone();
    params(base, live, &rig, ours, &mut out);
    let (added, deleted) = (subtrees(live, base), subtrees(base, live));
    let by_hand: HashSet<&NodeId> = added.iter().chain(&deleted).flatten().collect();
    for subtree in &deleted {
        deleted_node(base, subtree, ours, &mut out);
    }
    for subtree in &added {
        added_node(live, subtree, ours, &mut out);
    }
    for id in live.nodes_in_order() {
        if let (Some(was), Some(now)) = (base.node(&id), live.node(&id)) {
            node(&id, was, now, &rig, ours, &mut out);
        }
    }
    bindings(base, live, &by_hand, &rig, ours, &mut out);
    animations(base, live, ours, &mut out);
    out
}

/// The nodes `from` holds that `without` lacks, by subtree, each in tree
/// order from its root.
fn subtrees(from: &Model, without: &Model) -> Vec<Vec<NodeId>> {
    let order = from.nodes_in_order();
    let missing: HashSet<&NodeId> = order
        .iter()
        .filter(|id| without.node(id).is_none())
        .collect();
    order
        .iter()
        .filter(|id| missing.contains(id))
        .filter(|id| {
            !from
                .node(id)
                .and_then(ModelNode::parent)
                .is_some_and(|p| missing.contains(p))
        })
        .map(|root| {
            let mut subtree = Vec::new();
            let mut stack = vec![root.clone()];
            while let Some(id) = stack.pop() {
                if let Some(node) = from.node(&id) {
                    stack.extend(node.children().iter().rev().cloned());
                }
                subtree.push(id);
            }
            subtree
        })
        .collect()
}

fn params(base: &Model, live: &Model, rig: &Model, ours: &mut Model, out: &mut Merged) {
    for id in live.param_ids().to_vec() {
        let (Some(was), Some(now)) = (base.param(&id), live.param(&id)) else {
            continue;
        };
        let theirs = rig.param(&id).cloned();
        let item = id.to_string();
        if was.default != now.default {
            let ops = vec![EditOp::ParamSet {
                param: id.clone(),
                min: None,
                max: None,
                default: Some(now.default),
            }];
            let over = theirs.as_ref().is_some_and(|p| p.default != was.default);
            let covers = vec![Cover {
                kind: Some(DiffKind::Param),
                item: item.clone(),
                fields: &["default"],
            }];
            out.apply(
                ours,
                HandEditKind::ParamDefault,
                item.clone(),
                ops,
                over,
                covers,
            );
        }
        if (was.min, was.max) != (now.min, now.max) {
            let ops = vec![EditOp::ParamSet {
                param: id.clone(),
                min: Some(now.min),
                max: Some(now.max),
                default: None,
            }];
            let over = theirs
                .as_ref()
                .is_some_and(|p| (p.min, p.max) != (was.min, was.max));
            let covers = vec![Cover {
                kind: Some(DiffKind::Param),
                item: item.clone(),
                fields: &["min", "max"],
            }];
            out.apply(ours, HandEditKind::ParamRange, item, ops, over, covers);
        }
    }
}

fn deleted_node(base: &Model, subtree: &[NodeId], ours: &mut Model, out: &mut Merged) {
    let root = subtree[0].clone();
    let mut covers: Vec<Cover> = subtree
        .iter()
        .map(|id| Cover::whole(None, id.to_string()))
        .collect();
    covers.extend(
        bindings_on(base, subtree)
            .map(|b| Cover::whole(Some(DiffKind::Binding), key_label(b.key()))),
    );
    let ops = vec![EditOp::NodeDelete { node: root.clone() }];
    if ours.node(&root).is_none() {
        out.push(
            HandEditKind::NodeDeleted,
            root.to_string(),
            ops,
            false,
            covers,
            None,
        );
        return;
    }
    out.apply(
        ours,
        HandEditKind::NodeDeleted,
        root.to_string(),
        ops,
        false,
        covers,
    );
}

fn bindings_on<'a>(
    model: &'a Model,
    nodes: &'a [NodeId],
) -> impl Iterator<Item = &'a ModelBinding> {
    model.bindings().filter(move |b| nodes.contains(b.node()))
}

fn added_node(live: &Model, subtree: &[NodeId], ours: &mut Model, out: &mut Merged) {
    let root = &subtree[0];
    let mut ops = Vec::new();
    let mut textures = Vec::new();
    for id in subtree {
        let Some(node) = live.node(id) else { continue };
        let Some(parent) = node.parent() else {
            continue;
        };
        ops.push(EditOp::NodeAdd {
            parent: parent.clone(),
            kind: kind_arg(&node.kind),
            name: Some(node.properties.name.to_string()),
            node: id.clone(),
        });
        let mut patch = full_patch(node);
        if let ModelNodeKind::Part(part) = &node.kind
            && let Some(texture) = part.albedo()
        {
            if ours.texture(texture).is_some() {
                patch.texture = Some(Some(texture.clone()));
            } else if let Some(bytes) = live.texture(texture) {
                textures.push((texture.clone(), id.clone(), bytes.clone()));
            }
        }
        ops.push(EditOp::NodeSet {
            node: id.clone(),
            patch,
        });
        if let Some(mesh) = node.mesh() {
            ops.push(mesh_set(id, mesh));
        }
        for slot in live.slots(id).unwrap_or_default() {
            ops.push(EditOp::SlotAdd {
                node: id.clone(),
                slot: slot.id().clone(),
            });
            if let Some(vertex) = slot.vertex() {
                ops.push(EditOp::SlotFill {
                    edit: SlotFillArgs {
                        node: id.clone(),
                        slot: slot.id().clone(),
                        vertex,
                    },
                });
            }
        }
    }
    for id in subtree {
        let Some(node) = live.node(id) else { continue };
        if let ModelNodeKind::MotionResponse(response) = &node.kind {
            ops.push(EditOp::MotionResponseSet {
                node: id.clone(),
                response: response.clone(),
            });
        }
        for mask in masks(node) {
            ops.push(mask_add(id, mask));
        }
    }
    if let Some(index) = live
        .node(root)
        .and_then(ModelNode::parent)
        .and_then(|p| live.node(p))
        .and_then(|p| p.children().iter().position(|c| c == root))
    {
        ops.push(EditOp::NodeReorder {
            edit: NodeReorderArgs {
                node: root.clone(),
                index: index as u32,
            },
        });
    }
    let mut covers: Vec<Cover> = subtree
        .iter()
        .map(|id| Cover::whole(None, id.to_string()))
        .collect();
    for binding in bindings_on(live, subtree) {
        ops.extend(binding_ops(binding, false));
        covers.push(Cover::whole(
            Some(DiffKind::Binding),
            key_label(binding.key()),
        ));
    }
    let mut trial = ours.clone();
    let why = crate::edit::execute(&mut trial, ops.clone())
        .map_err(|e| e.to_string())
        .and_then(|_| {
            // A texture the new rig lacks goes on by its own Id; no batch op
            // carries bytes.
            for (texture, part, bytes) in textures {
                trial
                    .add_texture_with_id(texture, &part, bytes)
                    .map_err(|e| e.to_string())?;
            }
            Ok(())
        })
        .err();
    if why.is_none() {
        *ours = trial;
    }
    out.push(
        HandEditKind::NodeAdded,
        root.to_string(),
        ops,
        false,
        covers,
        why,
    );
}

fn node(
    id: &NodeId,
    was: &ModelNode,
    now: &ModelNode,
    rig: &Model,
    ours: &mut Model,
    out: &mut Merged,
) {
    let item = id.to_string();
    let mut field = |ours: &mut Model,
                     kind: HandEditKind,
                     diff: DiffKind,
                     fields: &'static [&'static str],
                     same: &dyn Fn(&ModelNode, &ModelNode) -> bool,
                     ops: &dyn Fn(&ModelNode) -> Vec<EditOp>| {
        if same(was, now) {
            return;
        }
        let covers = vec![Cover {
            kind: Some(diff),
            item: item.clone(),
            fields,
        }];
        let Some(theirs) = ours.node(id) else {
            out.push(kind, item.clone(), ops(now), false, covers, Some(gone(id)));
            return;
        };
        let over = rig.node(id).is_some_and(|made| !same(was, made));
        let ops = ops(theirs);
        out.apply(ours, kind, item.clone(), ops, over, covers);
    };
    let patched = |patch: fn(&ModelNode) -> NodePatch| {
        move |_: &ModelNode| {
            vec![EditOp::NodeSet {
                node: id.clone(),
                patch: patch(now),
            }]
        }
    };
    let category = if matches!(now.kind, ModelNodeKind::MotionResponse(_)) {
        DiffKind::MotionResponse
    } else {
        DiffKind::Node
    };
    field(
        ours,
        HandEditKind::DrawOrder,
        category,
        &["z_order"],
        &|a, b| a.properties.z_order == b.properties.z_order,
        &patched(|n| NodePatch {
            z_order: Some(n.properties.z_order),
            ..NodePatch::default()
        }),
    );
    field(
        ours,
        HandEditKind::Visibility,
        category,
        &["enabled"],
        &|a, b| a.properties.enabled == b.properties.enabled,
        &patched(|n| NodePatch {
            enabled: Some(n.properties.enabled),
            ..NodePatch::default()
        }),
    );
    field(
        ours,
        HandEditKind::Tint,
        category,
        &["tint"],
        &|a, b| look(a).map(|l| l.tint) == look(b).map(|l| l.tint),
        &patched(|n| NodePatch {
            tint: look(n).map(|l| l.tint),
            ..NodePatch::default()
        }),
    );
    field(
        ours,
        HandEditKind::Opacity,
        category,
        &["opacity"],
        &|a, b| look(a).map(|l| l.opacity) == look(b).map(|l| l.opacity),
        &patched(|n| NodePatch {
            opacity: look(n).map(|l| l.opacity),
            ..NodePatch::default()
        }),
    );
    field(
        ours,
        HandEditKind::Masks,
        category,
        &["masks"],
        &|a, b| masks(a) == masks(b),
        &|theirs| {
            let mut ops: Vec<EditOp> = (0..masks(theirs).len())
                .map(|_| EditOp::MaskDelete {
                    edit: MaskDeleteArgs {
                        node: id.clone(),
                        index: 0,
                    },
                })
                .collect();
            ops.extend(masks(now).iter().map(|m| mask_add(id, m)));
            ops
        },
    );
    field(
        ours,
        HandEditKind::MotionResponse,
        DiffKind::MotionResponse,
        &["period_s", "damping_ratio", "inputs", "output_param"],
        &|a, b| response(a) == response(b),
        &|_| {
            response(now)
                .map(|response| EditOp::MotionResponseSet {
                    node: id.clone(),
                    response: response.clone(),
                })
                .into_iter()
                .collect()
        },
    );
    field(
        ours,
        HandEditKind::NodeField,
        category,
        &[
            "name",
            "translation",
            "rotation",
            "scale",
            "lock_to_root",
            "blend_mode",
            "screen_tint",
            "mask_threshold",
            "propagate_meshgroup",
            "translate_children",
            "parent",
        ],
        &|a, b| other_fields(a) == other_fields(b) && a.parent() == b.parent(),
        &|theirs| {
            let mut ops = Vec::new();
            if other_fields(theirs) != other_fields(now) {
                ops.push(EditOp::NodeSet {
                    node: id.clone(),
                    patch: other_patch(now),
                });
            }
            if let Some(parent) = now.parent()
                && theirs.parent() != Some(parent)
            {
                ops.push(EditOp::NodeReparent {
                    edit: NodeReparentArgs {
                        node: id.clone(),
                        to: parent.clone(),
                    },
                });
            }
            ops
        },
    );
    if let (Some(was_mesh), Some(now_mesh)) = (was.mesh(), now.mesh())
        && was_mesh != now_mesh
    {
        let ops = vec![mesh_set(id, now_mesh)];
        let covers = vec![Cover::whole(Some(DiffKind::Mesh), item.clone())];
        match ours.node_mesh(id) {
            None => out.push(HandEditKind::Mesh, item, ops, false, covers, Some(gone(id))),
            Some(theirs) if theirs != was_mesh => out.push(
                HandEditKind::Mesh,
                item,
                ops,
                false,
                covers,
                Some(format!("the new rig meshes {id} anew")),
            ),
            Some(_) => out.apply(ours, HandEditKind::Mesh, item, ops, false, covers),
        }
    }
}

fn gone(id: &NodeId) -> String {
    format!("the new rig has no node {id}")
}

/// What a part or a composite draws with.
struct Look {
    opacity: f32,
    tint: [f32; 3],
}

const fn look(node: &ModelNode) -> Option<Look> {
    match &node.kind {
        ModelNodeKind::Part(p) => Some(Look {
            opacity: p.opacity,
            tint: p.tint,
        }),
        ModelNodeKind::Composite(c) => Some(Look {
            opacity: c.opacity,
            tint: c.tint,
        }),
        _ => None,
    }
}

fn masks(node: &ModelNode) -> &[ModelMask] {
    match &node.kind {
        ModelNodeKind::Part(p) => p.masks(),
        ModelNodeKind::Composite(c) => c.masks(),
        _ => &[],
    }
}

const fn response(node: &ModelNode) -> Option<&catchlight_core::MotionResponse> {
    match &node.kind {
        ModelNodeKind::MotionResponse(r) => Some(r),
        _ => None,
    }
}

fn mask_add(id: &NodeId, mask: &ModelMask) -> EditOp {
    EditOp::MaskAdd {
        edit: MaskAddArgs {
            node: id.clone(),
            source: mask.source().clone(),
            mode: mask.mode().into(),
        },
    }
}

/// The fields `node set` takes beyond draw order, visibility, tint and
/// opacity, as a patch that sets each.
fn other_patch(node: &ModelNode) -> NodePatch {
    let p = &node.properties;
    let mut patch = NodePatch {
        name: Some(p.name.to_string()),
        translate: Some(p.transform.translation),
        rotate: Some(p.transform.rotation),
        scale: Some(p.transform.scale),
        lock_to_root: Some(p.lock_to_root),
        ..NodePatch::default()
    };
    match &node.kind {
        ModelNodeKind::Part(part) => {
            patch.blend_mode = Some(part.blend_mode.into());
            patch.screen_tint = Some(part.screen_tint);
            patch.mask_threshold = Some(part.mask_threshold);
        }
        ModelNodeKind::Composite(c) => {
            patch.blend_mode = Some(c.blend_mode.into());
            patch.screen_tint = Some(c.screen_tint);
            patch.mask_threshold = Some(c.mask_threshold);
            patch.propagate_meshgroup = Some(c.propagate_meshgroup);
        }
        ModelNodeKind::MeshGroup(g) => patch.mg_translate_children = Some(g.translate_children),
        ModelNodeKind::Group | ModelNodeKind::MotionResponse(_) => {}
    }
    patch
}

fn other_fields(node: &ModelNode) -> String {
    format!("{:?}", other_patch(node))
}

/// Every field a node's patch takes, for a node added by hand.
fn full_patch(node: &ModelNode) -> NodePatch {
    NodePatch {
        z_order: Some(node.properties.z_order),
        enabled: Some(node.properties.enabled),
        tint: look(node).map(|l| l.tint),
        opacity: look(node).map(|l| l.opacity),
        ..other_patch(node)
    }
}

const fn kind_arg(kind: &ModelNodeKind) -> NodeKindArg {
    match kind {
        ModelNodeKind::Group => NodeKindArg::Group,
        ModelNodeKind::Part(_) => NodeKindArg::Part,
        ModelNodeKind::Composite(_) => NodeKindArg::Composite,
        ModelNodeKind::MeshGroup(_) => NodeKindArg::MeshGroup,
        ModelNodeKind::MotionResponse(_) => NodeKindArg::MotionResponse,
    }
}

fn mesh_set(id: &NodeId, mesh: &ClmMesh) -> EditOp {
    let pairs = |v: &[f32]| v.chunks_exact(2).map(|p| [p[0], p[1]]).collect();
    let indices: Vec<u32> = match &mesh.indices {
        ClmIndices::U16(v) => v.iter().copied().map(u32::from).collect(),
        ClmIndices::U32(v) => v.clone(),
    };
    EditOp::MeshSet {
        edit: MeshSetArgs {
            node: id.clone(),
            verts: pairs(&mesh.verts),
            uvs: pairs(&mesh.uvs),
            indices: indices
                .chunks_exact(3)
                .map(|t| [t[0], t[1], t[2]])
                .collect(),
            origin: mesh.origin,
            deform_mapping: None,
        },
    }
}

/// A binding's key as [`catchlight_diff::files`] names it.
pub fn key_label(key: &BindingKey) -> String {
    let params: Vec<&str> = key
        .params
        .iter()
        .map(catchlight_core::ParamId::as_str)
        .collect();
    format!(
        "[{}] {:?} {}",
        params.join(", "),
        key.node.as_str(),
        key.target.name()
    )
}

fn wire_params(key: &BindingKey) -> BindingParams {
    BindingParams {
        param: key.params.x().clone(),
        param_y: key.params.y().cloned(),
    }
}

/// The ops that make `binding` on a model, after deleting the one there
/// when `replace`.
fn binding_ops(binding: &ModelBinding, replace: bool) -> Vec<EditOp> {
    let key = binding.key();
    let (params, node, target) = (wire_params(key), key.node.clone(), key.target.into());
    let mut ops = Vec::new();
    if replace {
        ops.push(EditOp::BindingDelete {
            params: params.clone(),
            edit: BindingDeleteArgs {
                node: node.clone(),
                target,
            },
        });
    }
    ops.push(EditOp::BindingAdd {
        params: params.clone(),
        edit: BindingAddArgs {
            node: node.clone(),
            target,
            key_positions: Some(binding.key_positions().to_vec()),
        },
    });
    ops.push(EditOp::BindingInterpolationSet {
        params: params.clone(),
        edit: BindingInterpolationSetArgs {
            node: node.clone(),
            target,
            mode: binding.interpolate_mode().into(),
        },
    });
    let values = binding.values();
    let cells: Vec<BindingCellWrite> = match (values.scalar_cells(), values.deform_cells()) {
        (Some(cells), _) => cells
            .iter()
            .map(|c| BindingCellWrite {
                cell: [c.x, c.y],
                value: BindingCellValue::Scalar(c.value),
            })
            .collect(),
        (None, Some(cells)) => cells
            .iter()
            .map(|c| BindingCellWrite {
                cell: [c.x, c.y],
                value: BindingCellValue::Offsets(
                    c.value.chunks_exact(2).map(|p| [p[0], p[1]]).collect(),
                ),
            })
            .collect(),
        (None, None) => Vec::new(),
    };
    if !cells.is_empty() {
        ops.push(EditOp::BindingCellsSet {
            params,
            edit: BindingCellsSetArgs {
                node,
                target,
                cells,
            },
        });
    }
    ops
}

fn same_binding(a: &ModelBinding, b: &ModelBinding) -> bool {
    a.key_positions() == b.key_positions()
        && a.interpolate_mode() == b.interpolate_mode()
        && a.values() == b.values()
}

fn bindings(
    base: &Model,
    live: &Model,
    by_hand: &HashSet<&NodeId>,
    rig: &Model,
    ours: &mut Model,
    out: &mut Merged,
) {
    let keyed = |model: &Model| -> BTreeMap<String, BindingKey> {
        model
            .bindings()
            .filter(|b| !by_hand.contains(b.node()))
            .map(|b| (key_label(b.key()), b.key().clone()))
            .collect()
    };
    let (was, now) = (keyed(base), keyed(live));
    for (label, key) in &was {
        if now.contains_key(label) {
            continue;
        }
        let Some(binding) = base.binding(key) else {
            continue;
        };
        let ops = vec![binding_ops(binding, true).swap_remove(0)];
        let covers = vec![Cover::whole(Some(DiffKind::Binding), label.clone())];
        if ours.binding(key).is_none() {
            out.push(
                HandEditKind::BindingRemoved,
                label.clone(),
                ops,
                false,
                covers,
                None,
            );
        } else {
            out.apply(
                ours,
                HandEditKind::BindingRemoved,
                label.clone(),
                ops,
                false,
                covers,
            );
        }
    }
    for (label, key) in &now {
        let Some(held) = live.binding(key) else {
            continue;
        };
        let before = base.binding(key);
        if before.is_some_and(|b| same_binding(b, held)) {
            continue;
        }
        let theirs = ours.binding(key);
        let kind = match (before, key.target) {
            (None, _) => HandEditKind::BindingAdded,
            (Some(_), CoreTarget::Deform) => HandEditKind::DeformOffsets,
            (Some(_), CoreTarget::Scalar(_)) => HandEditKind::BindingRekeyed,
        };
        let over = match (before, rig.binding(key)) {
            (Some(b), Some(t)) => !same_binding(b, t),
            (None, Some(_)) | (Some(_), None) => true,
            (None, None) => false,
        };
        let ops = binding_ops(held, theirs.is_some());
        let covers = vec![Cover::whole(Some(DiffKind::Binding), label.clone())];
        if key.target == CoreTarget::Deform
            && ours.node_mesh(&key.node).map(|m| &m.verts)
                != live.node_mesh(&key.node).map(|m| &m.verts)
        {
            // The offsets fit only the mesh they were made on, so the batch
            // that redoes them puts that mesh back first.
            let mut redo: Vec<EditOp> = live
                .node_mesh(&key.node)
                .map(|mesh| mesh_set(&key.node, mesh))
                .into_iter()
                .collect();
            redo.extend(ops);
            let why = format!("the new rig meshes {} anew", key.node);
            out.push(kind, label.clone(), redo, false, covers, Some(why));
            continue;
        }
        out.apply(ours, kind, label.clone(), ops, over, covers);
    }
}

fn animations(base: &Model, live: &Model, ours: &mut Model, out: &mut Merged) {
    let clips = |model: &Model| -> BTreeMap<String, Clip> {
        model
            .extension::<Animations>()
            .ok()
            .map(|a| a.clips().map(|c| (c.name.clone(), c)).collect())
            .unwrap_or_default()
    };
    let (was, now, theirs) = (clips(base), clips(live), clips(ours));
    for name in was
        .keys()
        .chain(now.keys())
        .collect::<std::collections::BTreeSet<_>>()
    {
        let (before, held) = (was.get(name), now.get(name));
        if before == held {
            continue;
        }
        let covers = vec![Cover::whole(Some(DiffKind::Animation), name.clone())];
        let over = theirs.get(name) != before;
        let ops = match held {
            Some(clip) => match crate::official::reshape(clip) {
                Ok(clip) => vec![EditOp::ClipSet { clip }],
                Err(why) => {
                    let why = Some(why.to_string());
                    out.push(
                        HandEditKind::Animation,
                        name.clone(),
                        Vec::new(),
                        false,
                        covers,
                        why,
                    );
                    continue;
                }
            },
            None if !theirs.contains_key(name) => {
                let ops = vec![EditOp::ClipRemove { name: name.clone() }];
                out.push(
                    HandEditKind::Animation,
                    name.clone(),
                    ops,
                    false,
                    covers,
                    None,
                );
                continue;
            }
            None => vec![EditOp::ClipRemove { name: name.clone() }],
        };
        out.apply(
            ours,
            HandEditKind::Animation,
            name.clone(),
            ops,
            over,
            covers,
        );
    }
}

/// What was changed by hand from `base` to `live` that `merged` does not
/// hold, as [`catchlight_diff::files`] names it. A kept edit that one of
/// these answers for was not kept after all, and moves to `not_kept`; one
/// no edit answers for is added there as [`HandEditKind::Other`].
/// Textures, slots, extensions and tuning are left to the carry that keeps
/// them.
pub fn uncarried(base: &Model, live: &Model, merged: &Model, out: &mut Merged) {
    let file = |m: &Model| m.to_clm_file().ok();
    let (Some(a), Some(b), Some(c)) = (file(base), file(live), file(merged)) else {
        out.push(
            HandEditKind::Other,
            "model".to_owned(),
            Vec::new(),
            false,
            Vec::new(),
            Some("what was edited by hand could not be told".to_owned()),
        );
        return;
    };
    let by_hand = catchlight_diff::files(&a, &b);
    let still = catchlight_diff::files(&b, &c);
    for change in &by_hand.changes {
        if matches!(
            change.kind,
            DiffKind::Texture
                | DiffKind::Expression
                | DiffKind::Viseme
                | DiffKind::Extension
                | DiffKind::Tuning
                | DiffKind::Model
        ) {
            continue;
        }
        let Some(item) = change.item.as_deref() else {
            if change.what == What::Reordered
                && still
                    .changes
                    .iter()
                    .any(|c| c.kind == change.kind && c.what == What::Reordered)
            {
                let target = format!("the order of the {}s", change.kind.noun());
                out.push(
                    HandEditKind::Other,
                    target,
                    Vec::new(),
                    false,
                    Vec::new(),
                    Some("not kept".to_owned()),
                );
            }
            continue;
        };
        let Some(now) = still
            .changes
            .iter()
            .find(|c| c.kind == change.kind && c.item.as_deref() == Some(item))
        else {
            continue;
        };
        let whole = change.what != What::Changed || now.what != What::Changed;
        let fields: Vec<Option<&str>> = if whole {
            vec![None]
        } else {
            change
                .fields
                .iter()
                .map(|f| f.name.as_str())
                .filter(|f| now.fields.iter().any(|g| g.name == *f))
                .filter(|f| change.kind != DiffKind::Node || !matches!(*f, "albedo" | "slots"))
                .map(Some)
                .collect()
        };
        for field in fields {
            let answers = |found: &Found| {
                found.covers.iter().any(|c| match field {
                    Some(f) => c.answers(change.kind, item, Some(f)),
                    None => c.kind.is_none_or(|k| k == change.kind) && c.item == item,
                })
            };
            if let Some(at) = out.kept.iter().position(answers) {
                let mut found = out.kept.remove(at);
                found.edit.over_rig = false;
                found.edit.why = Some(format!(
                    "set, yet {} differs after the rig",
                    field.unwrap_or(item)
                ));
                out.not_kept.push(found);
                continue;
            }
            if out.not_kept.iter().any(answers) {
                continue;
            }
            let what = field.map_or_else(
                || format!("the {} {item}", change.kind.noun()),
                |f| format!("{f} of the {} {item}", change.kind.noun()),
            );
            out.push(
                HandEditKind::Other,
                item.to_owned(),
                Vec::new(),
                false,
                vec![Cover::whole(Some(change.kind), item)],
                Some(format!("no edit carries {what}")),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use catchlight_core::{ModelParam, Name, ParamId, ResponseInput, ResponseSource};
    use catchlight_editor_protocol::{
        BindingTarget, ClipData, ClipKeyframe, ClipLane, LaneInterpolation, MaskMode, WeldSetArgs,
    };

    use super::*;

    fn id(s: &str) -> NodeId {
        NodeId::new(s).unwrap()
    }

    fn p() -> ParamId {
        ParamId::new("p").unwrap()
    }

    fn run(model: &mut Model, ops: Vec<EditOp>) {
        crate::edit::execute(model, ops).unwrap();
    }

    fn part(node: &str, size: f32) -> Vec<EditOp> {
        vec![
            EditOp::NodeAdd {
                parent: id("root"),
                kind: NodeKindArg::Part,
                name: Some(node.to_owned()),
                node: id(node),
            },
            EditOp::MeshSet {
                edit: MeshSetArgs {
                    node: id(node),
                    verts: vec![[0.0, 0.0], [size, 0.0], [size, size], [0.0, size]],
                    uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                    indices: vec![[0, 1, 2], [0, 2, 3]],
                    origin: [0.0, 0.0],
                    deform_mapping: None,
                },
            },
        ]
    }

    fn cells(node: &str, target: BindingTarget, cells: Vec<BindingCellWrite>) -> EditOp {
        EditOp::BindingCellsSet {
            params: BindingParams::one(p()),
            edit: BindingCellsSetArgs {
                node: id(node),
                target,
                cells,
            },
        }
    }

    fn scalar(x: u32, value: f32) -> BindingCellWrite {
        BindingCellWrite {
            cell: [x, 0],
            value: BindingCellValue::Scalar(value),
        }
    }

    fn offsets(x: u32, by: f32) -> BindingCellWrite {
        BindingCellWrite {
            cell: [x, 0],
            value: BindingCellValue::Offsets(vec![[by, 0.0]; 4]),
        }
    }

    fn response(gain: f32) -> catchlight_core::MotionResponse {
        catchlight_core::MotionResponse {
            inputs: vec![ResponseInput {
                source: ResponseSource::PoseParam { param: p() },
                gain,
            }],
            period_s: 0.4,
            damping_ratio: 0.5,
            output_param: None,
        }
    }

    /// What a rig makes: parts `a`, `b`, `c` and `d`, a param `p`, a motion
    /// response `motion` and bindings on `a` and `b`.
    fn rig() -> Model {
        let mut model = Model::new();
        model
            .add_param_with_id(
                p(),
                ModelParam {
                    name: Name::truncated("p"),
                    min: 0.0,
                    max: 1.0,
                    default: 0.0,
                },
            )
            .unwrap();
        for node in ["a", "b", "c", "d"] {
            run(&mut model, part(node, 10.0));
        }
        run(
            &mut model,
            vec![
                EditOp::NodeAdd {
                    parent: id("root"),
                    kind: NodeKindArg::MotionResponse,
                    name: None,
                    node: id("motion"),
                },
                EditOp::MotionResponseSet {
                    node: id("motion"),
                    response: response(1.0),
                },
                cells(
                    "a",
                    BindingTarget::ZOrder,
                    vec![scalar(0, 0.0), scalar(1, 1.0)],
                ),
                cells("b", BindingTarget::Deform, vec![offsets(1, 2.0)]),
                cells("b", BindingTarget::ZOrder, vec![scalar(1, 3.0)]),
            ],
        );
        model
    }

    fn set(node: &str, patch: NodePatch) -> EditOp {
        EditOp::NodeSet {
            node: id(node),
            patch,
        }
    }

    fn kinds(found: &[Found]) -> Vec<(HandEditKind, String)> {
        found
            .iter()
            .map(|f| (f.edit.kind, f.edit.target.clone()))
            .collect()
    }

    /// `a` edited by every op of `ops`, compared item by item: what still
    /// differs, but for order.
    fn differs(a: &Model, b: &Model) -> Vec<String> {
        let diff = catchlight_diff::files(&a.to_clm_file().unwrap(), &b.to_clm_file().unwrap());
        diff.changes
            .iter()
            .filter(|c| c.what != What::Reordered)
            .map(|c| format!("{:?} {:?} {:?}", c.kind, c.item, c.fields))
            .collect()
    }

    #[test]
    fn every_kind_of_hand_edit_is_set_on_the_new_rig() {
        let base = rig();
        let mut live = base.clone();
        let clip = ClipData {
            name: "wave".to_owned(),
            timestep: 0.1,
            length: 10,
            lead_in: None,
            lead_out: None,
            lanes: vec![ClipLane {
                param: Some(p()),
                control: None,
                expression: None,
                viseme: None,
                interpolation: LaneInterpolation::Linear,
                keyframes: vec![ClipKeyframe {
                    frame: 0,
                    value: 0.2,
                }],
            }],
        };
        run(
            &mut live,
            vec![
                set(
                    "a",
                    NodePatch {
                        z_order: Some(4.0),
                        tint: Some([0.5, 0.4, 0.3]),
                        opacity: Some(0.5),
                        translate: Some([1.0, 2.0, 0.0]),
                        ..NodePatch::default()
                    },
                ),
                set(
                    "b",
                    NodePatch {
                        enabled: Some(false),
                        ..NodePatch::default()
                    },
                ),
                EditOp::MaskAdd {
                    edit: MaskAddArgs {
                        node: id("a"),
                        source: id("b"),
                        mode: MaskMode::Dodge,
                    },
                },
                EditOp::MotionResponseSet {
                    node: id("motion"),
                    response: response(1.8),
                },
                EditOp::ParamSet {
                    param: p(),
                    min: None,
                    max: Some(2.0),
                    default: Some(0.5),
                },
                cells("a", BindingTarget::Opacity, vec![scalar(1, 0.0)]),
                EditOp::BindingDelete {
                    params: BindingParams::one(p()),
                    edit: BindingDeleteArgs {
                        node: id("b"),
                        target: BindingTarget::ZOrder,
                    },
                },
                cells("a", BindingTarget::ZOrder, vec![scalar(1, 7.0)]),
                cells("b", BindingTarget::Deform, vec![offsets(1, 5.0)]),
                EditOp::NodeDelete { node: id("c") },
                EditOp::ClipSet { clip },
            ],
        );
        live.duplicate_subtree_as(
            &id("a"),
            Some(id("a-copy")),
            &mut catchlight_core::SeededHex::new(1),
        )
        .unwrap();
        run(
            &mut live,
            vec![set(
                "a-copy",
                NodePatch {
                    z_order: Some(9.0),
                    ..NodePatch::default()
                },
            )],
        );
        let mut moved = part("d", 10.0).swap_remove(1);
        if let EditOp::MeshSet { edit } = &mut moved {
            edit.verts[2] = [12.0, 12.0];
        }
        run(&mut live, vec![moved]);

        // The new rig moved `d` on its own; nothing edited by hand.
        let mut ours = base.clone();
        let rigs_own = set(
            "d",
            NodePatch {
                translate: Some([0.0, 5.0, 0.0]),
                ..NodePatch::default()
            },
        );
        run(&mut ours, vec![rigs_own.clone()]);

        let mut merged = merge(&base, &live, &mut ours);
        uncarried(&base, &live, &ours, &mut merged);
        assert!(merged.not_kept.is_empty(), "{:?}", kinds(&merged.not_kept));
        let kept = kinds(&merged.kept);
        for (kind, target) in [
            (HandEditKind::DrawOrder, "a"),
            (HandEditKind::Tint, "a"),
            (HandEditKind::Opacity, "a"),
            (HandEditKind::Visibility, "b"),
            (HandEditKind::Masks, "a"),
            (HandEditKind::MotionResponse, "motion"),
            (HandEditKind::NodeField, "a"),
            (HandEditKind::ParamDefault, "p"),
            (HandEditKind::ParamRange, "p"),
            (HandEditKind::BindingAdded, "[p] \"a\" opacity"),
            (HandEditKind::BindingRemoved, "[p] \"b\" z_order"),
            (HandEditKind::BindingRekeyed, "[p] \"a\" z_order"),
            (HandEditKind::DeformOffsets, "[p] \"b\" deform"),
            (HandEditKind::NodeAdded, "a-copy"),
            (HandEditKind::NodeDeleted, "c"),
            (HandEditKind::Animation, "wave"),
            (HandEditKind::Mesh, "d"),
        ] {
            assert!(
                kept.contains(&(kind, target.to_owned())),
                "{kind:?} {target} in {kept:?}"
            );
        }
        assert!(merged.kept.iter().all(|f| !f.edit.over_rig));

        let mut expected = live.clone();
        run(&mut expected, vec![rigs_own]);
        assert_eq!(differs(&expected, &ours), Vec::<String>::new());
    }

    #[test]
    fn a_hand_edit_wins_over_the_rigs_own_change_and_says_so() {
        let base = rig();
        let mut live = base.clone();
        run(
            &mut live,
            vec![set(
                "a",
                NodePatch {
                    z_order: Some(2.0),
                    ..NodePatch::default()
                },
            )],
        );
        let mut ours = base.clone();
        run(
            &mut ours,
            vec![set(
                "a",
                NodePatch {
                    z_order: Some(5.0),
                    ..NodePatch::default()
                },
            )],
        );
        let merged = merge(&base, &live, &mut ours);
        assert_eq!(ours.node(&id("a")).unwrap().properties.z_order, 2.0);
        let [found] = merged.kept.as_slice() else {
            panic!("{:?}", kinds(&merged.kept));
        };
        assert_eq!(found.edit.kind, HandEditKind::DrawOrder);
        assert!(found.edit.over_rig);
    }

    #[test]
    fn a_mesh_kept_by_hand_is_not_told_as_the_rigs_change_to_its_offsets() {
        let base = rig();
        let mut live = base.clone();
        let mut moved = part("b", 10.0).swap_remove(1);
        if let EditOp::MeshSet { edit } = &mut moved {
            edit.verts[2] = [12.0, 12.0];
        }
        run(
            &mut live,
            vec![
                moved,
                cells("b", BindingTarget::Deform, vec![offsets(1, 5.0)]),
            ],
        );
        let mut ours = base.clone();
        let merged = merge(&base, &live, &mut ours);
        assert!(merged.not_kept.is_empty(), "{:?}", kinds(&merged.not_kept));
        assert!(
            merged.kept.iter().all(|f| !f.edit.over_rig),
            "{:?}",
            kinds(&merged.kept)
        );
        assert_eq!(differs(&live, &ours), Vec::<String>::new());
    }

    #[test]
    fn offsets_on_a_mesh_the_rig_redid_are_not_kept_and_their_edit_redoes_them() {
        let base = rig();
        let mut live = base.clone();
        run(
            &mut live,
            vec![cells("b", BindingTarget::Deform, vec![offsets(1, 5.0)])],
        );
        let mut ours = base.clone();
        let mut remeshed = part("b", 10.0).swap_remove(1);
        if let EditOp::MeshSet { edit } = &mut remeshed {
            edit.verts.push([5.0, 12.0]);
            edit.uvs.push([0.5, 1.0]);
            edit.indices.push([2, 4, 3]);
        }
        run(&mut ours, vec![remeshed]);
        let mut merged = merge(&base, &live, &mut ours);
        uncarried(&base, &live, &ours, &mut merged);
        assert!(merged.kept.is_empty(), "{:?}", kinds(&merged.kept));
        let [found] = merged.not_kept.as_slice() else {
            panic!("{:?}", kinds(&merged.not_kept));
        };
        assert_eq!(found.edit.kind, HandEditKind::DeformOffsets);
        assert!(
            found
                .edit
                .why
                .as_deref()
                .is_some_and(|w| w.contains("anew"))
        );

        // Piped to `edit`, the batch applies and puts the offsets back.
        let batch: Vec<EditOp> =
            serde_json::from_str(&serde_json::to_string(&found.edit.edit).unwrap()).unwrap();
        crate::edit::execute(&mut ours, batch).unwrap();
        let key = BindingKey::new(p(), id("b"), CoreTarget::Deform);
        assert!(same_binding(
            ours.binding(&key).unwrap(),
            live.binding(&key).unwrap()
        ));
    }

    #[test]
    fn what_no_edit_carries_is_listed_as_not_kept() {
        let base = rig();
        let mut live = base.clone();
        run(
            &mut live,
            vec![EditOp::WeldSet {
                edit: WeldSetArgs {
                    a: id("a"),
                    b: id("b"),
                    pairs: Vec::new(),
                },
            }],
        );
        let mut ours = base.clone();
        let mut merged = merge(&base, &live, &mut ours);
        uncarried(&base, &live, &ours, &mut merged);
        assert!(merged.kept.is_empty());
        assert_eq!(
            kinds(&merged.not_kept),
            [(HandEditKind::Other, "a <-> b".to_owned())]
        );
    }
}
