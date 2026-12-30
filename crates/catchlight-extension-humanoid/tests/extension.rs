#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]
//! `catchlight.humanoid` as a maintained extension: its codec, the core's
//! upkeep of its reference table, its check, and posing a puppet.

use catchlight_core::extension::{Extension, IdRef, Payload, RawExtension, register_official};
use catchlight_core::{
    ExtensionValue, Model, ModelNode, ModelNodeKind, ModelParam, MotionResponse, Name, NodeId,
    ParamId, Puppet, ResponseInput, ResponseSource,
};
use catchlight_extension_humanoid::{CONTROLS, ControlMapping, ControlValues, HeadGaze, Humanoid};

fn pid(s: &str) -> ParamId {
    ParamId::new(s).unwrap()
}

fn map(param: &str, stops: [f32; 3]) -> ControlMapping {
    ControlMapping {
        param: pid(param),
        stops,
        travel: None,
    }
}

/// Params `smile` (-1..1, default 0), `jaw` (0..1, default 0.2), `brow`
/// (-1..1), and `sway`, which a motion response driven by `brow` writes.
fn rig() -> Model {
    let mut model = Model::new();
    for (p, min, max, default) in [
        ("smile", -1.0, 1.0, 0.0),
        ("jaw", 0.0, 1.0, 0.2),
        ("brow", -1.0, 1.0, 0.0),
        ("sway", -1.0, 1.0, 0.0),
    ] {
        model
            .add_param_with_id(
                pid(p),
                ModelParam::new(Name::truncated(p), min, max, default),
            )
            .unwrap();
    }
    let root = model.root().unwrap().clone();
    model
        .add_node_with_id(
            NodeId::new("spring").unwrap(),
            &root,
            ModelNode::new(
                "spring",
                ModelNodeKind::MotionResponse(MotionResponse {
                    inputs: vec![ResponseInput {
                        source: ResponseSource::PoseParam { param: pid("brow") },
                        gain: 1.0,
                    }],
                    output_param: Some(pid("sway")),
                    ..MotionResponse::default()
                }),
            ),
        )
        .unwrap();
    model
}

fn mappings(model: &Model) -> Vec<(String, ControlMapping)> {
    model
        .extension::<Humanoid>()
        .unwrap()
        .mappings()
        .map(|(name, m)| (name.to_owned(), m))
        .collect()
}

#[test]
fn the_standard_controls_are_distinct_and_list_the_two_sided_ones_first() {
    let mut names: Vec<_> = CONTROLS.iter().map(|c| c.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), CONTROLS.len());
    assert!(
        CONTROLS
            .windows(2)
            .all(|pair| !(pair[0].one_sided && !pair[1].one_sided))
    );
}

#[test]
fn mappings_round_trip_exactly_through_a_file_as_a_json_payload() {
    let mut model = rig();
    let humanoid = model.extension_or_default::<Humanoid>().unwrap();
    humanoid.set("mouth_smile", map("smile", [-1.0, 0.0, 1.0]));
    humanoid.set("mouth_open", map("jaw", [0.1, 0.2, 0.9]));
    humanoid.set("tail_wag", map("smile", [0.3, f32::from_bits(1), -0.7]));

    let Some(ExtensionValue::Maintained(raw)) = model.extensions().get(Humanoid::KEY) else {
        panic!("not maintained");
    };
    assert_eq!(raw.version, Humanoid::VERSION);
    assert_eq!(
        raw.refs,
        [IdRef::Param(pid("jaw")), IdRef::Param(pid("smile"))],
        "one table entry per param, in name order of first use"
    );
    let Payload::Json(json) = &raw.payload else {
        panic!("not JSON");
    };
    assert_eq!(
        json["controls"]["mouth_open"],
        serde_json::json!({"param": 0, "stops": [0.1f32, 0.2f32, 0.9f32]})
    );

    let decoded = Humanoid::decode(raw.clone()).unwrap();
    assert_eq!(&decoded, model.extension::<Humanoid>().unwrap());
    assert_eq!(decoded.encode(), *raw);

    let reopened = Model::from_clm_bytes(&model.to_clm_bytes().unwrap()).unwrap();
    assert_eq!(mappings(&reopened), mappings(&model));
    assert_eq!(
        reopened
            .extension::<Humanoid>()
            .unwrap()
            .mapping("tail_wag")
            .unwrap()
            .stops[1]
            .to_bits(),
        1
    );
}

