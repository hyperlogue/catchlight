#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]
//! A format-5 file, whose `Spine` kind this version lacks, reads as a
//! current one with each spine removed and its children kept in place.

use catchlight_core::components::Transform;
use catchlight_core::extension::IdRef;
use catchlight_core::formats::clm::{
    self, ClmBinding, ClmBindingValues, ClmCell, ClmCells, ClmError, ClmExtension, ClmNode,
    ClmNodeKind, ClmParam, ClmPayload, ClmTransform,
};
use catchlight_core::formats::container::{self, Section};
use catchlight_core::interpolate::InterpolateMode;
use catchlight_core::{ExtensionKey, Mat4, Model, NodeId, ParamId, Puppet, ReadOptions};
use ciborium::Value;

#[path = "../../../tests/support/v5_spine.rs"]
mod support;

fn id(s: &str) -> NodeId {
    NodeId::new(s).unwrap()
}

const fn transform(translation: [f32; 2], rotation: f32, scale: [f32; 2]) -> ClmTransform {
    ClmTransform {
        translation: [translation[0], translation[1], 0.0],
        rotation: [0.0, 0.0, rotation],
        scale,
    }
}

fn node(name: &str, parent: Option<&str>, kind: ClmNodeKind) -> ClmNode {
    ClmNode {
        id: id(name),
        parent: parent.map(id),
        name: name.to_uppercase(),
        enabled: true,
        z_order: 0.0,
        transform: ClmTransform::default(),
        lock_to_root: false,
        kind,
    }
}

fn group(name: &str, parent: Option<&str>) -> Value {
    Value::serialized(&node(name, parent, ClmNodeKind::Group)).unwrap()
}

fn placed(name: &str, parent: &str, at: ClmTransform) -> Value {
    Value::serialized(&ClmNode {
        transform: at,
        ..node(name, Some(parent), ClmNodeKind::Group)
    })
    .unwrap()
}

/// A spine as format 5 wrote one.
fn spine(name: &str, parent: Option<&str>, at: ClmTransform) -> Value {
    let mut value = Value::serialized(&ClmNode {
        transform: at,
        ..node(name, parent, ClmNodeKind::Group)
    })
    .unwrap();
    let Value::Map(fields) = &mut value else {
        panic!("a node is a map")
    };
    let kind = fields
        .iter_mut()
        .find(|(k, _)| k.as_text() == Some("kind"))
        .unwrap();
    kind.1 = Value::Map(vec![(
        Value::Text("Spine".into()),
        Value::Map(vec![
            (
                Value::Text("joints".into()),
                Value::serialized(&vec![[0.0f32, -40.0], [0.0, -80.0]]).unwrap(),
            ),
            (
                Value::Text("targets".into()),
                Value::serialized(&vec![Some(ParamId::new("bend").unwrap()), None]).unwrap(),
            ),
        ]),
    )]);
    value
}

fn edit(value: &mut Value, key: &str, to: Value) {
    let Value::Map(fields) = value else {
        panic!("a node is a map")
    };
    match fields.iter_mut().find(|(k, _)| k.as_text() == Some(key)) {
        Some((_, v)) => *v = to,
        None => fields.push((Value::Text(key.into()), to)),
    }
}

fn tx(node: &str, value: f32) -> Value {
    Value::serialized(&ClmBinding {
        params: vec![ParamId::new("bend").unwrap()],
        key_positions: vec![vec![0.0, 1.0]],
        node: id(node),
        interpolate_mode: InterpolateMode::Linear,
        values: ClmBindingValues::TransformTX(ClmCells {
            cells: vec![ClmCell { x: 1, y: 0, value }],
        }),
    })
    .unwrap()
}

