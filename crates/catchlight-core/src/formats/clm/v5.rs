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

/// A message names at most this many nodes, then says how many more.
const NAMED: usize = 3;
/// A name or an Id is cut to this many characters in a message.
const CLIPPED: usize = 40;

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
    /// As it was when removed, so its parent is the nearest node that stays.
    spine: Head,
    /// As the file had it, before an outer spine passed its own on.
    disabled: bool,
    /// Something other than a spine was beneath it.
    art: bool,
    dropped: usize,
}

/// What the spines held in the tree as the file had it.
struct Held {
    art: Vec<String>,
    disabled: Vec<String>,
    /// Nodes other than spines whose parent was a spine.
    moved: usize,
}

fn held(nodes: &[Value]) -> Held {
    let spines: Vec<_> = nodes
        .iter()
        .filter(|n| spine_payload(n).is_some())
        .filter_map(|n| {
            let enabled = n
                .as_map()
                .and_then(|m| entry(m, "enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            Some((text(n, "id")?, parent_of(n), enabled))
        })
        .collect();
    let spine = |id: &str| spines.iter().find(|(spine, ..)| *spine == id);
    let mut art = Vec::new();
    let mut moved = 0;
    for node in nodes.iter().filter(|n| spine_payload(n).is_none()) {
        let mut up = parent_of(node);
        moved += usize::from(up.and_then(spine).is_some());
        // Spines above the first node that is not a spine are marked from that
        // node, and those above a marked spine were marked with it, so each
        // spine is walked once and a cycle ends.
        while let Some((id, parent, _)) = up.and_then(spine) {
            if art.iter().any(|marked| marked == id) {
                break;
            }
            art.push((*id).to_owned());
            up = *parent;
        }
    }
    let disabled = spines
        .iter()
        .filter(|(.., enabled)| !enabled)
        .map(|(id, ..)| (*id).to_owned())
        .collect();
    Held {
        art,
        disabled,
        moved,
    }
}

/// The caller charges the section before this allocates.
#[cfg_attr(target_family = "wasm", inline)]
pub(super) fn structure(section: &[u8]) -> Result<(ClmStructure, Vec<MigrationWarning>), ClmError> {
    let mut doc: Value = super::cbor_from_slice(section)?;
    let warnings = remove_spines(&mut doc)?;
    // Written out again, to be read the one way every structure is: reading it
    // from the `Value` would compile all of that a second time.
    let mut current = Vec::with_capacity(section.len());
    super::cbor_into(&doc, &mut current)?;
    Ok((super::cbor_from_slice(&current)?, warnings))
}

#[cfg_attr(target_family = "wasm", inline)]
fn remove_spines(doc: &mut Value) -> Result<Vec<MigrationWarning>, ClmError> {
    let Value::Map(entries) = doc else {
        return Ok(Vec::new());
    };
    let mut removed = Vec::new();
    let mut inexact = Vec::new();
    let mut moved = 0;
    if let Some(Value::Array(nodes)) = entry_mut(entries, "nodes") {
        let held = held(nodes);
        moved = held.moved;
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
            for (n, mut child) in adopted.into_iter().enumerate() {
                let mut placed = head(&child)?;
                if !adopt(&mut placed, &spine) {
                    inexact.push((label(&placed.name, &placed.id), placed.id.clone()));
                }
                write_head(&mut child, &placed)?;
                nodes.insert(at + n, child);
            }
            removed.push(Removed {
                disabled: held.disabled.iter().any(|id| id == spine.id.as_str()),
                art: held.art.iter().any(|id| id == spine.id.as_str()),
                spine,
                dropped: 0,
            });
            // An adopted child may itself be a spine.
            i = at;
        }
    }
    if removed.is_empty() {
        return Ok(Vec::new());
    }

    if let Some(Value::Array(bindings)) = entry_mut(entries, "bindings") {
        bindings.retain(|binding| {
            let target = text(binding, "node");
            match removed
                .iter_mut()
                .find(|r| Some(r.spine.id.as_str()) == target)
            {
                Some(r) => {
                    r.dropped += 1;
                    false
                }
                None => true,
            }
        });
    }
    let mut bent = removed.iter().filter(|r| r.art);
    let place = match (bent.next(), bent.next()) {
        (Some(only), None) => Some(match &only.spine.parent {
            None => "the top of the model".to_owned(),
            Some(parent) => {
                let name = match entry(entries, "nodes") {
                    Some(Value::Array(nodes)) => nodes
                        .iter()
                        .find(|n| text(n, "id") == Some(parent.as_str()))
                        .and_then(|n| text(n, "name")),
                    _ => None,
                };
                label(name.unwrap_or_default(), parent)
            }
        }),
        _ => None,
    };
    Ok(warnings(&removed, moved, place, inexact))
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

/// One warning per kind of change, so their number and length stay bounded
/// however many spines the file had; `nodes` carries the complete list.
fn warnings(
    removed: &[Removed],
    moved: usize,
    place: Option<String>,
    inexact: Vec<(String, NodeId)>,
) -> Vec<MigrationWarning> {
    let ids = |spines: &[&Removed]| spines.iter().map(|r| r.spine.id.clone()).collect();
    let mut out = Vec::new();

    let all: Vec<&Removed> = removed.iter().collect();
    let mut message = format!(
        "Removed {}: this version of Catchlight has no spine nodes.",
        spines(&all)
    );
    if !all.iter().any(|r| r.art) {
        let them = if all.len() == 1 { "it" } else { "them" };
        message.push_str(&format!(
            " Nothing was beneath {them}, so the model looks and moves as before."
        ));
    }
    out.push(MigrationWarning {
        nodes: ids(&all),
        message,
    });

    let bent: Vec<&Removed> = removed.iter().filter(|r| r.art).collect();
    if !bent.is_empty() {
        let children = if moved == 1 { "child" } else { "children" };
        let message = match place {
            Some(place) => format!(
                "The art beneath {} no longer bends. Its {moved} {children} moved up to {place} \
                 in its place.",
                spines(&bent)
            ),
            None if moved == 1 => format!(
                "The art beneath {}, no longer bends. The 1 node directly beneath them moved up \
                 to its nearest ancestor that remains.",
                spines(&bent)
            ),
            None => format!(
                "The art beneath {}, no longer bends. The {moved} nodes directly beneath them \
                 moved up, each to its nearest ancestor that remains.",
                spines(&bent)
            ),
        };
        out.push(MigrationWarning {
            nodes: ids(&bent),
            message,
        });
    }

    let bound: Vec<&Removed> = removed.iter().filter(|r| r.dropped > 0).collect();
    if !bound.is_empty() {
        let total: usize = bound.iter().map(|r| r.dropped).sum();
        let (bindings, their) = if total == 1 {
            ("binding", "its")
        } else {
            ("bindings", "their")
        };
        out.push(MigrationWarning {
            nodes: ids(&bound),
            message: format!(
                "Dropped {total} {bindings} on {}; {their} params stay in the model.",
                spines(&bound)
            ),
        });
    }

    if !inexact.is_empty() {
        let (its, placed) = if inexact.len() == 1 {
            ("its", "it was")
        } else {
            ("their", "they were")
        };
        let count = inexact.len();
        let (labels, nodes): (Vec<String>, Vec<NodeId>) = inexact.into_iter().unzip();
        out.push(MigrationWarning {
            nodes,
            message: format!(
                "{} could not keep {its} exact placement, because a removed spine's rotation \
                 and uneven scale combine into a skew; {placed} placed as close as possible.",
                list(labels, count)
            ),
        });
    }

    let off: Vec<&Removed> = removed.iter().filter(|r| r.disabled && r.art).collect();
    if !off.is_empty() {
        let message = match off.as_slice() {
            [only] => format!(
                "Spine {} was disabled, so its children are now disabled.",
                label(&only.spine.name, &only.spine.id)
            ),
            _ => format!(
                "{}, were disabled, so their children are now disabled.",
                spines(&off)
            ),
        };
        out.push(MigrationWarning {
            nodes: ids(&off),
            message,
        });
    }
    out
}

/// `spine "Hair" (hair)`, or `3 spines, "A" (a), "B" (b) and "C" (c)`.
fn spines(removed: &[&Removed]) -> String {
    let labels = removed.iter().map(|r| label(&r.spine.name, &r.spine.id));
    match removed.len() {
        1 => format!("spine {}", list(labels, 1)),
        n => format!("{n} spines, {}", list(labels, n)),
    }
}

/// The first few, then how many more.
fn list(labels: impl IntoIterator<Item = String>, count: usize) -> String {
    let shown: Vec<String> = labels.into_iter().take(NAMED).collect();
    let more = count - shown.len();
    match (shown.as_slice(), more) {
        ([only], 0) => only.clone(),
        ([init @ .., last], 0) => format!("{} and {last}", init.join(", ")),
        (all, more) => format!("{} and {more} more", all.join(", ")),
    }
}

fn label(name: &str, id: &NodeId) -> String {
    let id = clip(id.as_str());
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    if name.is_empty() {
        return id;
    }
    format!("\"{}\" ({id})", clip(&name))
}

fn clip(text: &str) -> String {
    match text.char_indices().nth(CLIPPED) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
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

#[cfg_attr(target_family = "wasm", inline)]
fn head(node: &Value) -> Result<Head, ClmError> {
    let fields = node.as_map().map_or_default(|map| {
        map.iter()
            .filter(|(k, _)| k.as_text().is_some_and(|k| HEAD_KEYS.contains(&k)))
            .cloned()
            .collect()
    });
    Value::Map(fields).deserialized().map_err(semantic)
}

#[cfg_attr(target_family = "wasm", inline)]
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
    ClmError::Decode(serde::de::Error::custom(error))
}
