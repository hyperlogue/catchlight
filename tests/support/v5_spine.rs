//! A format-5 file holding a spine, built here so no old binary is checked in.

#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

use catchlight_core::NodeId;
use catchlight_core::formats::clm::{self, ClmNode, ClmNodeKind, ClmTransform};
use catchlight_core::formats::container::{self, Section};
use ciborium::Value;

/// What reading [`file`] warns.
pub const WARNING: &str = "Removed spine \"Hair\" (hair): this version of Catchlight has no \
                           spine nodes, so the art beneath it no longer bends. Its 1 child moved \
                           to \"Root\" (root) in its place. No bindings were on it.";

fn node(id: &str, parent: Option<&str>, name: &str) -> Value {
    Value::serialized(&ClmNode {
        id: NodeId::new(id).unwrap(),
        parent: parent.map(|p| NodeId::new(p).unwrap()),
        name: name.into(),
        enabled: true,
        z_order: 0.0,
        transform: ClmTransform {
            translation: [0.0, 10.0, 0.0],
            ..ClmTransform::default()
        },
        lock_to_root: false,
        kind: ClmNodeKind::Group,
    })
    .unwrap()
}

/// A root, a spine named "Hair" under it, and a group under the spine.
pub fn file() -> Vec<u8> {
    let mut spine = node("hair", Some("root"), "Hair");
    if let Value::Map(fields) = &mut spine {
        for (key, value) in fields.iter_mut() {
            if key.as_text() == Some("kind") {
                *value = Value::Map(vec![(
                    Value::Text("Spine".into()),
                    Value::Map(vec![(
                        Value::Text("joints".into()),
                        Value::serialized(&vec![[0.0f32, -30.0]]).unwrap(),
                    )]),
                )]);
            }
        }
    }
    let doc = Value::Map(vec![(
        Value::Text("nodes".into()),
        Value::Array(vec![
            node("root", None, "Root"),
            spine,
            node("strand", Some("hair"), "Strand"),
        ]),
    )]);
    let mut structure = Vec::new();
    ciborium::into_writer(&doc, &mut structure).unwrap();
    let mut textures = Vec::new();
    ciborium::into_writer(&Value::Array(Vec::new()), &mut textures).unwrap();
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
                data: &textures,
            },
        ],
    )
    .unwrap()
}
