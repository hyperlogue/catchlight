#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]
//! Measuring the marked zones and landmarks in whatever pose the puppet
//! holds.

use catchlight_core::extension::{Extension, IdRef, Payload, RawExtension, register_official};
use catchlight_core::formats::clm::{ClmIndices, ClmMesh};
use catchlight_core::geometry::Bounds2;
use catchlight_core::geometry::EvaluatedGeometry;
use catchlight_core::{
    BindingKey, BindingTarget, ExtensionValue, Model, ModelNode, ModelNodeKind, ModelParam,
    ModelPart, Name, NodeId, ParamId, Puppet, ScalarTarget, SlotId, Vec2,
};
use catchlight_extension_humanoid::authoring::{self, AuthoringError, MarkKeys};
use catchlight_extension_humanoid::{Band, Body, Humanoid, Landmark, Zone, codes};

const KNOWN: MarkKeys = MarkKeys::StandardOrCustom;

fn rect(min: [f32; 2], max: [f32; 2]) -> ClmMesh {
    ClmMesh {
        verts: vec![
            min[0], min[1], max[0], min[1], max[0], max[1], min[0], max[1],
        ],
        uvs: vec![],
        indices: ClmIndices::U16(vec![0, 1, 2, 0, 2, 3]),
        origin: [0.0, 0.0],
    }
}

fn nid(id: &str) -> NodeId {
    NodeId::new(id).unwrap()
}

/// A body from y 0 to 8 and, in a `top` group, a head from 8 to 10 and a
/// hat from 10 to 11. The `turn` param slides the head and hat a unit
/// either way.
fn figure() -> Model {
    register_official::<Humanoid>().ok();
    let mut model = Model::new();
    let root = model.root().unwrap().clone();
    let turn = ParamId::new("turn").unwrap();
    model
        .add_param_with_id(
            turn.clone(),
            ModelParam::new(Name::truncated("turn"), -1.0, 1.0, 0.0),
        )
        .unwrap();
    model
        .add_node_with_id(
            nid("top"),
            &root,
            ModelNode::new("top", ModelNodeKind::Group),
        )
        .unwrap();
    for (name, parent, min, max, slide) in [
        ("body", root.clone(), [-3.0, 0.0], [3.0, 8.0], 0.0),
        ("head", nid("top"), [-1.0, 8.0], [1.0, 10.0], 1.0),
        ("hat", nid("top"), [-0.5, 10.0], [0.5, 11.0], 1.0),
    ] {
        let id = nid(name);
        model
            .add_node_with_id(
                id.clone(),
                &parent,
                ModelNode::new(name, ModelNodeKind::Part(ModelPart::new(rect(min, max)))),
            )
            .unwrap();
        if slide != 0.0 {
            let key = BindingKey::new(turn.clone(), id, BindingTarget::Scalar(ScalarTarget::Tx));
            model
                .add_binding_with_positions(&key, vec![vec![0.0, 0.5, 1.0]])
                .unwrap();
            for (cell, value) in [(0, -slide), (1, 0.0), (2, slide)] {
                model.set_binding_key(&key, [cell, 0], value).unwrap();
            }
        }
    }
    model
}

fn b(min: [f32; 2], max: [f32; 2]) -> Bounds2 {
    Bounds2 {
        min: Vec2::from(min),
        max: Vec2::from(max),
    }
}

/// Everything measured with `turn` at `value`.
fn turned(model: &Model, value: f32) -> Body {
    let mut puppet = Puppet::new(model);
    puppet.set_param_value(&ParamId::new("turn").unwrap(), value);
    puppet.tick(model, 0.0);
    let geometry = EvaluatedGeometry::new(model, &puppet).unwrap();
    Body::measure(model, &geometry).unwrap()
}

fn rest_geometry_band(model: &Model, landmark: Landmark) -> Option<Bounds2> {
    let mut puppet = Puppet::new(model);
    puppet.tick(model, 0.0);
    let geometry = EvaluatedGeometry::new(model, &puppet).unwrap();
    Body::head_down_to(model, &geometry, landmark).unwrap()
}