fn structure(nodes: Vec<Value>, bindings: Vec<Value>) -> Value {
    let bend = ClmParam {
        id: ParamId::new("bend").unwrap(),
        name: "Bend".into(),
        min: -1.0,
        max: 1.0,
        default: 0.0,
    };
    Value::Map(vec![
        (Value::Text("nodes".into()), Value::Array(nodes)),
        (
            Value::Text("params".into()),
            Value::serialized(&vec![bend]).unwrap(),
        ),
        (Value::Text("bindings".into()), Value::Array(bindings)),
    ])
}

fn file(version: u16, doc: &Value) -> Vec<u8> {
    let mut structure = Vec::new();
    ciborium::into_writer(doc, &mut structure).unwrap();
    let mut textures = Vec::new();
    ciborium::into_writer(&Value::Array(Vec::new()), &mut textures).unwrap();
    container::write(
        &clm::MAGIC,
        version,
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

fn v5(nodes: Vec<Value>, bindings: Vec<Value>) -> Vec<u8> {
    file(5, &structure(nodes, bindings))
}

fn order(file: &clm::ClmFile) -> Vec<(&str, Option<&str>)> {
    file.doc
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent.as_ref().map(NodeId::as_str)))
        .collect()
}

fn messages(file: &clm::ClmFile) -> Vec<&str> {
    file.migration_warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect()
}

fn local(t: &ClmTransform) -> Mat4 {
    Transform::from(t).to_matrix()
}

fn world(model: &Model, node: &str) -> Mat4 {
    let mut puppet = Puppet::new(model);
    puppet.tick(model, 0.0);
    puppet.transforms().get(puppet.node_idx(&id(node)).unwrap())
}

fn close(a: Mat4, b: Mat4) {
    assert!(a.abs_diff_eq(b, 1e-4), "{a:?} != {b:?}");
}

#[test]
fn a_spines_children_take_its_place_and_keep_where_they_were() {
    let at = transform([10.0, 20.0], 0.0, [1.0, 1.0]);
    let mut hair = spine("hair", Some("root"), at);
    edit(&mut hair, "z_order", Value::Float(2.0));
    let a = transform([1.0, -3.0], 0.25, [1.0, 1.0]);
    let bytes = v5(
        vec![
            group("root", None),
            group("before", Some("root")),
            hair,
            group("after", Some("root")),
            placed("strand-a", "hair", a),
            group("strand-b", Some("hair")),
            group("tip", Some("strand-a")),
        ],
        vec![tx("hair", 5.0), tx("strand-b", 1.0), tx("hair", 3.0)],
    );

    let migrated = clm::decode(&bytes).unwrap();
    assert_eq!(
        order(&migrated),
        [
            ("root", None),
            ("before", Some("root")),
            ("strand-a", Some("root")),
            ("strand-b", Some("root")),
            ("after", Some("root")),
            ("tip", Some("strand-a")),
        ]
    );
    let strand = &migrated.doc.nodes[2];
    assert_eq!(strand.transform.translation, [11.0, 17.0, 0.0]);
    assert_eq!(
        strand.transform.rotation, a.rotation,
        "a translation only adds"
    );
    assert_eq!(strand.z_order, 2.0, "z order accumulates over ancestors");
    assert_eq!(
        migrated.doc.bindings.len(),
        1,
        "only the binding on the spine's child is left"
    );
    assert_eq!(migrated.doc.bindings[0].node, id("strand-b"));
    assert_eq!(migrated.doc.params.len(), 1, "the bend param stays");

    assert_eq!(
        messages(&migrated),
        [
            "Removed spine \"HAIR\" (hair): this version of Catchlight has no spine nodes.",
            "The art beneath spine \"HAIR\" (hair) no longer bends. Its 2 children moved up to \
             \"ROOT\" (root) in its place.",
            "Dropped 2 bindings on spine \"HAIR\" (hair); their params stay in the model.",
        ]
    );
    for warning in &migrated.migration_warnings {
        assert_eq!(warning.nodes, [id("hair")]);
    }

    let model = Model::from_clm_bytes(&bytes).unwrap();
    close(world(&model, "strand-a"), local(&at) * local(&a));
    assert_eq!(model.migration_warnings(), migrated.migration_warnings);
    let reopened = Model::from_clm_bytes(&model.to_clm_bytes().unwrap()).unwrap();
    assert!(
        reopened.migration_warnings().is_empty(),
        "the writer writes the current format"
    );
    assert!(model.authored_eq(&reopened).unwrap());
}

