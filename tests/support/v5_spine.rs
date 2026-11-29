//! Format-5 files holding spines, built as raw CBOR because the current writer
//! cannot write that kind. `cargo xtask gen-fixture format5_spines` builds the
//! committed one from these too.

#![allow(dead_code, reason = "each including crate uses a different subset")]
#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

use catchlight_core::formats::clm::{
    self, ClmBinding, ClmBindingValues, ClmCell, ClmCells, ClmNode, ClmNodeKind, ClmParam,
    ClmTexture, ClmTransform,
};
use catchlight_core::formats::container::{self, Section};
use catchlight_core::interpolate::InterpolateMode;
use catchlight_core::{NodeId, ParamId};
use ciborium::Value;

/// What reading [`file()`] warns.
pub const WARNINGS: [&str; 2] = [
    "Removed spine \"Hair\" (hair): this version of Catchlight has no spine nodes.",
    "The art beneath spine \"Hair\" (hair) no longer bends. Its 1 child moved up to \"Root\" \
     (root) in its place.",
];

/// What reading [`hundred`] warns.
pub const HUNDRED: [&str; MOST_WARNINGS] = [
    "Removed 100 spines, \"Strand 0\" (spine-0), \"Strand 1\" (spine-1), \"Strand 2\" \
     (spine-2) and 97 more: this version of Catchlight has no spine nodes.",
    "The art beneath 100 spines, \"Strand 0\" (spine-0), \"Strand 1\" (spine-1), \"Strand 2\" \
     (spine-2) and 97 more, no longer bends. The 100 nodes directly beneath them moved up, each \
     to its nearest ancestor that remains.",
    "Dropped 100 bindings on 100 spines, \"Strand 0\" (spine-0), \"Strand 1\" (spine-1), \
     \"Strand 2\" (spine-2) and 97 more; their params stay in the model.",
    "\"Bead 0\" (bead-0), \"Bead 1\" (bead-1), \"Bead 2\" (bead-2) and 97 more could not keep \
     their exact placement, because a removed spine's rotation and uneven scale combine into a \
     skew; they were placed as close as possible.",
    "100 spines, \"Strand 0\" (spine-0), \"Strand 1\" (spine-1), \"Strand 2\" (spine-2) and 97 \
     more, were disabled, so their children are now disabled.",
];

/// The most warnings a migration gives: one per kind of change.
pub const MOST_WARNINGS: usize = 5;
/// The longest message, in characters, whatever the file holds.
pub const LONGEST_MESSAGE: usize = 600;

pub fn group(id: &str, parent: Option<&str>, name: &str, transform: ClmTransform) -> ClmNode {
    ClmNode {
        id: NodeId::new(id).unwrap(),
        parent: parent.map(|p| NodeId::new(p).unwrap()),
        name: name.into(),
        enabled: true,
        z_order: 0.0,
        transform,
        lock_to_root: false,
        kind: ClmNodeKind::Group,
    }
}

pub fn value(node: &ClmNode) -> Value {
    Value::serialized(node).unwrap()
}

/// `node` with its kind replaced by the spine format 5 wrote.
pub fn spine(node: &ClmNode, joints: &[[f32; 2]], targets: &[Option<&str>]) -> Value {
    let mut value = value(node);
    let Value::Map(fields) = &mut value else {
        unreachable!("a node is a map")
    };
    let targets: Vec<Option<ParamId>> = targets
        .iter()
        .map(|t| t.map(|t| ParamId::new(t).unwrap()))
        .collect();
    for (key, kind) in fields.iter_mut() {
        if key.as_text() == Some("kind") {
            *kind = Value::Map(vec![(
                Value::Text("Spine".into()),
                Value::Map(vec![
                    (
                        Value::Text("joints".into()),
                        Value::serialized(&joints).unwrap(),
                    ),
                    (
                        Value::Text("targets".into()),
                        Value::serialized(&targets).unwrap(),
                    ),
                ]),
            )]);
        }
    }
    value
}