#[test]
fn where_the_head_points_round_trips_and_older_data_has_none() {
    let mut humanoid = Humanoid::default();
    let Payload::Json(json) = humanoid.encode().payload else {
        panic!("not JSON");
    };
    assert_eq!(json, serde_json::json!({"controls": {}}));

    let head = HeadGaze {
        yaw: [-1.03, 0.37],
        pitch: [-0.4, 0.4],
    };
    humanoid.set_head_gaze(Some(head));
    let read = Humanoid::decode(humanoid.encode()).unwrap();
    assert_eq!(read.head_gaze(), Some(head));

    let yaw = [f32::NAN, 0.7];
    humanoid.set_head_gaze(Some(HeadGaze { yaw, ..head }));
    assert_eq!(humanoid.head_gaze(), None);

    let old = RawExtension {
        version: 2,
        refs: Vec::new(),
        payload: Payload::Json(json),
    };
    let old = Humanoid::decode(Humanoid::migrate(2, old).unwrap()).unwrap();
    assert_eq!(old.head_gaze(), None);
}

#[test]
fn a_non_finite_stop_survives_a_file_as_nan() {
    let mut model = rig();
    model
        .extension_or_default::<Humanoid>()
        .unwrap()
        .set("mouth_smile", map("smile", [f32::NAN, 0.0, 1.0]));
    let reopened = Model::from_clm_bytes(&model.to_clm_bytes().unwrap()).unwrap();
    let stops = reopened
        .extension::<Humanoid>()
        .unwrap()
        .mapping("mouth_smile")
        .unwrap()
        .stops;
    assert!(stops[0].is_nan());
    assert_eq!(stops[1..], [0.0, 1.0]);
}

#[test]
fn set_replaces_by_control_and_keeps_the_table_compact() {
    let mut humanoid = Humanoid::default();
    assert!(
        humanoid
            .set("mouth_open", map("jaw", [0.0, 0.0, 1.0]))
            .is_none()
    );
    let old = humanoid
        .set("mouth_open", map("smile", [0.0, 0.0, 1.0]))
        .unwrap();
    assert_eq!(old.param, pid("jaw"));
    assert_eq!(humanoid.refs(), [IdRef::Param(pid("smile"))]);
    humanoid.set("mouth_smile", map("smile", [-1.0, 0.0, 1.0]));
    assert_eq!(
        humanoid.controls_for(&pid("smile")).collect::<Vec<_>>(),
        ["mouth_open", "mouth_smile"]
    );
    humanoid.remove("mouth_open").unwrap();
    humanoid.remove("mouth_smile").unwrap();
    assert!(humanoid.refs().is_empty());
    assert!(humanoid.is_empty());
}

#[test]
fn a_renamed_param_carries_its_mapping_and_a_deleted_one_drops_it() {
    let mut model = rig();
    let humanoid = model.extension_or_default::<Humanoid>().unwrap();
    humanoid.set("mouth_smile", map("smile", [-1.0, 0.0, 1.0]));
    humanoid.set("mouth_open", map("jaw", [0.0, 0.0, 1.0]));
    model.rename_param_id(&pid("smile"), pid("grin")).unwrap();
    assert_eq!(
        model
            .extension::<Humanoid>()
            .unwrap()
            .mapping("mouth_smile")
            .unwrap()
            .param,
        pid("grin")
    );
    model.delete_param(&pid("jaw")).unwrap();
    let humanoid = model.extension::<Humanoid>().unwrap();
    assert!(humanoid.mapping("mouth_open").is_none());
    assert_eq!(humanoid.len(), 1);
    assert_eq!(humanoid.refs(), [IdRef::Param(pid("grin"))]);
}

fn codes(model: &Model) -> Vec<String> {
    let mut codes: Vec<String> = model
        .extension_warnings()
        .into_iter()
        .map(|w| w.warning.code.into_owned())
        .collect();
    codes.sort();
    codes
}

#[test]
fn check_warns_of_shared_driven_nonstandard_and_non_finite_mappings() {
    register_official::<Humanoid>().unwrap();
    let mut model = rig();
    let humanoid = model.extension_or_default::<Humanoid>().unwrap();
    humanoid.set("mouth_smile", map("smile", [-1.0, 0.0, 1.0]));
    humanoid.set("mouth_width", map("smile", [-1.0, 0.0, 1.0]));
    humanoid.set("head_yaw", map("sway", [-1.0, 0.0, 1.0]));
    humanoid.set("tail_wag", map("brow", [-1.0, 0.0, 1.0]));
    humanoid.set("mouth_open", map("jaw", [0.0, f32::INFINITY, 1.0]));
    assert_eq!(
        codes(&model),
        [
            "catchlight.humanoid/driven-param",
            "catchlight.humanoid/non-finite-stop",
            "catchlight.humanoid/nonstandard-control",
            "catchlight.humanoid/shared-param",
        ]
    );
}