#[test]
fn unmarked_only_the_full_body_is_known_and_it_is_every_part() {
    let body = Body::at_rest(&figure()).unwrap();
    assert_eq!(body.head, None);
    assert_eq!(body.chest, None);
    assert_eq!(body.full_body, Some(b([-3.0, 0.0], [3.0, 11.0])));
}

#[test]
fn a_marked_head_follows_the_pose() {
    let mut model = figure();
    authoring::mark_zone(&mut model, Zone::Head.name(), &[nid("head")], KNOWN).unwrap();
    assert_eq!(
        Body::at_rest(&model).unwrap().head,
        Some(b([-1.0, 8.0], [1.0, 10.0]))
    );
    let body = turned(&model, 1.0);
    assert_eq!(body.head, Some(b([0.0, 8.0], [2.0, 10.0])));
    assert_eq!(body.get(Zone::Head), body.head);
}

#[test]
fn a_part_drawn_fully_transparent_widens_no_zone() {
    let mut model = figure();
    let mut mask = ModelPart::new(rect([-4.0, 6.0], [4.0, 12.0]));
    mask.opacity = 0.0;
    model
        .add_node_with_id(
            nid("mask"),
            &nid("top"),
            ModelNode::new("mask", ModelNodeKind::Part(mask)),
        )
        .unwrap();
    authoring::mark_zone(&mut model, Zone::Head.name(), &[nid("top")], KNOWN).unwrap();
    assert_eq!(
        Body::at_rest(&model).unwrap().head,
        Some(b([-1.0, 8.0], [1.0, 11.0]))
    );
}

#[test]
fn a_marked_group_covers_every_part_under_it_and_a_list_covers_them_all() {
    let mut model = figure();
    authoring::mark_zone(&mut model, Zone::Head.name(), &[nid("top")], KNOWN).unwrap();
    authoring::mark_zone(
        &mut model,
        Zone::FullBody.name(),
        &[nid("body"), nid("head")],
        KNOWN,
    )
    .unwrap();
    let body = turned(&model, -1.0);
    assert_eq!(body.head, Some(b([-2.0, 8.0], [0.0, 11.0])));
    // A marked full body is exactly what was marked: the hat is left out.
    assert_eq!(body.full_body, Some(b([-3.0, 0.0], [3.0, 10.0])));
}

#[test]
fn a_landmark_is_its_vertex_wherever_the_pose_puts_it() {
    let mut model = figure();
    // The head's vertex 0 is its bottom-left corner, (-1, 8) at rest.
    authoring::mark_landmark_at(&mut model, Landmark::Chest.name(), &nid("head"), 0, KNOWN)
        .unwrap();
    assert_eq!(
        Body::at_rest(&model).unwrap().chest,
        Some(Vec2::new(-1.0, 8.0))
    );
    let body = turned(&model, 1.0);
    assert_eq!(body.point(Landmark::Chest), Some(Vec2::new(0.0, 8.0)));
    assert_eq!(
        model
            .slot(&nid("head"), &SlotId::new("landmark-chest").unwrap())
            .unwrap()
            .vertex(),
        Some(0)
    );
}

#[test]
fn a_shot_down_to_a_landmark_spans_the_art_between_it_and_the_crown() {
    let mut model = figure();
    authoring::mark_zone(&mut model, Zone::Head.name(), &[nid("top")], KNOWN).unwrap();
    assert_eq!(
        rest_geometry_band(&model, Landmark::Chest),
        None,
        "no chest yet"
    );
    // The body's vertex 3 is its top-left corner, (-3, 8); vertex 0 is
    // its bottom-left, (-3, 0).
    authoring::mark_landmark_at(&mut model, Landmark::Chest.name(), &nid("body"), 3, KNOWN)
        .unwrap();
    authoring::mark_landmark_at(&mut model, Landmark::Waist.name(), &nid("body"), 0, KNOWN)
        .unwrap();
    assert_eq!(
        rest_geometry_band(&model, Landmark::Chest),
        Some(b([-3.0, 8.0], [3.0, 11.0]))
    );
    assert_eq!(
        rest_geometry_band(&model, Landmark::Waist),
        Some(b([-3.0, 0.0], [3.0, 11.0]))
    );
}