#[test]
fn a_spine_with_no_children_is_simply_removed() {
    let bytes = v5(
        vec![
            group("root", None),
            spine("tail", Some("root"), ClmTransform::default()),
        ],
        Vec::new(),
    );
    let migrated = clm::decode(&bytes).unwrap();
    assert_eq!(order(&migrated), [("root", None)]);
    assert_eq!(
        messages(&migrated),
        [
            "Removed spine \"TAIL\" (tail): this version of Catchlight has no spine nodes. \
             Nothing was beneath it, so the model looks and moves as before."
        ]
    );
}

#[test]
fn nested_spines_are_both_removed_and_compose_into_the_art() {
    let outer = transform([5.0, 0.0], 0.5, [1.0, 1.0]);
    let inner = transform([0.0, -7.0], 0.25, [1.0, 1.0]);
    let art = transform([2.0, 3.0], 0.0, [1.0, 1.0]);
    let bytes = v5(
        vec![
            group("root", None),
            spine("outer", Some("root"), outer),
            spine("inner", Some("outer"), inner),
            placed("art", "inner", art),
        ],
        vec![tx("inner", 1.0)],
    );
    let migrated = clm::decode(&bytes).unwrap();
    assert_eq!(order(&migrated), [("root", None), ("art", Some("root"))]);
    assert_eq!(
        messages(&migrated),
        [
            "Removed 2 spines, \"OUTER\" (outer) and \"INNER\" (inner): this version of \
             Catchlight has no spine nodes.",
            "The art beneath 2 spines, \"OUTER\" (outer) and \"INNER\" (inner), no longer bends. \
             The 1 node directly beneath them moved up to its nearest ancestor that remains.",
            "Dropped 1 binding on spine \"INNER\" (inner); its params stay in the model.",
        ]
    );
    let nodes: Vec<&[NodeId]> = migrated
        .migration_warnings
        .iter()
        .map(|w| w.nodes.as_slice())
        .collect();
    assert_eq!(
        nodes,
        [
            &[id("outer"), id("inner")][..],
            &[id("outer"), id("inner")],
            &[id("inner")]
        ]
    );
    let model = Model::from_clm_bytes(&bytes).unwrap();
    close(
        world(&model, "art"),
        local(&outer) * local(&inner) * local(&art),
    );
}

#[test]
fn a_spine_at_a_fragments_root_hands_its_children_the_dangling_parent() {
    let bytes = v5(
        vec![
            spine(
                "ribbon",
                Some("base/head"),
                transform([0.0, 4.0], 0.0, [1.0, 1.0]),
            ),
            placed("bow", "ribbon", transform([1.0, 1.0], 0.0, [1.0, 1.0])),
        ],
        Vec::new(),
    );
    let migrated = clm::decode(&bytes).unwrap();
    assert_eq!(order(&migrated), [("bow", Some("base/head"))]);
    assert_eq!(migrated.doc.nodes[0].transform.translation, [1.0, 5.0, 0.0]);
    assert!(
        migrated.migration_warnings[1]
            .message
            .ends_with("Its 1 child moved up to base/head in its place."),
        "{}",
        migrated.migration_warnings[1]
    );
    let model = Model::from_clm_bytes_with(&bytes, ReadOptions::fragment()).unwrap();
    assert_eq!(model.roots(), [id("bow")]);
}

