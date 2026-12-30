#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test aborts on a broken fixture"
)]

//! `expression` and `viseme` over copies of the committed fixtures. `two_param_grid` has
//! `param-0` in 0..1, `param-1` in -2..2 and `param-2` in 0..10.

mod common;

use std::path::{Path, PathBuf};

use catchlight_core::{Model, ParamId};
use catchlight_extension_expressions::{EMOTIONS, Group, Setting, VISEMES, authoring};
use catchlight_extension_humanoid::authoring::ControlNames;
use serde_json::{Value, json};

fn grid(tag: &str) -> PathBuf {
    common::copy_fixture("two_param_grid", &common::tmp(tag))
}

fn list(command: &str, path: &Path) -> Value {
    let (code, stdout, stderr) = common::run(&[command, "list", path.to_str().unwrap()]);
    assert_eq!(code, 0, "{command} list: {stderr}");
    serde_json::from_str(&stdout).expect("json on stdout")
}

fn set(model: &mut Model, group: Group, name: &str, settings: Vec<Setting>) {
    authoring::set(model, group, name, settings, ControlNames::StandardOnly).unwrap();
}

fn param(id: &str, value: f32) -> Setting {
    Setting::param(ParamId::new(id).unwrap(), value)
}

#[test]
fn names_lists_each_groups_standard_names_without_a_file() {
    for (command, want) in [("expression", &EMOTIONS[..]), ("viseme", &VISEMES[..])] {
        let (code, stdout, stderr) = common::run(&[command, "names"]);
        assert_eq!(code, 0, "{stderr}");
        let names: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(names, json!(want), "{command}");
    }
}

#[test]
fn list_reads_back_each_expression_in_order_with_its_warnings() {
    let path = grid("expression-list");
    common::edit(&path, |model| {
        set(
            model,
            Group::Expression,
            "happy",
            vec![
                param("param-2", 3.0),
                Setting::control("mouth_smile", 0.8),
                param("param-1", -1.5),
            ],
        );
        set(
            model,
            Group::Expression,
            "wink",
            vec![Setting::control("eye_left_open", -1.0)],
        );
    });

    let listing = list("expression", &path);
    assert_eq!(
        listing["expressions"],
        json!([
            {"name": "happy", "settings": [
                {"param": "param-2", "value": 3.0},
                {"control": "mouth_smile", "value": 0.8},
                {"param": "param-1", "value": -1.5},
            ]},
            {"name": "wink", "settings": [{"control": "eye_left_open", "value": -1.0}]},
        ])
    );
    assert_eq!(
        listing["warnings"][0]["code"],
        "catchlight.expressions/unmapped-control"
    );
}

#[test]
fn each_group_lists_only_its_own_members_and_warnings() {
    let path = grid("viseme-list");
    common::edit(&path, |model| {
        catchlight_extension_humanoid::authoring::map(
            model,
            "mouth_smile",
            &ParamId::new("param-1").unwrap(),
            None,
            None,
            ControlNames::StandardOnly,
        )
        .unwrap();
        set(
            model,
            Group::Expression,
            "oh",
            vec![Setting::control("mouth_open", 0.5)],
        );
        set(
            model,
            Group::Viseme,
            "oh",
            vec![param("param-2", 3.0), Setting::control("mouth_funnel", 1.0)],
        );
    });
    let oh = json!({"name": "oh", "settings": [
        {"param": "param-2", "value": 3.0},
        {"control": "mouth_funnel", "value": 1.0},
    ]});

    let listing = list("viseme", &path);
    assert_eq!(listing["visemes"], json!([oh]));
    assert!(listing.get("expressions").is_none());
    let messages: Vec<&str> = listing["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].starts_with("viseme \"oh\""), "{messages:?}");

    let listing = list("expression", &path);
    assert_eq!(listing["expressions"][0]["name"], "oh");
    assert!(listing.get("visemes").is_none());
    assert!(
        listing["warnings"][0]["message"]
            .as_str()
            .unwrap()
            .starts_with("expression \"oh\"")
    );
}
