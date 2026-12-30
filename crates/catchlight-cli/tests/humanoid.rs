#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test aborts on a broken fixture"
)]

//! `humanoid` over copies of the committed fixtures. `two_param_grid` has
//! `param-0` in 0..1 resting at 0 and `param-1` in -2..2 resting at -2.

mod common;

use std::path::{Path, PathBuf};

use catchlight_core::{Model, NodeId, ParamId};
use catchlight_extension_humanoid::CONTROLS;
use catchlight_extension_humanoid::authoring::{self, ControlNames, MarkKeys};
use serde_json::{Value, json};

fn grid(tag: &str) -> PathBuf {
    common::copy_fixture("two_param_grid", &common::tmp(tag))
}

fn list(path: &Path) -> Value {
    let (code, stdout, stderr) = common::run(&["humanoid", "list", path.to_str().unwrap()]);
    assert_eq!(code, 0, "humanoid list: {stderr}");
    serde_json::from_str(&stdout).expect("json on stdout")
}

fn map(model: &mut Model, control: &str, param: &str, stops: Option<[f32; 3]>) {
    let param = ParamId::new(param).unwrap();
    authoring::map(
        model,
        control,
        &param,
        stops,
        None,
        ControlNames::StandardOnly,
    )
    .unwrap();
}

/// The first node with vertex slots, which a landmark can be pinned to.
fn a_part(path: &Path) -> NodeId {
    let model = Model::from_clm_bytes(&common::read(path)).unwrap();
    model
        .nodes_in_order()
        .into_iter()
        .find(|id| model.slots(id).is_some())
        .unwrap()
}

#[test]
fn controls_lists_the_standard_controls_without_a_file() {
    let (code, stdout, stderr) = common::run(&["humanoid", "controls"]);
    assert_eq!(code, 0, "{stderr}");
    let listed: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert_eq!(listed.len(), CONTROLS.len());
    assert_eq!(
        listed[0],
        json!({"name": "head_yaw", "one_sided": false, "control_range": [-1.0, 1.0], "travel_unit": "degrees"})
    );
    assert!(
        listed.contains(
            &json!({"name": "mouth_open", "one_sided": true, "control_range": [0.0, 1.0]})
        )
    );
}

#[test]
fn list_reports_mappings_unmapped_and_warnings() {
    let path = grid("humanoid-list");
    common::edit(&path, |model| {
        map(model, "mouth_open", "param-0", Some([-0.5, 0.0, 0.75]));
        map(model, "mouth_smile", "param-0", None);
    });

    let listing = list(&path);
    assert_eq!(
        listing["mappings"],
        json!([
            {"control": "mouth_open", "param": "param-0", "stops": [-0.5, 0.0, 0.75], "control_range": [0.0, 1.0]},
            {"control": "mouth_smile", "param": "param-0", "stops": [0.0, 0.0, 1.0], "control_range": [-1.0, 1.0]},
        ])
    );
    let unmapped = listing["unmapped"].as_array().unwrap();
    assert_eq!(unmapped.len(), CONTROLS.len() - 2);
    assert!(!unmapped.contains(&json!("mouth_open")));
    assert_eq!(
        listing["warnings"][0]["code"],
        "catchlight.humanoid/shared-param"
    );
    assert!(
        listing["warnings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("param-0")
    );
}

#[test]
fn list_reports_zones_and_the_slots_landmarks_are_pinned_to() {
    let path = grid("humanoid-zones");
    let part = a_part(&path);
    common::edit(&path, |model| {
        let keys = MarkKeys::StandardOrCustom;
        authoring::mark_zone(model, "head", std::slice::from_ref(&part), keys).unwrap();
        authoring::mark_landmark_at(model, "chest", &part, 0, keys).unwrap();
    });

    let listing = list(&path);
    assert_eq!(
        listing["zones"],
        json!([{"zone": "head", "nodes": [part.as_str()]}])
    );
    assert_eq!(
        listing["landmarks"],
        json!([{
            "landmark": "chest",
            "slot": {"part": part.as_str(), "slot": "landmark-chest", "vertex": 0},
        }])
    );
    assert_eq!(listing["warnings"], json!([]));
}

#[test]
fn list_warns_of_an_unknown_mark_word_but_not_of_a_custom_key() {
    let path = grid("humanoid-custom-keys");
    let part = a_part(&path);
    common::edit(&path, |model| {
        let keys = MarkKeys::StandardOrCustom;
        authoring::mark_zone(model, "mystudio.tail", std::slice::from_ref(&part), keys).unwrap();
        authoring::mark_landmark_at(model, "mystudio.tail_tip", &part, 0, keys).unwrap();
    });
    let listing = list(&path);
    assert_eq!(listing["zones"][0]["zone"], "mystudio.tail");
    assert_eq!(listing["warnings"], json!([]));

    common::edit(&path, |model| {
        let keys = MarkKeys::AllowNonstandard;
        authoring::mark_zone(model, "tail", std::slice::from_ref(&part), keys).unwrap();
        authoring::mark_landmark_at(model, "tip", &part, 0, keys).unwrap();
    });
    assert_eq!(list(&path)["warnings"].as_array().unwrap().len(), 2);
}