#[test]
fn check_leaves_missing_params_to_the_core() {
    register_official::<Humanoid>().unwrap();
    let mut model = rig();
    model
        .extension_or_default::<Humanoid>()
        .unwrap()
        .set("mouth_open", map("ghost", [0.0, 0.0, 1.0]));
    assert_eq!(codes(&model), ["catchlight/dangling-reference"]);
}

fn puppet_with(model: &Model, humanoid: Humanoid) -> (Model, Puppet) {
    let mut model = model.clone();
    *model.extension_or_default::<Humanoid>().unwrap() = humanoid;
    let puppet = Puppet::new(&model);
    (model, puppet)
}

#[test]
fn pose_interpolates_between_stops_even_outside_the_range_or_descending() {
    let mut humanoid = Humanoid::default();
    // Beyond the param's -1..1, and descending.
    humanoid.set("mouth_smile", map("smile", [1.5, 0.5, -2.0]));
    // A 0 stop that is not jaw's default of 0.2.
    humanoid.set("mouth_open", map("jaw", [0.0, 0.6, 1.0]));
    let (_, mut puppet) = puppet_with(&rig(), humanoid.clone());
    let mut at = |smile: f32, open: f32| {
        let controls: ControlValues = [("mouth_smile", smile), ("mouth_open", open)]
            .into_iter()
            .collect();
        humanoid.pose(&controls, &mut puppet);
        (
            puppet.param_value_posed(&pid("smile")).unwrap(),
            puppet.param_value_posed(&pid("jaw")).unwrap(),
        )
    };
    assert_eq!(at(-1.0, 0.0), (1.5, 0.6));
    assert_eq!(at(-0.5, 0.5), (1.0, 0.8));
    assert_eq!(at(0.5, 1.0), (-0.75, 1.0));
    assert_eq!(at(1.0, 1.0), (-2.0, 1.0));
    // Inputs clamp to the control's range; mouth_open is one-sided.
    assert_eq!(at(7.0, -1.0), (-2.0, 0.6));
}

#[test]
fn an_unset_control_leaves_its_param_and_a_driven_param_is_skipped() {
    let mut humanoid = Humanoid::default();
    humanoid.set("mouth_smile", map("smile", [-1.0, 0.0, 1.0]));
    humanoid.set("mouth_open", map("jaw", [0.0, 0.0, 1.0]));
    humanoid.set("head_yaw", map("sway", [-1.0, 0.0, 1.0]));
    let (_, mut puppet) = puppet_with(&rig(), humanoid.clone());
    assert!(puppet.is_driven(&pid("sway")));
    puppet.set_param_value(&pid("jaw"), 0.33);

    let mut controls = ControlValues::new();
    controls.set("mouth_smile", 0.5);
    controls.set("head_yaw", 1.0);
    humanoid.pose(&controls, &mut puppet);
    assert_eq!(puppet.param_value_posed(&pid("smile")), Some(0.5));
    assert_eq!(puppet.param_value_posed(&pid("jaw")), Some(0.33));
    assert_eq!(puppet.param_value_posed(&pid("sway")), None);
}

#[test]
fn check_leaves_removed_params_to_the_core() {
    use catchlight_core::extension::{RawExtension, RemovedRef};

    let humanoid = Humanoid::decode(RawExtension {
        version: 1,
        refs: vec![IdRef::Removed(RemovedRef::Param(pid("jaw")))],
        payload: Payload::Json(serde_json::json!({
            "controls": {"mouth_open": {"param": 0, "stops": [0.0, 0.0, 1.0]}}
        })),
    })
    .unwrap();
    assert!(humanoid.mapping("mouth_open").is_none());
    assert!(humanoid.check(&rig()).is_empty());
}

#[test]
fn copying_values_over_others_leaves_exactly_the_source() {
    let source: ControlValues = [("mouth_open", 0.5), ("tail_wag", -0.25)]
        .into_iter()
        .collect();
    let mut copy: ControlValues = [("mouth_open", 1.0), ("head_yaw", 0.75)]
        .into_iter()
        .collect();
    copy.clone_from(&source);
    assert_eq!(copy, source);
}

