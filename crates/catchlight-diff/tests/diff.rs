#![expect(clippy::unwrap_used, reason = "a test aborts on a broken model")]
//! The kinds a model diff names beyond `catchlight-cli diff`'s own tests,
//! and the summary a person reads it as: by names, in plain words.

use std::collections::BTreeMap;

use catchlight_core::formats::clm::{
    ClmFile, ClmMesh, ClmNodeKind, ClmTexture, TextureAlpha, TextureEncoding,
};
use catchlight_core::{
    Model, ModelNode, ModelNodeKind, ModelParam, ModelPart, MotionResponse, Name, NodeId, ParamId,
    TexId,
};
use catchlight_diff::{Change, Diff, Field, Kind, What, files, tuning};
use catchlight_extension_expressions::{Expression, Expressions, Group, Setting};
use catchlight_project::tuning::{Control, Descriptor, TuningSummary, TuningValue};

fn node(id: &str) -> NodeId {
    NodeId::new(id).unwrap()
}

/// A part `body`, a motion response `hair` and a param `head.x`.
fn model() -> Model {
    let mut model = Model::new();
    let root = model.root().unwrap().clone();
    model
        .add_node_with_id(
            node("body"),
            &root,
            ModelNode::new(
                "Body",
                ModelNodeKind::Part(ModelPart::new(ClmMesh::default())),
            ),
        )
        .unwrap();
    model
        .add_node_with_id(
            node("hair"),
            &root,
            ModelNode::new(
                "Hair",
                ModelNodeKind::MotionResponse(MotionResponse::default()),
            ),
        )
        .unwrap();
    model
        .add_param_with_id(
            ParamId::new("head.x").unwrap(),
            ModelParam {
                name: Name::truncated("Head X"),
                min: -1.0,
                max: 1.0,
                default: 0.0,
            },
        )
        .unwrap();
    model
}

fn file(model: &Model) -> ClmFile {
    model.to_clm_file().unwrap()
}

fn field(name: &str, before: &str, after: &str) -> Field {
    Field {
        name: name.to_owned(),
        before: Some(before.to_owned()),
        after: Some(after.to_owned()),
    }
}

#[test]
fn a_motion_response_is_its_own_kind_and_still_a_node_in_a_line() {
    let base = model();
    let mut changed = base.clone();
    changed
        .set_motion_response(
            &node("hair"),
            MotionResponse {
                period_s: 0.25,
                ..MotionResponse::default()
            },
        )
        .unwrap();

    let diff = files(&file(&base), &file(&changed));
    assert_eq!(
        diff.changes,
        [Change {
            kind: Kind::MotionResponse,
            item: Some("hair".into()),
            name: Some("Hair".into()),
            what: What::Changed,
            fields: vec![field("period_s", "0.4", "0.25")],
        }]
    );
    assert_eq!(diff.lines(), ["~ node hair period_s: 0.4 -> 0.25"]);
    assert_eq!(diff.summary(), ["Hair: motion period 0.4 → 0.25 s"]);
}

#[test]
fn a_summary_shows_numbers_to_a_few_figures_and_more_where_they_would_read_the_same() {
    let of = |change| {
        let mut diff = Diff::default();
        diff.changes = vec![change];
        diff
    };
    let hair = |fields| Change {
        kind: Kind::MotionResponse,
        item: Some("motion/back_hair_chain_1_link_1".into()),
        name: Some("hair back".into()),
        what: What::Changed,
        fields,
    };
    let changed = |fields| of(hair(fields));
    assert_eq!(
        changed(vec![
            field("damping_ratio", "0.6868657", "0.8929254"),
            field("period_s", "0.5876374", "0.9402198"),
        ])
        .summary(),
        [
            "hair back: motion damping 0.69 → 0.89",
            "hair back: motion period 0.59 → 0.94 s"
        ]
    );
    assert_eq!(
        changed(vec![field("damping_ratio", "0.6868657", "0.6871")]).summary(),
        ["hair back: motion damping 0.6869 → 0.6871"]
    );
    assert_eq!(
        changed(vec![field("period_s", "0.0055555557", "12.3456")]).summary(),
        ["hair back: motion period 0.0056 → 12.35 s"]
    );
    assert_eq!(
        changed(vec![field("period_s", "0.5", "0.5000000001")]).summary(),
        ["hair back: motion period changed"]
    );
    let unnamed = of(Change {
        name: None,
        ..hair(Vec::new())
    });
    assert_eq!(
        unnamed.summary(),
        ["motion/back_hair_chain_1_link_1: motion response changed"]
    );
}

