#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test aborts on a broken fixture"
)]

//! `clip` over copies of the committed fixtures. `two_param_grid` has
//! `param-0` in 0..1 and maps no humanoid control.

mod common;

use std::path::{Path, PathBuf};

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

fn clip(args: &[&str], path: &Path) -> (i32, String, String) {
    let mut all = vec!["clip", args[0], path.to_str().unwrap()];
    all.extend(&args[1..]);
    common::run(&all)
}

fn ok(args: &[&str], path: &Path) -> (Value, String) {
    let (code, stdout, stderr) = clip(args, path);
    assert_eq!(code, 0, "clip {args:?}: {stderr}");
    (
        serde_json::from_str(&stdout).expect("json on stdout"),
        stderr,
    )
}

fn refused(args: &[&str], path: &Path, want: &str) {
    let before = common::read(path);
    let (code, stdout, stderr) = clip(args, path);
    assert_eq!(code, 2, "{args:?} should be refused");
    assert!(stdout.is_empty(), "{stdout}");
    assert!(
        stderr.contains(want),
        "{args:?}: wanted {want:?} in {stderr}"
    );
    assert_eq!(common::read(path), before, "a refusal writes nothing");
}

fn keys(path: &Path) -> Vec<String> {
    let (code, stdout, stderr) = common::run(&["extension", "list", path.to_str().unwrap()]);
    assert_eq!(code, 0, "{stderr}");
    stdout
        .lines()
        .map(|line| line.split('\t').next().unwrap().to_string())
        .collect()
}

#[test]
fn a_model_without_clips_lists_none() {
    let path = grid("clip-none");
    let (listing, _) = ok(&["list"], &path);
    assert_eq!(listing, json!({ "clips": [], "warnings": [] }));
}

#[test]
fn a_clip_set_is_the_clip_listed_and_the_clip_the_model_plays() {
    let path = grid("clip-set");
    let (set, stderr) = ok(&["set", "--json", &sway().to_string()], &path);
    assert_eq!(set, json!({ "clip": sway(), "replaced": null }));
    assert!(stderr.is_empty(), "{stderr}");

    let (listing, _) = ok(&["list"], &path);
    assert_eq!(listing, json!({ "clips": [sway()], "warnings": [] }));

    let model = catchlight_core::Model::from_clm_bytes(&common::read(&path)).unwrap();
    let animations = model
        .extension::<catchlight_extension_animations::Animations>()
        .unwrap();
    assert_eq!(animations.names().collect::<Vec<_>>(), ["sway"]);
}

#[test]
fn a_clip_of_the_same_name_is_replaced_in_place() {
    let path = grid("clip-replace");
    ok(&["set", "--json", &sway().to_string()], &path);
    let mut other = sway();
    other["name"] = json!("nod");
    ok(&["set", "--json", &other.to_string()], &path);

    let mut longer = sway();
    longer["length"] = json!(60);
    let (set, _) = ok(&["set", "--json", &longer.to_string()], &path);
    assert_eq!(set["replaced"], sway());

    let (listing, _) = ok(&["list"], &path);
    assert_eq!(listing["clips"], json!([longer, other]));
}

#[test]
fn setting_the_same_clip_again_leaves_the_file_as_it_was() {
    let path = grid("clip-again");
    ok(&["set", "--json", &sway().to_string()], &path);
    let once = common::read(&path);
    ok(&["set", "--json", &sway().to_string()], &path);
    assert_eq!(common::read(&path), once);
}

#[test]
fn a_clip_is_read_from_a_file() {
    let path = grid("clip-from");
    let source = path.with_file_name("sway.json");
    std::fs::write(&source, sway().to_string()).unwrap();
    let (set, _) = ok(&["set", "--from", source.to_str().unwrap()], &path);
    assert_eq!(set["clip"], sway());
}

#[test]
fn a_lane_on_a_control_the_model_does_not_map_is_kept_and_warned_about() {
    let path = grid("clip-unmapped");
    let mut nod = sway();
    nod["lanes"][0] = json!({
        "control": "head_pitch",
        "interpolation": "Linear",
        "keyframes": [{ "frame": 0, "value": 0.5 }],
    });
    let (set, stderr) = ok(&["set", "--json", &nod.to_string()], &path);
    assert_eq!(set["clip"], nod);
    assert!(stderr.contains("unmapped-control"), "{stderr}");

    let (listing, _) = ok(&["list"], &path);
    assert_eq!(
        listing["warnings"][0]["code"],
        "catchlight.animations/unmapped-control"
    );
}

#[test]
fn a_clip_that_cannot_play_is_refused() {
    let path = grid("clip-refused");
    refused(&["set", "--json", "{"], &path, "one clip as JSON");

    let mut unknown = sway();
    unknown["lanes"][0]["param"] = json!("no-such-param");
    refused(
        &["set", "--json", &unknown.to_string()],
        &path,
        "no param with the id \"no-such-param\"",
    );

    for (field, value, want) in [
        ("name", json!(""), "a non-empty name"),
        ("timestep", json!(0.0), "a timestep"),
        ("length", json!(0), "a length of at least one frame"),
    ] {
        let mut bad = sway();
        bad[field] = value;
        refused(&["set", "--json", &bad.to_string()], &path, want);
    }

    let mut empty = sway();
    empty["lanes"][0]["keyframes"] = json!([]);
    refused(
        &["set", "--json", &empty.to_string()],
        &path,
        "a keyframe on the lane of param \"param-0\"",
    );

    let mut two = sway();
    two["lanes"][0]["control"] = json!("head_yaw");
    refused(
        &["set", "--json", &two.to_string()],
        &path,
        "exactly one of param, control, expression or viseme",
    );
}

#[test]
fn removing_the_last_clip_drops_the_extension() {
    let path = grid("clip-remove");
    let before = keys(&path);
    ok(&["set", "--json", &sway().to_string()], &path);
    assert!(keys(&path).contains(&"catchlight.animations".to_string()));

    refused(&["remove", "nod"], &path, "no clip named \"nod\"");

    let (removed, _) = ok(&["remove", "sway"], &path);
    assert_eq!(removed, sway());
    assert_eq!(keys(&path), before);
    refused(&["remove", "sway"], &path, "no clip named \"sway\"");
}