#[test]
fn a_rotated_and_evenly_scaled_spine_is_composed_exactly() {
    let at = transform([3.0, -2.0], 0.7, [2.0, 2.0]);
    let child = transform([4.0, 1.0], -0.2, [1.5, 0.5]);
    let bytes = v5(
        vec![
            group("root", None),
            spine("arm", Some("root"), at),
            placed("hand", "arm", child),
        ],
        Vec::new(),
    );
    let migrated = clm::decode(&bytes).unwrap();
    assert!(!messages(&migrated).iter().any(|m| m.contains("skew")));
    close(
        local(&migrated.doc.nodes[1].transform),
        local(&at) * local(&child),
    );
    let model = Model::from_clm_bytes(&bytes).unwrap();
    close(world(&model, "hand"), local(&at) * local(&child));
}

#[test]
fn an_uneven_scale_under_a_turn_is_placed_as_close_as_possible_and_said_so() {
    let at = transform([0.0, 0.0], 0.0, [2.0, 1.0]);
    let child = transform([1.0, 0.0], 0.6, [1.0, 1.0]);
    let bytes = v5(
        vec![
            group("root", None),
            spine("arm", Some("root"), at),
            placed("hand", "arm", child),
        ],
        Vec::new(),
    );
    let migrated = clm::decode(&bytes).unwrap();
    let skewed = &migrated.migration_warnings[2];
    assert_eq!(
        skewed.message,
        "\"HAND\" (hand) could not keep its exact placement, because a removed spine's rotation \
         and uneven scale combine into a skew; it was placed as close as possible."
    );
    assert_eq!(skewed.nodes, [id("hand")]);
    let kept = local(&migrated.doc.nodes[1].transform);
    let wanted = local(&at) * local(&child);
    assert!(!kept.abs_diff_eq(wanted, 1e-4));
    assert!(
        kept.w_axis.abs_diff_eq(wanted.w_axis, 1e-5),
        "the origin stays put"
    );
}

#[test]
fn a_locked_or_disabled_spine_passes_both_on() {
    let at = transform([7.0, 0.0], 0.0, [1.0, 1.0]);
    let mut lock = spine("lock", Some("root"), at);
    edit(&mut lock, "lock_to_root", Value::Bool(true));
    edit(&mut lock, "enabled", Value::Bool(false));
    let pinned = transform([1.0, 0.0], 0.0, [1.0, 1.0]);
    let mut own = placed("own", "lock", pinned);
    edit(&mut own, "lock_to_root", Value::Bool(true));
    let root = Value::serialized(&ClmNode {
        transform: transform([100.0, 0.0], 0.0, [1.0, 1.0]),
        ..node("root", None, ClmNodeKind::Group)
    })
    .unwrap();
    let bytes = v5(
        vec![root, lock, placed("follows", "lock", pinned), own],
        Vec::new(),
    );
    let doc = clm::decode(&bytes).unwrap().doc;
    let follows = &doc.nodes[1];
    assert!(follows.lock_to_root && !follows.enabled);
    assert_eq!(follows.transform.translation, [8.0, 0.0, 0.0]);
    let own = &doc.nodes[2];
    assert!(own.lock_to_root && !own.enabled);
    assert_eq!(own.transform, pinned, "a locked child never inherited");
    let warnings = clm::decode(&bytes).unwrap().migration_warnings;
    assert_eq!(
        warnings.last().unwrap().message,
        "Spine \"LOCK\" (lock) was disabled, so its children are now disabled."
    );
}

#[test]
fn a_format_5_file_without_spines_reads_silently_as_the_same_model() {
    let doc = structure(
        vec![group("root", None), group("a", Some("root"))],
        vec![tx("a", 2.0)],
    );
    let old = clm::decode(&file(5, &doc)).unwrap();
    let current = clm::decode(&file(clm::FORMAT_VERSION, &doc)).unwrap();
    assert!(old.migration_warnings.is_empty());
    assert_eq!(old, current);
}