#[test]
fn a_mesh_is_its_own_change_and_its_node_s_fields_in_a_line() {
    let base = file(&model());
    let mut changed = base.clone();
    let body = changed
        .doc
        .nodes
        .iter_mut()
        .find(|n| n.id.as_str() == "body")
        .unwrap();
    body.z_order = 2.0;
    let ClmNodeKind::Part(part) = &mut body.kind else {
        panic!("body is a part");
    };
    part.mesh.verts = vec![0.0; 8];

    let diff = files(&base, &changed);
    let kinds: Vec<(Kind, Vec<&str>)> = diff
        .changes
        .iter()
        .map(|c| (c.kind, c.fields.iter().map(|f| f.name.as_str()).collect()))
        .collect();
    assert_eq!(
        kinds,
        [(Kind::Node, vec!["z_order"]), (Kind::Mesh, vec!["verts"])]
    );
    let lines = diff.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].starts_with("~ node body mesh.verts: 0 values"),
        "{lines:?}"
    );
    assert_eq!(lines[1], "~ node body z_order: 0 -> 2");
    assert_eq!(
        diff.summary(),
        [
            "Body: z order 0 → 2",
            "Body: mesh verts 0 values → 8 values"
        ]
    );
}

#[test]
fn expressions_and_visemes_are_named_and_their_extension_left_out_of_the_summary() {
    let base = model();
    let mut changed = base.clone();
    let expressions = changed.extension_or_default::<Expressions>().unwrap();
    expressions.insert(
        Group::Expression,
        Expression::new("smile", vec![Setting::control("mouth.smile", 0.5)]),
    );
    expressions.insert(
        Group::Viseme,
        Expression::new("aa", vec![Setting::control("mouth.open", 1.0)]),
    );

    let added = files(&file(&base), &file(&changed));
    let lines = added.lines();
    assert!(
        lines.contains(&"+ expression \"smile\"".to_owned()),
        "{lines:?}"
    );
    assert!(lines.contains(&"+ viseme \"aa\"".to_owned()), "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("+ extension catchlight.expressions")),
        "{lines:?}"
    );
    assert_eq!(
        added.summary(),
        ["added expression \"smile\"", "added viseme \"aa\""]
    );

    let mut again = changed.clone();
    again.extension_mut::<Expressions>().unwrap().insert(
        Group::Expression,
        Expression::new("smile", vec![Setting::control("mouth.smile", 1.0)]),
    );
    let edited = files(&file(&changed), &file(&again));
    assert_eq!(
        edited.changes[0],
        Change {
            kind: Kind::Expression,
            item: Some("smile".into()),
            name: None,
            what: What::Changed,
            fields: vec![field("control mouth.smile", "0.5", "1")],
        }
    );
    assert_eq!(
        edited.summary(),
        ["\"smile\": expression control mouth.smile 0.5 → 1"]
    );
}

#[test]
fn an_added_item_carries_its_fields_as_they_are() {
    let base = model();
    let mut changed = base.clone();
    changed
        .add_param_with_id(
            ParamId::new("brow").unwrap(),
            ModelParam {
                name: Name::truncated("Brow"),
                min: 0.0,
                max: 1.0,
                default: 0.0,
            },
        )
        .unwrap();
    let diff = files(&file(&base), &file(&changed));
    assert_eq!(diff.changes.len(), 1, "{:?}", diff.changes);
    let added = &diff.changes[0];
    assert_eq!((added.kind, added.what), (Kind::Param, What::Added));
    assert!(added.fields.contains(&Field {
        name: "max".into(),
        before: None,
        after: Some("1".into()),
    }));
    assert_eq!(diff.lines(), ["+ param brow"]);
    assert_eq!(diff.summary(), ["added param Brow"]);
}

fn sway(selected: Option<f64>) -> TuningSummary {
    TuningSummary {
        controls: BTreeMap::from([(
            "hair_sway".to_owned(),
            Descriptor {
                name: "Hair sway".into(),
                description: "How far the hair swings".into(),
                control: Control::Slider {
                    keys: vec![0.0, 1.0],
                    default: 0.4,
                },
            },
        )]),
        selections: selected
            .map(|at| ("hair_sway".to_owned(), TuningValue::Slider(at)))
            .into_iter()
            .collect(),
    }
}

#[test]
fn a_tuning_value_is_its_selection_else_its_default() {
    let diff = tuning(Some(&sway(None)), Some(&sway(Some(0.25))));
    assert_eq!(
        diff.changes,
        [Change {
            kind: Kind::Tuning,
            item: Some("hair_sway".into()),
            name: Some("Hair sway".into()),
            what: What::Changed,
            fields: vec![field("value", "0.4", "0.25")],
        }]
    );
    assert_eq!(diff.lines(), ["~ tuning hair_sway value: 0.4 -> 0.25"]);
    assert_eq!(diff.summary(), ["Hair sway: tuning value 0.4 → 0.25"]);

    assert!(tuning(Some(&sway(None)), Some(&sway(Some(0.4)))).is_empty());
    assert!(tuning(None, None).is_empty());
    let added = tuning(None, Some(&sway(None)));
    assert_eq!(added.summary(), ["added tuning Hair sway"]);
}

