//! `model_get`'s lighter forms: one node's subtree, and meshes and deform
//! cells summarized by their counts.

use std::collections::HashSet;

use catchlight_core::NodeId;
use catchlight_core::formats::clm::ClmStructure;
use serde_json::{Value, json};

/// Leaves `node` and what lies under it, the bindings that drive them and
/// the welds between them. Nodes are topological, so a parent comes before
/// its children.
pub(super) fn keep_subtree(structure: &mut ClmStructure, node: &NodeId) {
    let mut kept: HashSet<NodeId> = HashSet::new();
    structure.nodes.retain(|n| {
        let inside = &n.id == node || n.parent.as_ref().is_some_and(|p| kept.contains(p));
        if inside {
            kept.insert(n.id.clone());
        }
        inside
    });
    structure.bindings.retain(|b| kept.contains(&b.node));
    structure
        .welds
        .retain(|w| kept.contains(&w.a) && kept.contains(&w.b));
}

/// Each mesh as its vertex and triangle counts and origin, and each deform
/// cell as its vertex count.
pub(super) fn summarize(structure: &mut Value) {
    if let Some(nodes) = structure.get_mut("nodes").and_then(Value::as_array_mut) {
        for node in nodes {
            let Some(kind) = node.get_mut("kind").and_then(Value::as_object_mut) else {
                continue;
            };
            for (_, body) in kind.iter_mut() {
                if let Some(mesh) = body.get_mut("mesh") {
                    *mesh = mesh_counts(mesh);
                }
            }
        }
    }
    if let Some(bindings) = structure.get_mut("bindings").and_then(Value::as_array_mut) {
        for binding in bindings {
            let Some(cells) = binding
                .pointer_mut("/values/Deform/cells")
                .and_then(Value::as_array_mut)
            else {
                continue;
            };
            for cell in cells {
                if let Some(value) = cell.get_mut("value") {
                    let floats = value.as_array().map_or(0, Vec::len);
                    *value = json!({ "vertices": floats / 2 });
                }
            }
        }
    }
}

fn mesh_counts(mesh: &Value) -> Value {
    let floats = |key: &str| mesh.get(key).and_then(Value::as_array).map_or(0, Vec::len);
    let indices = mesh
        .get("indices")
        .and_then(Value::as_object)
        .and_then(|tagged| tagged.values().next())
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    json!({
        "vertices": floats("verts") / 2,
        "triangles": indices / 3,
        "origin": mesh.get("origin").cloned().unwrap_or(Value::Null),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_keeps_counts_and_drops_the_arrays() {
        let mut structure = json!({
            "nodes": [
                {"id": "root", "kind": "Group"},
                {"id": "face", "kind": {"Part": {
                    "mesh": {"verts": [0, 0, 1, 0, 0, 1], "uvs": [0, 0, 1, 0, 0, 1],
                             "indices": {"U16": [0, 1, 2]}, "origin": [0.5, 0.5]},
                    "opacity": 1.0
                }}},
            ],
            "bindings": [
                {"node": "face", "values": {"Deform": {"cells": [
                    {"x": 0, "y": 0, "value": [1, 2, 3, 4, 5, 6]}
                ]}}},
                {"node": "face", "values": {"Opacity": {"cells": [
                    {"x": 0, "y": 0, "value": 0.5}
                ]}}},
            ],
        });
        summarize(&mut structure);
        assert_eq!(
            structure.pointer("/nodes/1/kind/Part/mesh"),
            Some(&json!({"vertices": 3, "triangles": 1, "origin": [0.5, 0.5]}))
        );
        assert_eq!(
            structure.pointer("/nodes/1/kind/Part/opacity"),
            Some(&json!(1.0))
        );
        assert_eq!(
            structure.pointer("/bindings/0/values/Deform/cells/0/value"),
            Some(&json!({"vertices": 3}))
        );
        assert_eq!(
            structure.pointer("/bindings/1/values/Opacity/cells/0/value"),
            Some(&json!(0.5))
        );
        let bytes = serde_json::to_vec(&structure).unwrap();
        let refused = crate::ops::clm_file_from_json(&bytes, &[], Vec::new(), Vec::new());
        let why = refused.unwrap_err().to_string();
        assert!(why.contains("structure get --detail"), "{why}");
    }
}
