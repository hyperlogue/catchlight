#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

//! `extension` over a real file, and how `diff`, `extract` and `merge` treat it.

mod common;

use std::path::Path;

use catchlight_cli::fragment;
use catchlight_core::ExtensionValue;
use catchlight_core::extension::{Payload, RawExtension};
use catchlight_core::formats::clm::ClmExtension;
use catchlight_core::id::ExtensionKey;

fn payload() -> Vec<u8> {
    (0u8..=255).cycle().take(3000).collect()
}

fn set(path: &Path, key: &str, value: ExtensionValue) {
    common::edit(path, |model| {
        model
            .set_extension(ExtensionKey::new(key).unwrap(), value)
            .unwrap();
    });
}

fn json(text: &str) -> ExtensionValue {
    ExtensionValue::Json(serde_json::from_str(text).unwrap())
}

#[test]
fn get_cannot_write_over_the_model_it_reads() {
    let dir = common::tmp("extension-onto-input");
    let model = common::copy_fixture("welded_seam", &dir);
    set(&model, "acme.camera", json("{}"));
    let before = common::read(&model);
    let (code, _, stderr) = common::run(&[
        "extension",
        "get",
        model.to_str().unwrap(),
        "acme.camera",
        "--out",
        model.to_str().unwrap(),
    ]);
    assert_eq!(code, 2, "stderr: {stderr}");
    assert!(stderr.contains("is the input model"), "{stderr}");
    assert_eq!(common::read(&model), before);
}

