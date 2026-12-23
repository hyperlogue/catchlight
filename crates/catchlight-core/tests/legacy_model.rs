#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]
//! The committed models in older formats. The format-5 one reads as the
//! current format with every part where the format-5 tree put it. The expected
//! placements come from the file's own format-5 structure, read here as plain
//! CBOR.

use std::collections::HashMap;
use std::path::Path;

use catchlight_core::components::Transform;
use catchlight_core::formats::clm::{self, ClmTransform};
use catchlight_core::formats::container;
use catchlight_core::{Mat4, Model, NodeId, ParamId, Puppet, Vec3};
use ciborium::Value;

fn committed(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/models")
        .join(name);
    let bytes = std::fs::read(&path).unwrap();
    assert!(
        !bytes.starts_with(b"version https://git-lfs"),
        "{} is a Git LFS pointer; fetch it with `git lfs pull`",
        path.display()
    );
    bytes
}

fn bytes() -> Vec<u8> {
    committed("legacy/format5_spines.clm")
}

fn id(s: &str) -> NodeId {
    NodeId::new(s).unwrap()
}

fn field<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    node.as_map()?
        .iter()
        .find(|(k, _)| k.as_text() == Some(key))
        .map(|(_, v)| v)
}

/// Each node's world matrix as format 5 placed it, spines included.
fn format5_world(bytes: &[u8]) -> HashMap<String, Mat4> {
    let file = container::read(bytes, &clm::MAGIC).unwrap();
    assert_eq!(file.version, 5);
    let doc: Value = ciborium::from_reader(file.section(0).unwrap()).unwrap();
    let mut world = HashMap::new();
    for node in field(&doc, "nodes").unwrap().as_array().unwrap() {
        let id = field(node, "id").unwrap().as_text().unwrap().to_owned();
        let local: ClmTransform = field(node, "transform").unwrap().deserialized().unwrap();
        let parent = field(node, "parent")
            .and_then(Value::as_text)
            .map_or(Mat4::IDENTITY, |p| world[p]);
        world.insert(id, parent * Transform::from(&local).to_matrix());
    }
    world
}

fn world(model: &Model, node: &str) -> Mat4 {
    let mut puppet = Puppet::new(model);
    puppet.tick(model, 0.0);
    puppet.transforms().get(puppet.node_idx(&id(node)).unwrap())
}

#[test]
fn the_format_5_model_reads_with_its_spines_gone_and_its_parts_in_place() {
    let bytes = bytes();
    let file = clm::decode(&bytes).unwrap();
    let tree: Vec<(&str, Option<&str>)> = file
        .doc
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent.as_ref().map(NodeId::as_str)))
        .collect();
    assert_eq!(
        tree,
        [
            ("root", None),
            ("torso", Some("root")),
            ("hand", Some("root")),
            ("face", Some("root")),
        ]
    );
    let z: Vec<f32> = file.doc.nodes.iter().map(|n| n.z_order).collect();
    assert_eq!(z, [0.0, 1.0, 1.0, 0.0], "the body's z order passes down");

    let model = Model::from_clm_bytes(&bytes).unwrap();
    let before = format5_world(&bytes);
    for part in ["torso", "hand", "face"] {
        let now = world(&model, part);
        assert!(
            now.abs_diff_eq(before[part], 1e-4),
            "{part} moved: {now:?} != {:?}",
            before[part]
        );
    }
    let origin = |part| world(&model, part).w_axis.truncate();
    assert_eq!(origin("torso"), Vec3::new(-100.0, 10.0, 0.0));
    assert_eq!(origin("hand"), Vec3::new(-30.0, 30.0, 0.0));

    let bound: Vec<(&str, &str)> = file
        .doc
        .bindings
        .iter()
        .map(|b| (b.params[0].as_str(), b.node.as_str()))
        .collect();
    assert_eq!(
        bound,
        [("wave", "hand")],
        "the binding on the body is dropped"
    );
    let params: Vec<&str> = file.doc.params.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(params, ["bend", "wave"], "bend stays, driving nothing");
    assert!(model.param(&ParamId::new("bend").unwrap()).is_some());

    let warnings: Vec<(&str, Vec<&str>)> = file
        .migration_warnings
        .iter()
        .map(|w| {
            (
                w.message.as_str(),
                w.nodes.iter().map(NodeId::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        warnings,
        [
            (
                "Removed 4 spines, \"Body\" (body), \"Arm\" (arm), \"Tail\" (tail) and 1 more: \
                 this version of Catchlight has no spine nodes.",
                vec!["body", "arm", "tail", "head"],
            ),
            (
                "The art beneath 3 spines, \"Body\" (body), \"Arm\" (arm) and \"Head\" (head), no \
                 longer bends. The 3 nodes directly beneath them moved up, each to its nearest \
                 ancestor that remains.",
                vec!["body", "arm", "head"],
            ),
            (
                "Dropped 1 binding on spine \"Body\" (body); its params stay in the model.",
                vec!["body"],
            ),
        ]
    );
    assert_eq!(model.migration_warnings(), file.migration_warnings);
}

#[test]
fn writing_the_read_model_gives_the_current_format_and_the_same_model() {
    let model = Model::from_clm_bytes(&bytes()).unwrap();
    let written = model.to_clm_bytes().unwrap();
    assert_eq!(
        container::read(&written, &clm::MAGIC).unwrap().version,
        clm::FORMAT_VERSION
    );
    let reopened = Model::from_clm_bytes(&written).unwrap();
    assert!(reopened.migration_warnings().is_empty());
    assert!(model.authored_eq(&reopened).unwrap());
    assert_eq!(reopened.to_clm_bytes().unwrap(), written);
}

/// `format6_two_param_grid.clm` is `two_param_grid.clm` as format 6 wrote it.
#[test]
fn the_format_6_model_reads_and_writes_as_the_current_one() {
    let old = committed("legacy/format6_two_param_grid.clm");
    let current = committed("two_param_grid.clm");
    let version = |bytes| container::read(bytes, &clm::MAGIC).unwrap().version;
    assert_eq!((version(&old), version(&current)), (6, clm::FORMAT_VERSION));

    let read = clm::decode(&old).unwrap();
    assert!(read.migration_warnings.is_empty());
    assert_eq!(read, clm::decode(&current).unwrap());
    let model = Model::from_clm_bytes(&old).unwrap();
    assert_eq!(model.to_clm_bytes().unwrap(), current);
}