#[test]
fn a_part_is_in_every_zone_marked_at_or_over_it() {
    let mut model = figure();
    let parts = [nid("body"), nid("head"), nid("hat")];
    let zones = |model: &Model| Body::zones_of(model, &parts);
    assert_eq!(
        zones(&model),
        [["full_body"], ["full_body"], ["full_body"]],
        "unmarked, the full body is every part"
    );

    authoring::mark_zone(&mut model, Zone::Head.name(), &[nid("top")], KNOWN).unwrap();
    authoring::mark_zone(&mut model, "mystudio.hat", &[nid("hat")], KNOWN).unwrap();
    assert_eq!(
        zones(&model),
        [
            vec!["full_body"],
            vec!["full_body", "head"],
            vec!["full_body", "head", "mystudio.hat"],
        ]
    );

    let marked = [nid("body"), nid("head")];
    authoring::mark_zone(&mut model, Zone::FullBody.name(), &marked, KNOWN).unwrap();
    assert_eq!(
        zones(&model)[2],
        ["head", "mystudio.hat"],
        "a marked full body leaves out what is not under it"
    );
}

#[test]
fn a_point_is_banded_by_height_against_the_chest_and_the_waist() {
    let mut model = figure();
    let band = |model: &Model, y: f32| {
        let mut puppet = Puppet::new(model);
        puppet.tick(model, 0.0);
        let geometry = EvaluatedGeometry::new(model, &puppet).unwrap();
        Body::band(model, &geometry, Vec2::new(9.0, y)).unwrap()
    };
    // The body's vertex 3 is its top-left corner, (-3, 8); vertex 0 is
    // its bottom-left, (-3, 0).
    authoring::mark_landmark_at(&mut model, Landmark::Chest.name(), &nid("body"), 3, KNOWN)
        .unwrap();
    assert_eq!(band(&model, 9.0), None, "no waist yet");
    authoring::mark_landmark_at(&mut model, Landmark::Waist.name(), &nid("body"), 0, KNOWN)
        .unwrap();
    assert_eq!(band(&model, 9.0), Some(Band::AboveChest));
    assert_eq!(band(&model, 8.0), Some(Band::ChestToWaist));
    assert_eq!(band(&model, 0.0), Some(Band::ChestToWaist));
    assert_eq!(band(&model, -0.5), Some(Band::BelowWaist));

    authoring::mark_landmark_at(&mut model, Landmark::Chest.name(), &nid("body"), 0, KNOWN)
        .unwrap();
    assert_eq!(band(&model, 9.0), None, "a chest no higher than the waist");
}