#[test]
fn a_long_summary_says_how_much_it_left_out() {
    let base = model();
    let mut changed = base.clone();
    for i in 0..30 {
        changed
            .add_param_with_id(
                ParamId::new(format!("p{i:02}")).unwrap(),
                ModelParam {
                    name: Name::truncated("P"),
                    min: 0.0,
                    max: 1.0,
                    default: 0.0,
                },
            )
            .unwrap();
    }
    let summary = files(&file(&base), &file(&changed)).summary();
    assert_eq!(summary.len(), 20);
    assert_eq!(summary[0], "added param P");
    assert_eq!(summary[19], "and 11 more changes");
}

#[test]
fn a_rebuild_is_summed_up_by_kind_with_each_tuning_change_in_full() {
    let base = file(&model());
    let mut rebuilt = model();
    for i in 0..30 {
        rebuilt
            .add_param_with_id(
                ParamId::new(format!("p{i:02}")).unwrap(),
                ModelParam {
                    name: Name::truncated("P"),
                    min: 0.0,
                    max: 1.0,
                    default: 0.0,
                },
            )
            .unwrap();
    }
    let mut changed = file(&rebuilt);
    let body = changed
        .doc
        .nodes
        .iter_mut()
        .find(|n| n.id.as_str() == "body")
        .unwrap();
    let ClmNodeKind::Part(part) = &mut body.kind else {
        panic!("body is a part");
    };
    part.mesh.verts = vec![0.0; 8];
    let diff = files(&base, &changed).and(tuning(Some(&sway(Some(0.6))), Some(&sway(Some(0.25)))));
    assert_eq!(
        diff.rebuilt_summary("rig rebuilt"),
        [
            "rig rebuilt: 1 parts' meshes, 30 params",
            "Hair sway: tuning value 0.6 → 0.25",
        ]
    );
    assert_eq!(
        files(&base, &base).rebuilt_summary("rig rebuilt"),
        ["rig rebuilt, the same as before"]
    );
}

/// `base` with `body` named `name` and painted by a texture `tex-1` of
/// `bytes`.
fn painted(base: &ClmFile, name: &str, bytes: Vec<u8>) -> ClmFile {
    let mut file = base.clone();
    let texture = TexId::new("tex-1").unwrap();
    let body = file
        .doc
        .nodes
        .iter_mut()
        .find(|n| n.id.as_str() == "body")
        .unwrap();
    body.name = name.into();
    if let ClmNodeKind::Part(part) = &mut body.kind {
        part.albedo = Some(texture.clone());
    }
    file.textures.push(ClmTexture {
        id: texture,
        encoding: TextureEncoding::Png,
        alpha: TextureAlpha::Straight,
        data: bytes,
    });
    file
}

#[test]
fn a_repainted_texture_is_told_by_the_part_it_paints() {
    let base = file(&model());
    let before = painted(&base, "jacket-lapels", vec![1, 2, 3]);
    let after = painted(&base, "jacket-lapels", vec![1, 2, 4]);
    let diff = files(&before, &after);
    assert_eq!(diff.for_person(), ["Jacket lapels repainted"]);
    let summary = diff.summary();
    assert!(
        summary.iter().all(|l| !l.contains("tex-1")),
        "the summary names the part: {summary:?}"
    );
    let lines = diff.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("~ texture tex-1 data: 3 bytes"),
        "{lines:?}"
    );
}

#[test]
fn a_person_reads_one_line_per_part_in_plain_words() {
    let base = file(&model());
    let mut changed = base.clone();
    let body = changed
        .doc
        .nodes
        .iter_mut()
        .find(|n| n.id.as_str() == "body")
        .unwrap();
    body.z_order = 2.0;
    body.transform.translation[0] = 4.0;
    let ClmNodeKind::Part(part) = &mut body.kind else {
        panic!("body is a part");
    };
    part.mesh.verts = vec![0.0; 8];
    let lines = files(&base, &changed).for_person();
    assert_eq!(lines, ["Body: shape changed, moved, layer order changed"]);
    assert!(
        lines
            .iter()
            .all(|l| !l.contains("values") && !l.contains("body"))
    );

    let mut moved = base.clone();
    moved
        .doc
        .nodes
        .iter_mut()
        .find(|n| n.id.as_str() == "body")
        .unwrap()
        .transform
        .translation[1] = 1.0;
    assert_eq!(files(&base, &moved).for_person(), ["Body moved"]);
}