#[test]
fn a_current_file_with_a_spine_is_refused() {
    let doc = structure(
        vec![
            group("root", None),
            spine("hair", Some("root"), ClmTransform::default()),
        ],
        Vec::new(),
    );
    assert!(matches!(
        clm::decode(&file(clm::FORMAT_VERSION, &doc)),
        Err(ClmError::Decode(_))
    ));
}

#[test]
fn a_format_5_kind_other_than_spine_is_still_refused() {
    let mut odd = group("odd", Some("root"));
    edit(
        &mut odd,
        "kind",
        Value::Map(vec![(Value::Text("Chain".into()), Value::Map(Vec::new()))]),
    );
    assert!(matches!(
        clm::decode(&v5(vec![group("root", None), odd], Vec::new())),
        Err(ClmError::Decode(_))
    ));
}

#[test]
fn a_migrated_models_warnings_stay_out_of_check_and_survive_a_clone() {
    let bytes = v5(
        vec![
            group("root", None),
            spine("tail", Some("root"), ClmTransform::default()),
        ],
        Vec::new(),
    );
    let model = Model::from_clm_bytes(&bytes).unwrap();
    assert_eq!(model.migration_warnings().len(), 1);
    assert!(
        model.check().is_empty(),
        "check describes the authored model, not how it was read"
    );
    let clone = model.clone();
    assert_eq!(
        clone.migration_warnings(),
        model.migration_warnings(),
        "a clone keeps them"
    );
}

#[test]
fn an_extension_naming_a_removed_spine_is_reported_as_dangling() {
    let mut doc = structure(
        vec![
            group("root", None),
            spine("tail", Some("root"), ClmTransform::default()),
        ],
        Vec::new(),
    );
    let extension = ClmExtension::Maintained {
        version: 1,
        refs: vec![IdRef::Node(id("tail"))],
        payload: ClmPayload::Json(serde_json::json!({})),
    };
    let Value::Map(fields) = &mut doc else {
        panic!("a structure is a map")
    };
    fields.push((
        Value::Text("extensions".into()),
        Value::Map(vec![(
            Value::Text("test.rig".into()),
            Value::serialized(&extension).unwrap(),
        )]),
    ));
    let model = Model::from_clm_bytes(&file(5, &doc)).unwrap();
    let key = ExtensionKey::new("test.rig").unwrap();
    let warnings = model.extension_warnings();
    assert!(
        warnings.iter().any(|w| w.key == key
            && w.warning
                .message
                .contains("refers to node \"tail\", which the model lacks")),
        "{warnings:?}"
    );
}

#[test]
fn a_hundred_spines_read_as_a_few_warnings_naming_a_few_of_them() {
    let migrated = clm::decode(&support::hundred()).unwrap();
    assert_eq!(messages(&migrated), support::HUNDRED);
    let counts: Vec<usize> = migrated
        .migration_warnings
        .iter()
        .map(|w| w.nodes.len())
        .collect();
    assert_eq!(counts, [100; 5], "tools still get every node");
    assert_eq!(migrated.migration_warnings[3].nodes[99], id("bead-99"));

    let model = Model::from_clm_bytes(&support::hundred()).unwrap();
    assert_eq!(model.migration_warnings(), migrated.migration_warnings);
}

#[test]
fn long_names_keep_every_message_short() {
    let name = |i: usize| format!("{}{i}", "a very long spine name ".repeat(11));
    let migrated = clm::decode(&support::many(100, name)).unwrap();
    assert_eq!(migrated.migration_warnings.len(), support::MOST_WARNINGS);
    for warning in &migrated.migration_warnings {
        assert!(
            warning.message.chars().count() <= support::LONGEST_MESSAGE,
            "{} characters: {warning}",
            warning.message.chars().count()
        );
    }
    assert!(
        migrated.migration_warnings[0].message.starts_with(
            "Removed 100 spines, \"a very long spine name a very long spine…\" (spine-0)"
        ),
        "{}",
        migrated.migration_warnings[0]
    );
}
