//! Reads a format-5 structure as a current one. Format 5 had a `Spine` node
//! kind, `{joints, targets}`, which this version does not: each spine is
//! removed and its children take its place under its parent, carrying what
//! they inherited from it.

use ciborium::Value;
use glam::EulerRot;
use serde::{Deserialize, Serialize};

use super::{ClmError, ClmStructure, ClmTransform, MigrationWarning};
use crate::components::Transform;
use crate::id::{NodeId, ParamId};

pub(super) const VERSION: u16 = 5;

/// The fields every node kind shares, with the defaults [`super::ClmNode`]
/// gives an absent key.
#[derive(Deserialize, Serialize)]
struct Head {
    id: NodeId,
    #[serde(default)]
    parent: Option<NodeId>,
    #[serde(default)]
    name: String,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    z_order: f32,
    #[serde(default)]
    transform: ClmTransform,
    #[serde(default)]
    lock_to_root: bool,
}

const HEAD_KEYS: [&str; 7] = [
    "id",
    "parent",
    "name",
    "enabled",
    "z_order",
    "transform",
    "lock_to_root",
];

const fn default_true() -> bool {
    true
}

/// Decoded only to hold a spine to the shape format 5 gave it.
#[derive(Deserialize)]
struct Spine {
    #[serde(rename = "joints")]
    _joints: Vec<[f32; 2]>,
    #[serde(default, rename = "targets")]
    _targets: Vec<Option<ParamId>>,
}

struct Removed {
    spine: Head,
    children: usize,
    inexact: Vec<(String, NodeId)>,
}

/// The caller charges the section before this allocates.
pub(super) fn structure(section: &[u8]) -> Result<(ClmStructure, Vec<MigrationWarning>), ClmError> {
    let mut doc: Value = super::cbor_from_slice(section)?;
    let warnings = remove_spines(&mut doc)?;
    let mut bytes = Vec::with_capacity(section.len());
    ciborium::into_writer(&doc, &mut bytes).map_err(ClmError::Encode)?;
    drop(doc);
    Ok((super::cbor_from_slice(&bytes)?, warnings))
}

fn remove_spines(doc: &mut Value) -> Result<Vec<MigrationWarning>, ClmError> {
    let Value::Map(entries) = doc else {
        return Ok(Vec::new());
    };
    let mut removed = Vec::new();
    if let Some(Value::Array(nodes)) = entry_mut(entries, "nodes") {
        let mut i = 0;
        while i < nodes.len() {
            let Some(payload) = spine_payload(&nodes[i]) else {
                i += 1;
                continue;
            };
            payload.deserialized::<Spine>().map_err(semantic)?;
            let spine = head(&nodes[i])?;
            nodes.remove(i);
            let mut adopted = Vec::new();
            let mut before = 0;
            let mut k = 0;
            while k < nodes.len() {
                if parent_of(&nodes[k]) == Some(spine.id.as_str()) {
                    before += usize::from(k < i);
                    adopted.push(nodes.remove(k));
                } else {
                    k += 1;
                }
            }
            let at = i - before;
            let mut inexact = Vec::new();
            let children = adopted.len();
            for (n, mut child) in adopted.into_iter().enumerate() {
                let mut placed = head(&child)?;
                if !adopt(&mut placed, &spine) {
                    inexact.push((placed.name.clone(), placed.id.clone()));
                }
                write_head(&mut child, &placed)?;
                nodes.insert(at + n, child);
            }
            removed.push(Removed {
                spine,
                children,
                inexact,
            });
            // An adopted child may itself be a spine.
            i = at;
        }
    }
    if removed.is_empty() {
        return Ok(Vec::new());
    }

    let mut dropped = vec![0usize; removed.len()];
    if let Some(Value::Array(bindings)) = entry_mut(entries, "bindings") {
        bindings.retain(|binding| {
            let target = text(binding, "node");
            match removed
                .iter()
                .position(|r| Some(r.spine.id.as_str()) == target)
            {
                Some(r) => {
                    dropped[r] += 1;
                    false
                }
                None => true,
            }
        });
    }
    let names: Vec<Option<String>> = removed
        .iter()
        .map(|r| {
            let parent = r.spine.parent.as_ref()?;
            match entry(entries, "nodes") {
                Some(Value::Array(nodes)) => nodes
                    .iter()
                    .find(|n| text(n, "id") == Some(parent.as_str()))
                    .map(|n| text(n, "name").unwrap_or_default().to_owned()),
                _ => None,
            }
        })
        .collect();
    Ok(removed
        .into_iter()
        .zip(dropped)
        .zip(names)
        .map(|((r, dropped), parent_name)| warning(&r, dropped, parent_name.as_deref()))
        .collect())
}

