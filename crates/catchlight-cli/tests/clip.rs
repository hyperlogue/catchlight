#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test aborts on a broken fixture"
)]

//! `clip` over copies of the committed fixtures. `two_param_grid` has
//! `param-0` in 0..1 and maps no humanoid control.

mod common;

use std::path::{Path, PathBuf};

use catchlight_extension_animations::{Clip, authoring};
use serde_json::{Value, json};

fn grid(tag: &str) -> PathBuf {
    common::copy_fixture("two_param_grid", &common::tmp(tag))
}

fn sway() -> Value {
    json!({
        "name": "sway",
        "timestep": 0.05,
        "length": 40,
        "lanes": [{
            "param": "param-0",
            "interpolation": "Cubic",
            "keyframes": [
                { "frame": 0, "value": 0.0 },
                { "frame": 20, "value": 1.0 },
                { "frame": 40, "value": 0.0 },
            ],
        }],
    })
}

fn set(path: &Path, clips: &[&Value]) {
    common::edit(path, |model| {
        for clip in clips {
            let clip: Clip = serde_json::from_value((*clip).clone()).unwrap();
            authoring::set(model, clip).unwrap();
        }
    });
}

fn list(path: &Path) -> Value {
    let (code, stdout, stderr) = common::run(&["clip", "list", path.to_str().unwrap()]);
    assert_eq!(code, 0, "clip list: {stderr}");
    serde_json::from_str(&stdout).expect("json on stdout")
}

#[test]
fn a_model_without_clips_lists_none() {
    let path = grid("clip-none");
    assert_eq!(list(&path), json!({ "clips": [], "warnings": [] }));
}

#[test]
fn list_prints_each_clip_as_it_was_set_in_order() {
    let path = grid("clip-list");
    let mut nod = sway();
    nod["name"] = json!("nod");
    set(&path, &[&sway(), &nod]);
    assert_eq!(
        list(&path),
        json!({ "clips": [sway(), nod], "warnings": [] })
    );
}

#[test]
fn list_warns_of_a_lane_on_a_control_the_model_does_not_map() {
    let path = grid("clip-unmapped");
    let mut nod = sway();
    nod["lanes"][0] = json!({
        "control": "head_pitch",
        "interpolation": "Linear",
        "keyframes": [{ "frame": 0, "value": 0.5 }],
    });
    set(&path, &[&nod]);

    let listing = list(&path);
    assert_eq!(listing["clips"], json!([nod]));
    assert_eq!(
        listing["warnings"][0]["code"],
        "catchlight.animations/unmapped-control"
    );
}