#[test]
fn a_person_reads_swing_and_tuning_as_what_they_do() {
    let base = model();
    let mut changed = base.clone();
    changed
        .set_motion_response(
            &node("hair"),
            MotionResponse {
                period_s: 0.8,
                ..MotionResponse::default()
            },
        )
        .unwrap();
    assert_eq!(
        files(&file(&base), &file(&changed)).for_person(),
        ["Hair: swings slower"]
    );

    let swing = |choice: &str| TuningSummary {
        controls: BTreeMap::from([(
            "hair_swing".to_owned(),
            Descriptor {
                name: "Hair swing".into(),
                description: "How the hair follows a turn".into(),
                control: Control::Choice {
                    options: vec!["livelier".into(), "looser".into()],
                    default: "livelier".into(),
                },
            },
        )]),
        selections: BTreeMap::from([("hair_swing".to_owned(), TuningValue::Choice(choice.into()))]),
    };
    assert_eq!(
        tuning(Some(&swing("livelier")), Some(&swing("looser"))).for_person(),
        ["Hair swing: livelier → looser"]
    );
    assert!(
        tuning(
            Some(&sway(Some(0.099_999_988_8))),
            Some(&sway(Some(0.099_999_879_1)))
        )
        .for_person()
        .is_empty(),
        "a value that reads the same says nothing"
    );
}

#[test]
fn a_person_reads_an_added_part_once_and_expressions_by_name() {
    let base = file(&model());
    let mut added = painted(&base, "Ribbon", vec![1]);
    added.doc.nodes.retain(|n| n.id.as_str() != "hair");
    assert_eq!(
        files(&base, &added).for_person(),
        ["Ribbon repainted and renamed", "Hair removed"]
    );

    let base = model();
    let mut changed = base.clone();
    changed
        .extension_or_default::<Expressions>()
        .unwrap()
        .insert(
            Group::Expression,
            Expression::new("smile", vec![Setting::control("mouth.smile", 0.5)]),
        );
    assert_eq!(
        files(&file(&base), &file(&changed)).for_person(),
        ["Expression “smile” added"]
    );
}

#[test]
fn a_person_reads_a_part_s_copies_as_the_part_and_a_rework_of_movement_as_one_line() {
    let changed = |kind, name: &str, fields| Change {
        kind,
        item: Some(name.replace(' ', "-")),
        name: Some(name.into()),
        what: What::Changed,
        fields,
    };
    let mut diff = Diff::default();
    diff.changes = vec![
        changed(Kind::Mesh, "forearm-l", vec![field("verts", "a", "b")]),
        changed(
            Kind::Mesh,
            "forearm-l front pitch back",
            vec![field("verts", "a", "b")],
        ),
        changed(
            Kind::Texture,
            "forearm-l front",
            vec![field("data", "a", "b")],
        ),
        changed(Kind::Texture, "forearm-r", vec![field("data", "a", "b")]),
    ];
    for part in ["arm", "leg", "neck", "head", "hip", "chest", "tail"] {
        diff.changes
            .push(changed(Kind::Binding, part, vec![field("cells", "a", "b")]));
    }
    assert_eq!(
        diff.for_person(),
        [
            "Left forearm: repainted, shape changed",
            "Right forearm repainted",
            "Movement reworked on 7 parts and controls",
        ]
    );
}

#[test]
fn a_person_reads_a_control_by_its_label_and_a_param_whole() {
    let changed = |name: &str| Change {
        kind: Kind::Param,
        item: Some(name.to_owned()),
        name: Some(name.to_owned()),
        what: What::Changed,
        fields: vec![field("default", "0", "1")],
    };
    let mut diff = Diff::default();
    diff.changes = vec![changed("head_yaw"), changed("back_hair_strand_3_bend_4_z")];
    assert_eq!(
        diff.for_person(),
        [
            "Head turn: rest value changed",
            "Back hair strand 3 bend 4 z: rest value changed",
        ]
    );
}

#[test]
fn a_person_reads_a_rebuild_once_and_then_what_they_see_or_chose() {
    let base = file(&model());
    let before = painted(&base, "jacket-lapels", vec![1, 2, 3]);
    let mut after = painted(&base, "jacket-lapels", vec![1, 2, 4]);
    let body = after
        .doc
        .nodes
        .iter_mut()
        .find(|n| n.id.as_str() == "body")
        .unwrap();
    if let ClmNodeKind::Part(part) = &mut body.kind {
        part.mesh.verts = vec![0.0; 8];
    }
    let diff = files(&before, &after).and(tuning(Some(&sway(Some(0.6))), Some(&sway(Some(0.25)))));
    assert_eq!(
        diff.rebuilt_for_person("rig rebuilt from other layers"),
        [
            "Rig rebuilt from other layers",
            "Jacket lapels repainted",
            "Hair sway: 0.6 → 0.25",
        ],
        "shapes made again are the rebuild's, not said part by part"
    );
}