#[test]
fn marking_refuses_what_the_model_lacks_and_unmarking_the_last_removes_the_data() {
    let mut model = figure();
    assert_eq!(
        authoring::mark_zone(&mut model, Zone::Head.name(), &[nid("tail")], KNOWN),
        Err(AuthoringError::NoNode(nid("tail")))
    );
    assert!(matches!(
        authoring::mark_zone(&mut model, Zone::Head.name(), &[], KNOWN),
        Err(AuthoringError::EmptyZone(_))
    ));
    assert!(matches!(
        authoring::check_zone_key("haed", KNOWN),
        Err(AuthoringError::NonstandardZone {
            nearest: Some("head"),
            ..
        })
    ));
    assert!(matches!(
        authoring::check_landmark_key("chset", KNOWN),
        Err(AuthoringError::NonstandardLandmark {
            nearest: Some("chest"),
            ..
        })
    ));
    assert_eq!(
        authoring::mark_landmark_at(&mut model, Landmark::Chest.name(), &nid("top"), 0, KNOWN),
        Err(AuthoringError::NotAPart(nid("top")))
    );
    assert_eq!(
        authoring::mark_landmark_at(&mut model, Landmark::Chest.name(), &nid("body"), 4, KNOWN),
        Err(AuthoringError::NoVertex {
            part: nid("body"),
            vertex: 4
        })
    );
    let missing = SlotId::new("nope").unwrap();
    assert_eq!(
        authoring::mark_landmark(
            &mut model,
            Landmark::Chest.name(),
            &nid("body"),
            &missing,
            KNOWN
        ),
        Err(AuthoringError::NoSlot {
            part: nid("body"),
            slot: missing
        })
    );
    assert!(
        model.extension::<Humanoid>().is_err(),
        "a refusal wrote data"
    );

    authoring::mark_zone(&mut model, Zone::Head.name(), &[nid("head")], KNOWN).unwrap();
    let replaced =
        authoring::mark_zone(&mut model, Zone::Head.name(), &[nid("top")], KNOWN).unwrap();
    assert_eq!(replaced, Some(vec![nid("head")]));
    authoring::mark_landmark_at(&mut model, Landmark::Waist.name(), &nid("body"), 0, KNOWN)
        .unwrap();
    assert_eq!(
        authoring::unmark_zone(&mut model, "head").unwrap(),
        [nid("top")]
    );
    assert!(
        model.extension::<Humanoid>().is_ok(),
        "the waist is still marked"
    );
    let slot = authoring::unmark_landmark(&mut model, "waist").unwrap();
    assert_eq!(
        slot,
        Some((nid("body"), SlotId::new("landmark-waist").unwrap()))
    );
    assert!(
        model.extension::<Humanoid>().is_err(),
        "an empty humanoid stays"
    );
    assert!(matches!(
        authoring::unmark_landmark(&mut model, "waist"),
        Err(AuthoringError::NotMarked(_))
    ));
}

#[test]
fn zones_and_landmarks_round_trip_through_a_file_as_references() {
    let mut model = figure();
    authoring::mark_zone(
        &mut model,
        Zone::Head.name(),
        &[nid("head"), nid("hat")],
        KNOWN,
    )
    .unwrap();
    authoring::mark_landmark_at(&mut model, Landmark::Chest.name(), &nid("body"), 3, KNOWN)
        .unwrap();
    let Some(ExtensionValue::Maintained(raw)) = model.extensions().get(Humanoid::KEY) else {
        panic!("not maintained");
    };
    assert_eq!(raw.version, Humanoid::VERSION);
    assert_eq!(
        raw.refs,
        [
            IdRef::Node(nid("head")),
            IdRef::Node(nid("hat")),
            IdRef::Slot(nid("body"), SlotId::new("landmark-chest").unwrap()),
        ]
    );
    let Payload::Json(json) = &raw.payload else {
        panic!("not JSON");
    };
    assert_eq!(json["zones"], serde_json::json!({"head": [0, 1]}));
    assert_eq!(json["landmarks"], serde_json::json!({"chest": 2}));
    let reopened = Model::from_clm_bytes(&model.to_clm_bytes().unwrap()).unwrap();
    let humanoid = reopened.extension::<Humanoid>().unwrap();
    assert_eq!(humanoid.zone("head"), Some(vec![nid("head"), nid("hat")]));
    assert_eq!(
        humanoid.landmark("chest"),
        Some((nid("body"), SlotId::new("landmark-chest").unwrap()))
    );
}

#[test]
fn version_one_data_reads_as_unmarked() {
    let raw = RawExtension {
        version: 1,
        refs: vec![IdRef::Param(ParamId::new("turn").unwrap())],
        payload: Payload::Json(serde_json::json!({
            "controls": {"head_yaw": {"param": 0, "stops": [-1.0, 0.0, 1.0]}}
        })),
    };
    let humanoid = Humanoid::decode(Humanoid::migrate(1, raw).unwrap()).unwrap();
    assert!(humanoid.mapping("head_yaw").is_some());
    assert_eq!(humanoid.zones().count(), 0);
    assert_eq!(humanoid.landmarks().count(), 0);
}