#[test]
fn limb_controls_mapped_before_they_were_standard_load_as_standard() {
    let raw = RawExtension {
        version: 2,
        refs: vec![IdRef::Param(pid("smile")), IdRef::Param(pid("brow"))],
        payload: Payload::Json(serde_json::json!({
            "controls": {
                "elbow_left_bend": {"param": 0, "stops": [-1.0, 0.0, 1.0]},
                "shoulder_right_swing": {"param": 1, "stops": [-1.0, 0.0, 1.0]}
            }
        })),
    };
    let humanoid = Humanoid::decode(Humanoid::migrate(2, raw).unwrap()).unwrap();
    let elbow = humanoid.mapping("elbow_left_bend").unwrap();
    assert_eq!(elbow.param, pid("smile"));
    assert_eq!(elbow.travel, Some([-12.0, 12.0]));
    assert!(humanoid.check(&rig()).is_empty());
    for joint in [
        "shoulder_{}_swing",
        "elbow_{}_bend",
        "wrist_{}_bend",
        "knee_{}_bend",
        "ankle_{}_bend",
    ] {
        for side in ["left", "right"] {
            let name = joint.replace("{}", side);
            let control = catchlight_extension_humanoid::control(&name);
            assert!(control.is_some_and(|c| !c.one_sided), "{name}");
        }
    }
}

/// Older data, as version 3 wrote it.
fn older(controls: serde_json::Value, head_gaze: Option<serde_json::Value>) -> RawExtension {
    let mut payload = serde_json::json!({"controls": controls});
    if let Some(head) = head_gaze {
        payload["head_gaze"] = head;
    }
    let refs = ["turn", "jaw"].map(|p| IdRef::Param(pid(p)));
    RawExtension {
        version: 3,
        refs: refs.to_vec(),
        payload: Payload::Json(payload),
    }
}

#[test]
fn older_mappings_take_the_travel_the_auto_rig_usually_builds() {
    let stops = [-1.0, 0.0, 1.0];
    let controls = serde_json::json!({
        "head_yaw": {"param": 0, "stops": stops},
        "head_roll": {"param": 0, "stops": stops},
        "body_move_x": {"param": 0, "stops": stops},
        "mouth_open": {"param": 1, "stops": stops},
        "tail_wag": {"param": 1, "stops": stops},
    });
    let read = |raw| Humanoid::decode(Humanoid::migrate(3, raw).unwrap()).unwrap();
    let travel = |humanoid: &Humanoid, name: &str| humanoid.mapping(name).unwrap().travel;
    let old = read(older(controls.clone(), None));
    for control in CONTROLS.iter().filter(|c| old.mapping(c.name).is_some()) {
        let usual = control.travel.map(|t| t.usual);
        assert_eq!(travel(&old, control.name), usual, "{}", control.name);
    }
    assert_eq!(travel(&old, "head_roll"), Some([-15.0, 15.0]));
    assert_eq!(travel(&old, "tail_wag"), None);

    // The data already said how far this head turns.
    let head = serde_json::json!({"yaw": [-0.8, 0.4], "pitch": [-0.2, 0.2]});
    let turned = read(older(controls.clone(), Some(head)));
    assert_eq!(travel(&turned, "head_yaw"), Some([-36.0, 18.0]));
    assert_eq!(travel(&turned, "head_roll"), Some([-15.0, 15.0]));

    let current = older(controls, None);
    let error = Humanoid::decode(current).unwrap_err().to_string();
    assert!(error.contains("must say how far"), "{error}");
}

#[test]
fn a_gesture_in_degrees_takes_each_model_as_far_as_it_goes() {
    let mut humanoid = Humanoid::default();
    let mut map_with = |travel| {
        let mapping = ControlMapping {
            travel,
            ..map("turn", [-1.0, 0.0, 1.0])
        };
        humanoid.set("head_roll", mapping);
        let values = [0.0, 5.0, -5.0, 90.0, -90.0].map(|t| humanoid.value_for("head_roll", t));
        (
            values.map(Option::unwrap),
            humanoid.travel_at("head_roll", -0.5),
        )
    };
    assert_eq!(
        map_with(Some([-20.0, 10.0])),
        ([0.0, 0.5, -0.25, 1.0, -1.0], Some(-10.0))
    );
    // One that was built the wrong way round still tilts as asked.
    assert_eq!(
        map_with(Some([10.0, -10.0])),
        ([0.0, -0.5, 0.5, -1.0, 1.0], Some(5.0))
    );
    assert_eq!(map_with(Some([f32::NAN, 1.0])).1, Some(-7.5));

    assert_eq!(humanoid.value_for("head_yaw", 5.0), None);
    humanoid.set("mouth_open", map("jaw", [0.0, 0.0, 1.0]));
    assert_eq!(humanoid.value_for("mouth_open", 5.0), None);
}