pub fn structure(nodes: Vec<Value>, params: &[ClmParam], bindings: &[ClmBinding]) -> Value {
    Value::Map(vec![
        (Value::Text("nodes".into()), Value::Array(nodes)),
        (
            Value::Text("params".into()),
            Value::serialized(&params).unwrap(),
        ),
        (
            Value::Text("bindings".into()),
            Value::serialized(&bindings).unwrap(),
        ),
    ])
}

/// A format-5 container around `doc`.
pub fn container(doc: &Value, textures: &[ClmTexture]) -> Vec<u8> {
    let mut structure = Vec::new();
    ciborium::into_writer(doc, &mut structure).unwrap();
    let mut texture_section = Vec::new();
    ciborium::into_writer(&textures, &mut texture_section).unwrap();
    container::write(
        &clm::MAGIC,
        5,
        &[
            Section {
                kind: 0,
                data: &structure,
            },
            Section {
                kind: 1,
                data: &texture_section,
            },
        ],
    )
    .unwrap()
}

pub fn param(id: &str, min: f32, max: f32) -> ClmParam {
    ClmParam {
        id: ParamId::new(id).unwrap(),
        name: id.into(),
        min,
        max,
        default: 0.0,
    }
}

/// `param` at its first key moves `node` by nothing, at its second by `by`.
pub fn binding(
    param: &str,
    node: &str,
    values: fn(ClmCells<f32>) -> ClmBindingValues,
    by: f32,
) -> ClmBinding {
    ClmBinding {
        params: vec![ParamId::new(param).unwrap()],
        key_positions: vec![vec![0.0, 1.0]],
        node: NodeId::new(node).unwrap(),
        interpolate_mode: InterpolateMode::Linear,
        values: values(ClmCells {
            cells: vec![
                ClmCell {
                    x: 0,
                    y: 0,
                    value: 0.0,
                },
                ClmCell {
                    x: 1,
                    y: 0,
                    value: by,
                },
            ],
        }),
    }
}

fn shifted(y: f32) -> ClmTransform {
    ClmTransform {
        translation: [0.0, y, 0.0],
        ..ClmTransform::default()
    }
}

/// A root, a spine named "Hair" under it, and a group under the spine.
pub fn file() -> Vec<u8> {
    let doc = structure(
        vec![
            value(&group("root", None, "Root", shifted(10.0))),
            spine(
                &group("hair", Some("root"), "Hair", shifted(10.0)),
                &[[0.0, -30.0]],
                &[],
            ),
            value(&group("strand", Some("hair"), "Strand", shifted(10.0))),
        ],
        &[],
        &[],
    );
    container(&doc, &[])
}

/// `count` disabled spines named `name(i)`, each turned and unevenly scaled
/// over a turned bead, and each moved by a binding: every kind of change at
/// once, `count` times over.
pub fn many(count: usize, name: impl Fn(usize) -> String) -> Vec<u8> {
    let mut nodes = vec![value(&group("root", None, "Root", ClmTransform::default()))];
    let mut bindings = Vec::new();
    for i in 0..count {
        let id = format!("spine-{i}");
        let mut node = group(
            &id,
            Some("root"),
            &name(i),
            ClmTransform {
                translation: [i as f32, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.3],
                scale: [2.0, 1.0],
            },
        );
        node.enabled = false;
        nodes.push(spine(&node, &[[0.0, -10.0]], &[Some("bend")]));
        nodes.push(value(&group(
            &format!("bead-{i}"),
            Some(&id),
            &format!("Bead {i}"),
            ClmTransform {
                translation: [1.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.6],
                scale: [1.0, 1.0],
            },
        )));
        bindings.push(binding("bend", &id, ClmBindingValues::TransformTX, 5.0));
    }
    container(
        &structure(nodes, &[param("bend", -1.0, 1.0)], &bindings),
        &[],
    )
}

/// [`many`] with a hundred spines named "Strand 0" on.
pub fn hundred() -> Vec<u8> {
    many(100, |i| format!("Strand {i}"))
}