#[test]
fn both_kinds_are_listed_and_read_back_through_the_binary() {
    let dir = common::tmp("extension-roundtrip");
    let model = common::copy_fixture("welded_seam", &dir);
    set(&model, "acme.camera", json(r#"{"rig":"v2","count":3}"#));
    set(
        &model,
        "acme.thumb",
        ExtensionValue::Bytes(payload().into()),
    );

    let (code, stdout, _) = common::run(&["extension", "list", model.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        vec!["acme.camera\tjson", "acme.thumb\tbytes\t3000"]
    );

    let (code, stdout, _) =
        common::run(&["extension", "get", model.to_str().unwrap(), "acme.camera"]);
    assert_eq!(code, 0);
    let json: serde_json::Value = serde_json::from_str(stdout.trim()).expect("json on stdout");
    assert_eq!(json, serde_json::json!({"rig": "v2", "count": 3}));

    let out = dir.join("back.bin");
    let (code, _, stderr) = common::run(&[
        "extension",
        "get",
        model.to_str().unwrap(),
        "acme.thumb",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(common::read(&out), payload());
}

#[test]
fn a_byte_value_will_not_be_printed() {
    let dir = common::tmp("extension-no-out");
    let model = common::copy_fixture("welded_seam", &dir);
    set(
        &model,
        "acme.thumb",
        ExtensionValue::Bytes(payload().into()),
    );

    let (code, stdout, stderr) =
        common::run(&["extension", "get", model.to_str().unwrap(), "acme.thumb"]);
    assert_eq!(code, 2, "an error exits 2");
    assert!(stdout.is_empty(), "nothing was printed: {stdout:?}");
    assert!(stderr.contains("--out"), "{stderr}");
}

#[test]
fn diff_renders_a_changed_key_as_one_line() {
    let dir = common::tmp("extension-diff");
    let base = common::copy_fixture("welded_seam", &dir);
    let changed = dir.join("changed.clm");
    std::fs::copy(&base, &changed).unwrap();
    set(&changed, "acme.camera", json(r#"{"rig":"v2"}"#));

    let (code, stdout, _) =
        common::run(&["diff", base.to_str().unwrap(), changed.to_str().unwrap()]);
    assert_eq!(code, 1, "the files differ");
    let lines: Vec<&str> = stdout.lines().filter(|l| l.contains("extension")).collect();
    assert_eq!(lines, vec![r#"+ extension acme.camera: {"rig":"v2"}"#]);

    set(&base, "acme.camera", json(r#"{"rig":"v1"}"#));
    let (_, stdout, _) = common::run(&["diff", base.to_str().unwrap(), changed.to_str().unwrap()]);
    assert_eq!(
        stdout
            .lines()
            .filter(|l| l.contains("extension"))
            .collect::<Vec<_>>(),
        vec![r#"~ extension acme.camera: {"rig":"v1"} -> {"rig":"v2"}"#]
    );

    set(
        &changed,
        "acme.thumb",
        ExtensionValue::Bytes(payload().into()),
    );
    let (_, stdout, _) = common::run(&["diff", base.to_str().unwrap(), changed.to_str().unwrap()]);
    let line = stdout
        .lines()
        .find(|l| l.contains("acme.thumb"))
        .expect("a line for the byte value");
    assert!(line.contains("3000 bytes"), "{line}");
    assert!(line.contains("blake3"), "{line}");
}

/// `extract` drops them and `merge` refuses an addon that carries one.
#[test]
fn an_addon_carries_no_extensions() {
    let dir = common::tmp("extension-addon");
    let base = common::copy_fixture("welded_seam", &dir);
    let addon = dir.join("addon.clm");
    set(&base, "acme.camera", json(r#"{"rig":"v2"}"#));

    let (code, _, stderr) = common::run(&[
        "extract",
        base.to_str().unwrap(),
        "node-1",
        "--out",
        addon.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let cut = common::decode(&addon);
    assert!(cut.doc.extensions.is_empty(), "extract carries none");

    // Give the fragment one by hand, and merging it is refused by key.
    let mut carrier = cut;
    carrier.doc.extensions.insert(
        ExtensionKey::new("acme.camera").unwrap(),
        ClmExtension::Json(serde_json::json!(1)),
    );
    let carrier_path = common::write_clm(&dir, "carrier", &carrier);
    let err = fragment::merge(&base, &carrier_path, &dir.join("merged.clm")).unwrap_err();
    let message = err.to_string();
    assert!(message.contains("acme.camera"), "{message}");
    assert!(message.contains("extension"), "{message}");
}

#[test]
fn a_maintained_extension_lists_and_prints_its_envelope() {
    use catchlight_core::extension::{IdRef, Payload, RawExtension};
    use catchlight_core::id::{ExtensionKey, ParamId};
    use catchlight_core::{ExtensionValue, Model};

    let dir = common::tmp("extension-maintained");
    let path = common::copy_fixture("welded_seam", &dir);
    let mut model = Model::from_clm_bytes(&std::fs::read(&path).unwrap()).unwrap();
    model
        .set_extension(
            ExtensionKey::new("acme.pins").unwrap(),
            ExtensionValue::Maintained(RawExtension {
                version: 3,
                refs: vec![IdRef::Param(ParamId::new("param-a").unwrap())],
                payload: Payload::Json(serde_json::json!({"pins": [0]})),
            }),
        )
        .unwrap();
    std::fs::write(&path, model.to_clm_bytes().unwrap()).unwrap();

    let (code, stdout, _) = common::run(&["extension", "list", path.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert_eq!(stdout.trim(), "acme.pins\tmaintained");

    let (code, stdout, stderr) =
        common::run(&["extension", "get", path.to_str().unwrap(), "acme.pins"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let json: serde_json::Value = serde_json::from_str(stdout.trim()).expect("json on stdout");
    assert_eq!(
        json,
        serde_json::json!({
            "version": 3,
            "refs": [{"param": "param-a"}],
            "payload": {"pins": [0]},
        })
    );
}

#[test]
fn get_prints_the_animations_byte_payload_as_its_decoded_clips() {
    use catchlight_extension_animations::{Animations, Clip, Keyframe, Lane, LaneTarget};

    let dir = common::tmp("extension-animations");
    let path = common::copy_fixture("welded_seam", &dir);
    let mut model = catchlight_core::Model::from_clm_bytes(&common::read(&path)).unwrap();
    let param = model.param_ids()[0].clone();
    let clip = Clip {
        length: 4,
        lanes: vec![
            Lane::new(
                LaneTarget::Param(param.clone()),
                catchlight_core::InterpolateMode::Linear,
                vec![Keyframe {
                    frame: 2,
                    value: 0.5,
                }],
            ),
            Lane::new(
                LaneTarget::Viseme("aa".into()),
                catchlight_core::InterpolateMode::Linear,
                vec![Keyframe {
                    frame: 1,
                    value: 1.0,
                }],
            ),
        ],
        ..Clip::new("nod")
    };
    *model.extension_or_default::<Animations>().unwrap() = Animations::from_clips([clip.clone()]);
    std::fs::write(&path, model.to_clm_bytes().unwrap()).unwrap();

    let (code, stdout, stderr) = common::run(&[
        "extension",
        "get",
        path.to_str().unwrap(),
        "catchlight.animations",
    ]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let clips: Vec<Clip> = serde_json::from_str(stdout.trim()).expect("json on stdout");
    assert_eq!(clips, [clip]);
    let json: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(json[0]["lanes"][0]["param"], param.as_str(), "{stdout}");
    assert_eq!(json[0]["lanes"][1]["viseme"], "aa", "{stdout}");
}

#[test]
fn get_prints_the_humanoid_mappings_in_their_envelope() {
    use catchlight_core::extension::Extension;
    use catchlight_extension_humanoid::{ControlMapping, Humanoid};

    let dir = common::tmp("extension-humanoid");
    let path = common::copy_fixture("welded_seam", &dir);
    let mut model = catchlight_core::Model::from_clm_bytes(&common::read(&path)).unwrap();
    let param = model.param_ids()[0].clone();
    model.extension_or_default::<Humanoid>().unwrap().set(
        "mouth_open",
        ControlMapping {
            param: param.clone(),
            stops: [0.0, 0.25, 1.0],
            travel: None,
        },
    );
    std::fs::write(&path, model.to_clm_bytes().unwrap()).unwrap();

    let (code, stdout, stderr) =
        common::run(&["extension", "get", path.to_str().unwrap(), Humanoid::KEY]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let json: serde_json::Value = serde_json::from_str(stdout.trim()).expect("json on stdout");
    assert_eq!(
        json,
        serde_json::json!({
            "version": Humanoid::VERSION,
            "refs": [{"param": param.as_str()}],
            "payload": {"controls": {"mouth_open": {"param": 0, "stops": [0.0, 0.25, 1.0]}}},
        })
    );
}

#[test]
fn a_maintained_byte_payload_goes_to_out_and_its_envelope_is_printed() {
    let dir = common::tmp("extension-maintained-bytes");
    let path = common::copy_fixture("welded_seam", &dir);
    set(
        &path,
        "acme.cache",
        ExtensionValue::Maintained(RawExtension {
            version: 1,
            refs: Vec::new(),
            payload: Payload::Bytes(payload().into()),
        }),
    );

    let (code, stdout, _) = common::run(&["extension", "list", path.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert_eq!(stdout.trim(), "acme.cache\tmaintained\t3000");

    let (code, _, stderr) =
        common::run(&["extension", "get", path.to_str().unwrap(), "acme.cache"]);
    assert_eq!(code, 2, "bytes need --out");
    assert!(stderr.contains("--out"), "{stderr}");

    let out = dir.join("back.bin");
    let (code, stdout, stderr) = common::run(&[
        "extension",
        "get",
        path.to_str().unwrap(),
        "acme.cache",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(common::read(&out), payload());
    let json: serde_json::Value = serde_json::from_str(stdout.trim()).expect("json on stdout");
    assert_eq!(json["version"], 1);
    assert_eq!(json["refs"], serde_json::json!([]));
    assert_eq!(json["size"], 3000);
    assert_eq!(json["hash"].as_str().unwrap().len(), 64);
}