#[test]
fn check_reports_a_single_word_outside_the_standard_and_accepts_a_custom_key() {
    let mut humanoid = Humanoid::default();
    let slot = SlotId::new("tip").unwrap();
    humanoid.set_zone("mystudio.tail", [nid("body")]);
    humanoid.set_landmark("mystudio.tail_tip", nid("body"), slot.clone());
    assert_eq!(humanoid.check(&figure()), []);

    for (key, code) in [
        ("torso", codes::NONSTANDARD_ZONE),
        ("MyStudio.Tail", codes::NONSTANDARD_ZONE),
    ] {
        let mut humanoid = Humanoid::default();
        humanoid.set_zone(key, [nid("body")]);
        let found: Vec<_> = humanoid
            .check(&figure())
            .into_iter()
            .map(|w| w.code)
            .collect();
        assert_eq!(found, [code], "{key}");
    }
    let mut humanoid = Humanoid::default();
    humanoid.set_landmark("elbow", nid("body"), slot);
    let warnings = humanoid.check(&figure());
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].code, codes::NONSTANDARD_LANDMARK);
}

#[test]
fn an_edit_takes_custom_keys_and_takes_unknown_words_only_when_told_to() {
    const ANY: MarkKeys = MarkKeys::AllowNonstandard;
    for key in ["head", "mystudio.tail", "my_studio.v2.tail_tip"] {
        assert_eq!(authoring::check_zone_key(key, KNOWN), Ok(()), "{key}");
    }
    assert_eq!(
        authoring::check_zone_key("wings", KNOWN),
        Err(AuthoringError::NonstandardZone {
            name: "wings".into(),
            nearest: None
        })
    );
    assert_eq!(authoring::check_zone_key("wings", ANY), Ok(()));
    // A zone's key is no standard landmark, nor the other way round.
    assert!(authoring::check_landmark_key("head", KNOWN).is_err());
    let long = format!("mystudio.{}", "a".repeat(256));
    for key in [
        "",
        ".",
        "a.",
        ".a",
        "a..b",
        "Tail",
        "mystudio.Tail",
        "my-studio.tail",
        "my studio.tail",
        "mystudio.2tail",
        "_tail",
        "mystudio.尾",
        &long,
    ] {
        for keys in [KNOWN, ANY] {
            let refused = Err(AuthoringError::MalformedKey(key.to_string()));
            assert_eq!(authoring::check_zone_key(key, keys), refused);
            assert_eq!(authoring::check_landmark_key(key, keys), refused);
        }
    }
}

#[test]
fn custom_zones_and_landmarks_are_measured_by_key_in_any_pose() {
    let mut model = figure();
    authoring::mark_zone(&mut model, "mystudio.face", &[nid("head")], KNOWN).unwrap();
    authoring::mark_landmark_at(&mut model, "mystudio.jaw", &nid("head"), 0, KNOWN).unwrap();
    let mut model = Model::from_clm_bytes(&model.to_clm_bytes().unwrap()).unwrap();
    let mut puppet = Puppet::new(&model);
    puppet.set_param_value(&ParamId::new("turn").unwrap(), 1.0);
    puppet.tick(&model, 0.0);
    let geometry = EvaluatedGeometry::new(&model, &puppet).unwrap();
    let zone = |key| Body::zone_named(&model, &geometry, key).unwrap();
    assert_eq!(zone("mystudio.face"), Some(b([0.0, 8.0], [2.0, 10.0])));
    assert_eq!(zone("mystudio.tail"), None);
    assert_eq!(
        zone("full_body"),
        Body::zone(&model, &geometry, Zone::FullBody).unwrap()
    );
    assert_eq!(
        Body::landmark_named(&model, &geometry, "mystudio.jaw").unwrap(),
        Some(Vec2::new(0.0, 8.0))
    );
    authoring::unmark_zone(&mut model, "mystudio.face").unwrap();
    authoring::unmark_landmark(&mut model, "mystudio.jaw").unwrap();
    assert!(model.extension::<Humanoid>().is_err());
}

#[test]
fn references_of_the_wrong_kind_are_refused() {
    let param = IdRef::Param(ParamId::new("turn").unwrap());
    for payload in [
        serde_json::json!({"controls": {}, "zones": {"head": [0]}}),
        serde_json::json!({"controls": {}, "landmarks": {"chest": 0}}),
    ] {
        let raw = RawExtension {
            version: 2,
            refs: vec![param.clone()],
            payload: Payload::Json(payload),
        };
        assert!(Humanoid::decode(raw).is_err());
    }
}