/// Whether the child's placement is the one it had under the spine.
fn adopt(child: &mut Head, spine: &Head) -> bool {
    child.parent.clone_from(&spine.parent);
    child.z_order += spine.z_order;
    child.enabled &= spine.enabled;
    if child.lock_to_root {
        return true;
    }
    child.lock_to_root = spine.lock_to_root;
    compose(&spine.transform, &mut child.transform)
}

fn compose(parent: &ClmTransform, child: &mut ClmTransform) -> bool {
    if parent.rotation == [0.0; 3] && parent.scale == [1.0, 1.0] {
        for (c, p) in child.translation.iter_mut().zip(parent.translation) {
            *c += p;
        }
        return true;
    }
    let product = Transform::from(parent).to_matrix() * Transform::from(&*child).to_matrix();
    let (scale, rotation, translation) = product.to_scale_rotation_translation();
    let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
    *child = ClmTransform {
        translation: translation.to_array(),
        rotation: [x, y, z],
        scale: [scale.x, scale.y],
    };
    let largest = product
        .to_cols_array()
        .iter()
        .fold(1.0f32, |m, v| m.max(v.abs()));
    Transform::from(&*child)
        .to_matrix()
        .abs_diff_eq(product, 1e-4 * largest)
}

fn warning(removed: &Removed, dropped: usize, parent_name: Option<&str>) -> MigrationWarning {
    let spine = &removed.spine;
    let mut message = format!(
        "Removed spine {:?} ({}): this version of Catchlight has no spine nodes",
        spine.name, spine.id
    );
    match removed.children {
        0 => message.push_str(". Nothing was beneath it, so the model looks and moves as before."),
        n => {
            message.push_str(", so the art beneath it no longer bends.");
            let place = match (&spine.parent, parent_name) {
                (None, _) => "the top of the model".to_owned(),
                (Some(id), Some(name)) => format!("{name:?} ({id})"),
                (Some(id), None) => id.to_string(),
            };
            let children = if n == 1 { "child" } else { "children" };
            message.push_str(&format!(
                " Its {n} {children} moved to {place} in its place."
            ));
        }
    }
    match dropped {
        0 => message.push_str(" No bindings were on it."),
        1 => message.push_str(" 1 binding on it was dropped."),
        n => message.push_str(&format!(" {n} bindings on it were dropped.")),
    }
    if !spine.enabled && removed.children > 0 {
        message.push_str(" It was disabled, so its children are now disabled.");
    }
    if !removed.inexact.is_empty() {
        let nodes: Vec<String> = removed
            .inexact
            .iter()
            .map(|(name, id)| format!("{name:?} ({id})"))
            .collect();
        let (its, placed) = if nodes.len() == 1 {
            ("its", "it was")
        } else {
            ("their", "they were")
        };
        message.push_str(&format!(
            " {} could not keep {its} exact placement, because the spine's rotation and uneven \
             scale combine into a skew; {placed} placed as close as possible.",
            nodes.join(", ")
        ));
    }
    MigrationWarning {
        node: spine.id.clone(),
        message,
    }
}

fn entry<'a>(map: &'a [(Value, Value)], key: &str) -> Option<&'a Value> {
    map.iter()
        .find(|(k, _)| k.as_text() == Some(key))
        .map(|(_, v)| v)
}

fn entry_mut<'a>(map: &'a mut [(Value, Value)], key: &str) -> Option<&'a mut Value> {
    map.iter_mut()
        .find(|(k, _)| k.as_text() == Some(key))
        .map(|(_, v)| v)
}

fn text<'a>(node: &'a Value, key: &str) -> Option<&'a str> {
    entry(node.as_map()?, key)?.as_text()
}

fn parent_of(node: &Value) -> Option<&str> {
    text(node, "parent")
}

fn spine_payload(node: &Value) -> Option<&Value> {
    match entry(node.as_map()?, "kind")?.as_map()?.as_slice() {
        [(tag, payload)] if tag.as_text() == Some("Spine") => Some(payload),
        _ => None,
    }
}

fn head(node: &Value) -> Result<Head, ClmError> {
    let fields = node
        .as_map()
        .map(|map| {
            map.iter()
                .filter(|(k, _)| k.as_text().is_some_and(|k| HEAD_KEYS.contains(&k)))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    Value::Map(fields).deserialized().map_err(semantic)
}

fn write_head(node: &mut Value, head: &Head) -> Result<(), ClmError> {
    let Value::Map(fields) = Value::serialized(head).map_err(semantic)? else {
        return Ok(());
    };
    let Value::Map(map) = node else {
        return Ok(());
    };
    for (key, value) in fields {
        match map.iter_mut().find(|(k, _)| *k == key) {
            Some((_, slot)) => *slot = value,
            None => map.push((key, value)),
        }
    }
    Ok(())
}

fn semantic(error: impl std::fmt::Display) -> ClmError {
    ClmError::Decode(ciborium::de::Error::Semantic(None, error.to_string()))
}