#[test]
fn deleting_marked_nodes_and_slots_drops_them_and_whatever_they_emptied() {
    let mut model = figure();
    authoring::mark_zone(
        &mut model,
        Zone::Head.name(),
        &[nid("head"), nid("hat")],
        KNOWN,
    )
    .unwrap();
    authoring::mark_zone(&mut model, Zone::FullBody.name(), &[nid("body")], KNOWN).unwrap();
    authoring::mark_landmark_at(&mut model, Landmark::Chest.name(), &nid("body"), 3, KNOWN)
        .unwrap();
    authoring::mark_landmark_at(&mut model, Landmark::Waist.name(), &nid("head"), 0, KNOWN)
        .unwrap();
    model.delete_node(&nid("hat")).unwrap();
    model.delete_node(&nid("body")).unwrap();
    model
        .slot_delete(&nid("head"), &SlotId::new("landmark-waist").unwrap())
        .unwrap();
    // The first write after a removal reconciles.
    let humanoid = model.extension_mut::<Humanoid>().unwrap();
    assert_eq!(humanoid.zone("head"), Some(vec![nid("head")]));
    assert_eq!(humanoid.zone("full_body"), None);
    assert_eq!(humanoid.landmark("chest"), None);
    assert_eq!(humanoid.landmarks().count(), 0);
}

#[test]
fn a_landmark_on_an_emptied_slot_is_nowhere_and_warned_about() {
    let mut model = figure();
    authoring::mark_landmark_at(&mut model, Landmark::Chest.name(), &nid("body"), 3, KNOWN)
        .unwrap();
    model
        .slot_clear(&nid("body"), &SlotId::new("landmark-chest").unwrap())
        .unwrap();
    assert_eq!(Body::at_rest(&model).unwrap().chest, None);
    let warnings = model.extension::<Humanoid>().unwrap().check(&model);
    assert!(
        warnings.iter().any(|w| w.code == codes::UNFILLED_LANDMARK),
        "{warnings:?}"
    );
}

#[test]
fn lans_head_chest_and_waist_are_where_she_draws_them_and_move_with_her() {
    register_official::<Humanoid>().ok();
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/characters/lan.clm"
    ))
    .unwrap();
    let model = Model::from_clm_bytes(&bytes).unwrap();
    let rest = Body::at_rest(&model).unwrap();
    let head = rest.head.unwrap();
    // Her face part spans x -102..97, y 689..937; her long hair hangs to
    // y 348 and her feet reach y -941.
    assert!(head.min.x < -102.0 && head.max.x > 97.0, "{head:?}");
    assert!(head.min.y < 689.0 && head.min.y > 600.0, "{head:?}");
    let (chest, waist) = (rest.chest.unwrap(), rest.waist.unwrap());
    assert!(chest.y < head.min.y && waist.y < chest.y, "{chest} {waist}");
    assert!(waist.y > 300.0, "the waist is at her waistband: {waist}");
    assert!(rest.full_body.unwrap().min.y < -900.0);

    let humanoid = model.extension::<Humanoid>().unwrap();
    let mut controls = catchlight_extension_humanoid::ControlValues::new();
    controls.set("head_yaw", 1.0);
    controls.set("body_yaw", 1.0);
    let mut puppet = Puppet::new(&model);
    humanoid.pose(&controls, &mut puppet);
    puppet.tick(&model, 0.0);
    let geometry = EvaluatedGeometry::new(&model, &puppet).unwrap();
    let turned = Body::measure(&model, &geometry).unwrap();
    assert_ne!(
        turned.head, rest.head,
        "the head box stayed put as she turned"
    );
    let bust = Body::head_down_to(&model, &geometry, Landmark::Chest)
        .unwrap()
        .unwrap();
    assert_eq!(bust.max.y, turned.head.unwrap().max.y);
    assert_eq!(bust.min.y, turned.chest.unwrap().y);
}
