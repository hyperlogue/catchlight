#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]
//! Render planning runs entirely on synthetic model structure, with no GPU,
//! texture decoding, editor dependency or private/LFS fixtures.

mod common;

use catchlight_cli::render::{args::ImageArgs, spec::*};
use catchlight_core::formats::clm::{ClmIndices, ClmMesh};
use catchlight_core::{
    MaskMode, Model, ModelNode, ModelNodeKind, ModelParam, ModelPart, Name, NodeId, ParamId,
};
use catchlight_extension_animations::{Animations, Clip};
use catchlight_extension_expressions::{Expression, Expressions, Setting as ExpressionSetting};
use catchlight_extension_humanoid::{ControlMapping, Humanoid};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Maps `mouth_open` onto `closure`, and has a `happy` expression that sets
/// that control and `drive`, a `pp` viseme that closes the mouth and an `aa`
/// viseme that opens it.
fn model() -> Model {
    let mut m = bare_model();
    m.extension_or_default::<Humanoid>().unwrap().set(
        "mouth_open",
        ControlMapping {
            param: ParamId::new("closure").unwrap(),
            stops: [0.25, 0.25, 1.0],
            travel: None,
        },
    );
    *m.extension_or_default::<Expressions>().unwrap() = Expressions::from_groups(
        [Expression::new(
            "happy",
            vec![
                ExpressionSetting::control("mouth_open", 1.0),
                ExpressionSetting::param(ParamId::new("drive").unwrap(), 1.0),
            ],
        )],
        [
            Expression::new("pp", vec![ExpressionSetting::control("mouth_open", 0.0)]),
            Expression::new("aa", vec![ExpressionSetting::control("mouth_open", 1.0)]),
        ],
    );
    m
}
fn bare_model() -> Model {
    let mut m = Model::new();
    let root = m.root().unwrap().clone();
    for name in ["panel-a", "panel-b", "mask-a", "interior-a", "interior-b"] {
        m.add_node_with_id(
            NodeId::new(name).unwrap(),
            &root,
            ModelNode::new(
                name,
                ModelNodeKind::Part(ModelPart::new(ClmMesh::default())),
            ),
        )
        .unwrap();
    }
    for name in ["drive", "response", "closure"] {
        m.add_param_with_id(
            ParamId::new(name).unwrap(),
            ModelParam::new(Name::new(name).unwrap(), 0.0, 1.0, 0.25),
        )
        .unwrap();
    }
    m.mask_add(
        &NodeId::new("panel-a").unwrap(),
        &NodeId::new("mask-a").unwrap(),
        MaskMode::Mask,
    )
    .unwrap();
    m
}
fn parse(value: Value) -> Document {
    Document::parse(&serde_json::to_vec(&value).unwrap()).unwrap()
}
fn resolve(value: Value) -> ResolvedSpec {
    parse(value).resolve(&model()).unwrap()
}
fn request(value: Value) -> ResolvedRequest {
    resolve(json!({"schema":1,"requests":{"default":value}}))
        .requests
        .remove("default")
        .unwrap()
}
fn assert_bad(value: Value, want: &str) {
    let error = Document::parse(&serde_json::to_vec(&value).unwrap())
        .and_then(|d| d.resolve(&model()))
        .unwrap_err()
        .to_string();
    assert!(error.contains(want), "wanted {want}, got {error}");
}
fn assert_bad_naming(value: Value, names: &[&str]) {
    let error = Document::parse(&serde_json::to_vec(&value).unwrap())
        .and_then(|d| d.resolve(&model()))
        .unwrap_err()
        .to_string();
    for name in names {
        assert!(error.contains(name), "wanted {name}, got {error}");
    }
}
fn animation() -> Value {
    json!({"name":"Pulse","timestep":0.016666667,"length":6,
        "lanes":[{"param":"drive","interpolation":"Linear","keyframes":[{"frame":0,"value":0},{"frame":5,"value":1}]}]})
}
fn animated(settings: Value) -> Value {
    let mut req = json!({"animation":{"source":"spec","name":"pulse"},"rect":[0,0,1,1],"scale":1});
    req.as_object_mut()
        .unwrap()
        .extend(settings.as_object().unwrap().clone());
    json!({"schema":1,"animations":{"pulse":animation()},"requests":{"pulse":req}})
}

#[test]
fn defaults_resolve_independently_and_materialize_all_base_controls() {
    let r = request(json!({}));
    assert_eq!(r.framing.rect, DEFAULT_RECT);
    assert_eq!(r.framing.scale, DEFAULT_SCALE);
    assert_eq!(r.framing.size, [960, 1600]);
    assert_eq!(r.motion_responses, MotionResponseMode::default());
    assert_eq!(r.background, Background::default());
    assert_eq!(r.pose.len(), 3);
    assert!(r.pose.values().all(|v| *v == 0.25));
    assert_eq!(r.outputs, ["default.png"]);
    assert_eq!(
        request(json!({"rect":[0,0,100,100]})).framing.size,
        [32, 32]
    );
    assert_eq!(request(json!({"scale":1})).framing.size, [3000, 5000]);
}

#[test]
fn inheritance_is_shallow_null_resets_and_all_names_execute_in_sorted_order() {
    let r = resolve(json!({"schema":1,"requests":{
        "z-base":{"rect":[10,20,100,100],"scale":2,"pose":{"drive":0.5,"closure":1},
            "background":{"srgb":[0,0,0],"alpha":0},"motion_responses":{"mode":"off"},"only_parts":["panel-a"]},
        "a-child":{"extends":"z-base","scale":null,"pose":{"drive":1},"only_parts":[],"background":null},
        "b-reset":{"extends":"a-child","rect":null,"motion_responses":null,"pose":null,"only_parts":null}
    }}));
    assert_eq!(
        r.requests.keys().map(String::as_str).collect::<Vec<_>>(),
        ["a-child", "b-reset", "z-base"]
    );
    let child = &r.requests["a-child"];
    assert_eq!(child.framing.size, [32, 32]);
    assert_eq!(child.framing.rect, [10.0, 20.0, 100.0, 100.0]);
    assert_eq!(child.pose[&ParamId::new("drive").unwrap()], 1.0);
    assert_eq!(child.pose[&ParamId::new("closure").unwrap()], 0.25);
    assert_eq!(child.only_parts, Some(vec![]));
    assert_eq!(child.background, Background::default());
    let reset = &r.requests["b-reset"];
    assert_eq!(reset.framing.rect, DEFAULT_RECT);
    assert_eq!(reset.motion_responses, MotionResponseMode::default());
    assert_eq!(reset.only_parts, None);
    assert!(reset.pose.values().all(|v| *v == 0.25));
    assert_eq!(r.requests["z-base"].framing.scale, 2.0);
}

#[test]
fn inheritance_reports_missing_bases_cycles_and_does_not_use_call_stack() {
    for requests in [
        json!({"a":{"extends":"missing"}}),
        json!({"a":{"extends":"a"}}),
        json!({"a":{"extends":"b"},"b":{"extends":"a"}}),
    ] {
        assert!(
            parse(json!({"schema":1,"requests":requests}))
                .resolve(&model())
                .is_err()
        );
    }
    let mut requests = BTreeMap::new();
    requests.insert("r0000".to_owned(), json!({"rect":[0,0,1,1],"scale":1}));
    for i in 1..MAX_REQUESTS {
        requests.insert(format!("r{i:04}"), json!({"extends":format!("r{:04}",i-1)}));
    }
    let doc = parse(json!({"schema":1,"requests":requests}));
    assert_eq!(doc.resolve(&model()).unwrap().requests.len(), MAX_REQUESTS);
}

#[test]
fn single_request_discovery_uses_inheritance_without_charging_other_render_work() {
    let document = parse(json!({"schema":1,"requests":{
        "base":{"rect":[0,0,4096,4096],"scale":1,"motion_responses":{"mode":"off"}},
        "detail":{"extends":"base","rect":[0,0,32,32]},
        "unrelated":{"rect":[0,0,8192,8192],"scale":1}
    }}));
    assert!(document.resolve(&model()).is_err());
    let detail = document.resolve_one(&model(), "detail").unwrap();
    assert_eq!(detail.framing.size, [32, 32]);
    assert_eq!(detail.motion_responses, MotionResponseMode::Off {});
    assert!(document.resolve_one(&model(), "missing").is_err());
}

#[test]
fn framing_rounds_positive_halves_up_and_preserves_scale_and_center() {
    let f = Framing::resolve([1.0, 2.0, 2.5, 3.5], 1.0).unwrap();
    assert_eq!(f.size, [3, 4]);
    assert_eq!(f.center, [2.25, 3.75]);
    assert_eq!(f.effective_rect, [0.75, 1.75, 3.0, 4.0]);
    assert_eq!(f.world_to_pixel, [[1.0, 0.0, -0.75], [0.0, -1.0, 5.75]]);
    assert_eq!(
        Framing::resolve([0.0, 0.0, 0.01, 0.01], 1.0).unwrap().size,
        [1, 1]
    );
    for (rect, scale) in [
        ([0.0, 0.0, 0.0, 1.0], 1.0),
        ([0.0, 0.0, 1.0, 1.0], 0.0),
        ([0.0, 0.0, 1.0, 1.0], f32::INFINITY),
        ([f32::MAX, 0.0, f32::MAX, 1.0], f32::MIN_POSITIVE),
    ] {
        assert!(Framing::resolve(rect, scale).is_err());
    }
}

#[test]
fn filenames_and_animation_decimation_include_zero_without_changing_updates() {
    let r = resolve(animated(
        json!({"frames":{"every":2},"geometry":["panel-a"],
        "overlay":{"mesh":{"parts":["panel-a"],"positions":"rest","color":[0,0.8,1,1],"width_px":1}}}),
    ));
    let req = &r.requests["pulse"];
    assert_eq!(
        req.animation.as_ref().unwrap().frames,
        ResolvedFrames {
            start: 0,
            count: 6,
            every: 2
        }
    );
    assert_eq!(
        req.motion_responses,
        MotionResponseMode::On {
            response_clock: Default::default(),
        }
    );
    assert_eq!(r.simulation_updates, 5);
    assert_eq!(r.output_pixels, 6);
    assert_eq!(r.output_files, 11);
    assert_eq!(
        req.outputs,
        [
            "pulse--000000.png",
            "pulse--000000--mesh.png",
            "pulse--000000--geometry.json",
            "pulse--000002.png",
            "pulse--000002--mesh.png",
            "pulse--000002--geometry.json",
            "pulse--000004.png",
            "pulse--000004--mesh.png",
            "pulse--000004--geometry.json",
            "pulse--trace.jsonl"
        ]
    );
    let r = resolve(animated(
        json!({"motion_responses":{"mode":"on"},"frames":{"count":1}}),
    ));
    assert_eq!(r.simulation_updates, 0);
    assert_eq!(
        r.requests["pulse"].outputs,
        ["pulse--000000.png", "pulse--trace.jsonl"]
    );
}

#[test]
fn static_and_animated_requests_enable_motion_responses_by_default() {
    for doc in [
        json!({"schema":1,"requests":{"pulse":{}}}),
        animated(json!({})),
    ] {
        assert_eq!(
            resolve(doc).requests["pulse"].motion_responses,
            MotionResponseMode::default()
        );
    }
    for field in [json!({"frames":{}}), json!({"trace_params":[]})] {
        assert_bad(
            json!({"schema":1,"requests":{"a":field}}),
            "require an animation",
        );
    }
    let r = resolve(animated(json!({"motion_responses":{"mode":"off"}})));
    assert_eq!(
        r.requests["pulse"].motion_responses,
        MotionResponseMode::Off {}
    );
    assert_bad(animated(json!({"frames":{"count":0}})), "must be positive");
    assert_bad(animated(json!({"frames":{"every":0}})), "must be positive");
    assert_bad(
        animated(json!({"motion_responses":{"mode":"on","warmup_frames":10}})),
        "unknown field",
    );
}

#[test]
fn duplicate_keys_unknown_fields_and_non_native_motion_are_refused() {
    for text in [
        r#"{"schema":1,"schema":1,"requests":{"a":{}}}"#,
        r#"{"schema":1,"requests":{"a":{},"a":{}}}"#,
        r#"{"schema":1,"requests":{"a":{"pose":{"drive":0,"drive":1}}}}"#,
    ] {
        assert!(
            Document::parse(text.as_bytes())
                .unwrap_err()
                .to_string()
                .contains("duplicate key")
        );
    }
    for value in [
        json!({"schema":1,"requests":{"a":{"typo":1}}}),
        json!({"schema":1,"requests":{"a":{"background":{"srgb":[1,1,1],"alpha":1,"typo":1}}}}),
        json!({"schema":1,"requests":{"a":{"motion":{"inputs":"elsewhere.json"}}}}),
        json!({"schema":1,"requests":{"a":{}},"unknown":0}),
    ] {
        assert_bad(value, "unknown field");
    }
    for path in ["top", "lane", "keyframe"] {
        let mut doc = animated(json!({}));
        let clip = &mut doc["animations"]["pulse"];
        match path {
            "lane" => clip["lanes"][0]["typo"] = json!(1),
            "keyframe" => clip["lanes"][0]["keyframes"][0]["typo"] = json!(1),
            _ => clip["typo"] = json!(1),
        }
        assert_bad(doc, "unknown field");
    }
}

#[test]
fn native_animation_shape_matches_the_extension_and_reuses_its_invariants() {
    let bytes = serde_json::to_vec(&animation()).unwrap();
    let wrapped: NativeAnimation = decode_json(&bytes).unwrap();
    let native: Clip = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wrapped.0, native);
    assert_eq!(
        serde_json::to_value(&wrapped).unwrap(),
        serde_json::to_value(&native).unwrap()
    );
    let mut unsorted = animated(json!({}));
    unsorted["animations"]["pulse"]["lanes"][0]["keyframes"][0]["frame"] = json!(9);
    assert_bad(unsorted, "frame order");
    let mut missing = animated(json!({}));
    missing["animations"]["pulse"]["lanes"][0]["param"] = json!("missing");
    assert!(parse(missing).resolve(&model()).is_err());
    for invalid in [0.0, -1.0] {
        let mut value = animated(json!({}));
        value["animations"]["pulse"]["timestep"] = json!(invalid);
        assert_bad(value, "timestep and length");
    }
    let mut model = model();
    *model.extension_or_default::<Animations>().unwrap() = Animations::from_clips([native]);
    let doc =
        parse(json!({"schema":1,"requests":{"a":{"animation":{"source":"model","name":"Pulse"}}}}));
    assert!(doc.resolve(&model).is_ok());
    assert_bad(
        animated(json!({"animation":{"source":"model","name":"pulse"}})),
        "unknown model animation",
    );
}

#[test]
fn model_references_exact_edges_and_collections_are_validated() {
    for (field, want) in [
        (json!({"only_parts":["root"]}), "not a Part"),
        (json!({"geometry":["root"]}), "not a meshed node"),
        (json!({"hide_color":["missing"]}), "not a Part"),
        (json!({"pose":{"missing":0}}), "unknown parameter"),
        (json!({"pose":{"drive":2}}), "must be finite"),
        (
            json!({"strip_masks":[{"node":"panel-b","source":"mask-a"}]}),
            "no mask edge",
        ),
        (
            json!({"only_parts":["panel-a","panel-a"]}),
            "duplicate selection",
        ),
        (
            json!({"background":{"srgb":[2,0,0],"alpha":1}}),
            "components",
        ),
        (
            json!({"overlay":{"mesh":{"parts":[],"positions":"posed","color":[0,0,0,1],"width_px":1}}}),
            "nonempty meshes",
        ),
    ] {
        assert_bad(json!({"schema":1,"requests":{"a":field}}), want);
    }
    assert_bad(
        animated(json!({"trace_params":["missing"]})),
        "unknown trace parameter",
    );
}

#[test]
fn names_are_portable_and_case_insensitive_collisions_are_rejected() {
    for name in [
        "",
        "../escape",
        "/absolute",
        "-flag",
        "_lead",
        "frame--mesh",
        "snow☃",
        "a.png",
    ] {
        assert_bad(json!({"schema":1,"requests":{name:{}}}), "must use");
    }
    assert_bad(json!({"schema":1,"requests":{"A":{},"a":{}}}), "collision");
    assert_bad(json!({"schema":1,"requests":{}}), "at least one");
    assert_bad(json!({"schema":2,"requests":{"a":{}}}), "unsupported");
}

#[test]
fn windows_device_names_are_rejected_on_every_platform() {
    let names = ["CON", "PRN", "AUX", "NUL"]
        .map(String::from)
        .into_iter()
        .chain((1..=9).flat_map(|n| [format!("COM{n}"), format!("LPT{n}")]));
    for name in names {
        let mixed = format!("{}{}", &name[..1], name[1..].to_ascii_lowercase());
        for variant in [&name, &name.to_ascii_lowercase(), &mixed] {
            assert_bad(
                json!({"schema":1,"requests":{variant:{}}}),
                "reserved Windows device name",
            );
        }
        assert_bad(
            json!({"schema":1,"requests":{"a":{}},"animations":{name:animation()}}),
            "reserved Windows device name",
        );
    }
    for name in [
        "con-image",
        "auxiliary",
        "nul_",
        "COM0",
        "COM10",
        "LPT0",
        "LPT10",
    ] {
        resolve(json!({"schema":1,"requests":{name:{}}}));
    }
}

#[test]
fn geometry_triangle_budget_counts_repeated_triangles_and_all_captures() {
    let mut m = model();
    m.set_node_mesh(
        &NodeId::new("panel-a").unwrap(),
        ClmMesh {
            verts: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
            indices: ClmIndices::U16([0, 1, 2].repeat(1000)),
            ..Default::default()
        },
    )
    .unwrap();
    let mut doc = animated(json!({
        "geometry":["panel-a"], "frames":{"count":10000}
    }));
    let plan = parse(doc.clone()).resolve(&m).unwrap();
    assert_eq!(plan.limits.geometry_triangles, MAX_GEOMETRY_TRIANGLES);
    assert_eq!(
        schema(false).unwrap()["x-catchlight-limits"]["geometry_triangles"],
        MAX_GEOMETRY_TRIANGLES
    );
    doc["requests"]["pulse"]["frames"]["count"] = json!(10001);
    let error = parse(doc.clone()).resolve(&m).unwrap_err();
    assert!(matches!(
        error,
        catchlight_cli::Error::RenderLimit {
            budget: "geometry_triangles",
            ..
        }
    ));
    doc["requests"]["pulse"]["frames"]["every"] = json!(2);
    parse(doc.clone()).resolve(&m).unwrap();
    doc["requests"]["second"] = json!({"extends":"pulse"});
    let error = parse(doc).resolve(&m).unwrap_err();
    assert!(matches!(
        error,
        catchlight_cli::Error::RenderLimit {
            budget: "geometry_triangles",
            ..
        }
    ));
}

#[test]
fn budgets_fail_before_output_allocation_with_named_limits() {
    assert_bad(
        json!({"schema":1,"requests":{"a":{"rect":[0,0,8193,1],"scale":1}}}),
        "image_dimension",
    );
    assert_bad(
        json!({"schema":1,"requests":{"a":{"rect":[0,0,8192,8192],"scale":1}}}),
        "image_pixels",
    );
    assert_bad(
        animated(json!({"frames":{"count":100002,"every":100000}})),
        "simulation_updates",
    );
    let r = resolve(animated(json!({"frames":{"count":100001,"every":100000}})));
    assert_eq!(r.simulation_updates, MAX_UPDATES);
    assert_bad(
        animated(
            json!({"frames":{"count":100001,"every":100000},"motion_responses":{"mode":"on","initial":"fresh"}}),
        ),
        "unknown field",
    );
    assert_bad(animated(json!({"frames":{"count":100000}})), "output_files");
    assert_bad(
        animated(json!({"rect":[0,0,4096,4096],"scale":1,"frames":{"count":120}})),
        "run_pixels",
    );
    let mut requests = BTreeMap::new();
    for i in 0..=MAX_REQUESTS {
        requests.insert(format!("r{i}"), json!({}));
    }
    assert_bad(json!({"schema":1,"requests":requests}), "budget requests");
    let error = Document::parse(&vec![b' '; MAX_JSON_BYTES as usize + 1]).unwrap_err();
    assert!(matches!(
        error,
        catchlight_cli::Error::RenderLimit {
            budget: "spec_bytes",
            ..
        }
    ));
}

#[test]
fn documented_shortcuts_and_specs_normalize_identically_without_mutation() {
    let m = model();
    let original = m.to_clm_bytes().unwrap();
    let doc = Document::parse(include_bytes!("fixtures/render-spec.json")).unwrap();
    let normalized = doc.resolve(&m).unwrap();
    let flags = ImageArgs {
        keep: Some(vec!["panel-a".into()]),
        strip_masks: vec!["mask-a".into()],
        rect: Some("-500,-500,1000,1000".into()),
        scale: Some(0.512),
        set: vec!["drive=0.5".into()],
        control: Vec::new(),
        expression: Vec::new(),
        viseme: Vec::new(),
        background: Some(catchlight_cli::render::args::BackgroundArg::Transparent),
        motion_responses: Some(catchlight_cli::render::args::MotionResponsesArg::Off),
    };
    let flag_request = Document::single(flags.request(&m).unwrap())
        .resolve(&m)
        .unwrap();
    let mut from_flags = serde_json::to_value(&flag_request.requests["default"]).unwrap();
    let mut from_spec = serde_json::to_value(&normalized.requests["part"]).unwrap();
    from_flags.as_object_mut().unwrap().remove("outputs");
    from_spec.as_object_mut().unwrap().remove("outputs");
    assert_eq!(from_flags, from_spec);
    assert_eq!(m.to_clm_bytes().unwrap(), original);
    assert_eq!(
        normalized.requests["detail"].outputs,
        ["detail.png", "detail--mesh.png", "detail--geometry.json"]
    );
    assert_eq!(normalized.requests["pulse"].outputs.len(), 62);
}

#[test]
fn cli_schema_and_validate_do_not_need_a_gpu_or_create_artifacts() {
    let dir = common::tmp("render-spec-validate");
    let model_path = dir.join("model.clm");
    std::fs::write(&model_path, model().to_clm_bytes().unwrap()).unwrap();
    let spec_path = dir.join("spec.json");
    std::fs::write(&spec_path, include_bytes!("fixtures/render-spec.json")).unwrap();
    for args in [
        vec!["render", "--schema"],
        vec!["render", "--schema", "resolved"],
    ] {
        let (code, stdout, stderr) = common::run(&args);
        assert_eq!(code, 0, "{stderr}");
        let schema: Value = serde_json::from_str(&stdout).unwrap();
        assert!(
            schema["$schema"]
                .as_str()
                .unwrap()
                .contains("json-schema.org")
        );
        assert_eq!(schema["additionalProperties"], false);
    }
    let (code, stdout, stderr) = common::run(&[
        "render",
        model_path.to_str().unwrap(),
        "--spec",
        spec_path.to_str().unwrap(),
        "--validate",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let result: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        result["requests"]["part"]["framing"]["size"],
        json!([512, 512])
    );
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    for args in [
        vec!["render", "--schema", "--validate"],
        vec![
            "render",
            model_path.to_str().unwrap(),
            "--spec",
            spec_path.to_str().unwrap(),
            "--validate",
            "--scale",
            "1",
        ],
        vec![
            "render",
            model_path.to_str().unwrap(),
            "out.png",
            "--scale",
            "1",
        ],
        vec!["render", "--schema", "unknown"],
    ] {
        let (code, _, _) = common::run(&args);
        assert_eq!(code, 2);
    }
}

#[test]
fn cli_rejects_oversized_model_before_reading_or_gpu_validation() {
    let dir = common::tmp("render-oversized-model");
    let model_path = dir.join("oversized.clm");
    let limit = catchlight_core::load_budget::LoadLimits::default().encoded_bytes;
    // Sparse: rejects at preflight without materializing a model-sized buffer.
    std::fs::File::create(&model_path)
        .unwrap()
        .set_len(limit + 1)
        .unwrap();
    for command in ["render", "bounds"] {
        let mut args = vec![command, model_path.to_str().unwrap()];
        if command == "render" {
            args.push("--validate");
        }
        let (code, stdout, stderr) = common::run(&args);
        assert_ne!(code, 0);
        assert!(stdout.is_empty());
        assert!(stderr.contains("render budget model_bytes"), "{stderr}");
        assert!(stderr.contains(&format!("maximum {limit}")), "{stderr}");
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn output_schema_examples_are_complete_and_share_evaluated_model_facts() {
    use catchlight_cli::render::artifacts;
    let mut examples = BTreeMap::new();
    for kind in ["resolved", "geometry", "trace", "run", "bounds"] {
        let schema = if kind == "resolved" {
            schema(true).unwrap()
        } else {
            artifacts::json_schema(kind).unwrap()
        };
        let example = schema["examples"][0].clone();
        let object = example.as_object().expect("complete example object");
        for required in schema["required"].as_array().unwrap() {
            assert!(
                object.contains_key(required.as_str().unwrap()),
                "{kind}: missing {required}"
            );
        }
        assert!(
            object
                .keys()
                .all(|key| schema["properties"].get(key).is_some())
        );
        examples.insert(kind, example);
    }
    let plan = &examples["resolved"];
    assert_eq!(examples["run"]["plan"], *plan);
    assert_eq!(examples["run"]["complete"], true);
    assert_eq!(
        examples["geometry"]["framing"],
        plan["requests"]["detail"]["framing"]
    );
    assert_eq!(
        examples["geometry"]["nodes"]["panel-a"]["world"][0],
        json!([6.0, 0.0, 0.0])
    );
    assert_eq!(
        examples["bounds"]["overall"],
        json!({"min":[6.0,0.0],"max":[106.0,100.0]})
    );
    assert_eq!(examples["trace"]["frame"], 1);
    assert_eq!(examples["trace"]["clip"]["frame"], 1.0);
    assert_eq!(examples["trace"]["requested"]["drive"], 1.0);
    assert_eq!(examples["trace"]["effective"]["drive"], 1.0);
    for (name, request) in plan["requests"].as_object().unwrap() {
        let recorded: Vec<_> = examples["run"]["requests"][name]["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|output| output["file"].clone())
            .collect();
        assert_eq!(json!(recorded), request["outputs"]);
    }
}

#[test]
fn frame_start_captures_from_start_while_simulating_from_zero() {
    let r = resolve(animated(json!({"frames":{"start":3,"every":2}})));
    let frames = &r.requests["pulse"].animation.as_ref().unwrap().frames;
    assert_eq!(frames.captured_indices().collect::<Vec<_>>(), [3, 5]);
    assert_eq!(frames.captures(), 2);
    assert!(!frames.is_captured(1) && frames.is_captured(5));
    assert_eq!(r.simulation_updates, 5);
    assert_eq!(
        r.requests["pulse"].outputs,
        [
            "pulse--000003.png",
            "pulse--000005.png",
            "pulse--trace.jsonl"
        ]
    );
    assert_bad(
        animated(json!({"frames":{"start":6}})),
        "frames.start must be below",
    );
}

#[test]
fn camera_holds_outside_keys_and_interpolates_center_and_zoom_between() {
    let r = request(json!({}));
    assert_eq!(r.framing_at(3).unwrap(), r.framing);
    let doc = animated(json!({"rect":[0,0,100,50],"scale":1,"camera":[
        {"frame":2,"center":[0,0]},
        {"frame":4,"center":[20,-10],"zoom":4,"ease":"smooth"},
        {"frame":8,"center":[40,10],"zoom":1}]}));
    let r = &resolve(doc).requests["pulse"];
    let first = r.framing_at(0).unwrap();
    assert_eq!(first, r.framing_at(2).unwrap());
    assert_eq!(first.center, [0.0, 0.0]);
    assert_eq!(first.size, [100, 50]);
    let mid = r.framing_at(3).unwrap();
    assert_eq!(mid.center, [10.0, -5.0]);
    assert_eq!(mid.scale, 2.0);
    assert_eq!(mid.size, [100, 50]);
    assert_eq!(mid.height, 25.0);
    // Smoothstep at a quarter: 0.15625 of the way, geometric zoom 4 -> 1.
    let eased = r.framing_at(5).unwrap();
    assert_eq!(eased.center, [23.125, -6.875]);
    assert!((f64::from(eased.scale) - 4.0 * 0.25_f64.powf(0.15625)).abs() < 1e-5);
    assert_eq!(r.framing_at(9).unwrap().center, [40.0, 10.0]);
    assert_eq!(r.framing_at(9).unwrap().size, [100, 50]);
}

#[test]
fn camera_and_video_validate_before_rendering() {
    assert_bad(
        json!({"schema":1,"requests":{"a":{"camera":[{"frame":0,"center":[0,0]}]}}}),
        "require an animation",
    );
    assert_bad(
        json!({"schema":1,"requests":{"a":{"video":{"format":"mp4"}}}}),
        "require an animation",
    );
    assert_bad(
        animated(json!({"camera":[{"frame":2,"center":[0,0]},{"frame":2,"center":[1,0]}]})),
        "strictly increase",
    );
    assert_bad(
        animated(json!({"camera":[{"frame":0,"center":[0,0],"zoom":0}]})),
        "zoom must be finite and positive",
    );
    assert_bad(
        animated(json!({"video":{"format":"mp4"},"background":{"srgb":[0,0,0],"alpha":0}})),
        "mp4 cannot carry transparency",
    );
    assert_bad(
        animated(json!({"video":{"format":"avi"}})),
        "invalid render spec",
    );
}

#[test]
fn spec_errors_keep_their_sources() {
    use std::error::Error as _;
    let parse = |value: Value| {
        Document::parse(&serde_json::to_vec(&value).unwrap())
            .and_then(|d| d.resolve(&model()))
            .unwrap_err()
    };
    let error = parse(json!({"schema":1,"requests":{"a":{"video":{"format":"avi"}}}}));
    assert!(matches!(
        error,
        catchlight_cli::Error::RenderSpec {
            what: "invalid render spec",
            ..
        }
    ));
    assert!(
        error
            .source()
            .is_some_and(<dyn std::error::Error>::is::<serde_json::Error>)
    );
    let error = parse(json!({"schema":1,
        "animations":{"a":{"timestep":0.1,"length":2,
            "lanes":[{"param":"missing","interpolation":"Linear","keyframes":[{"frame":0,"value":1}]}]}},
        "requests":{"r":{"animation":{"source":"spec","name":"a"}}}}));
    assert!(matches!(&error, catchlight_cli::Error::RenderAnimation { name, .. } if name == "a"));
    assert!(
        error
            .source()
            .is_some_and(|s| s.to_string().contains("missing"))
    );
    assert!(matches!(
        parse_set("not an id=1"),
        Err(catchlight_cli::Error::BadId { .. })
    ));
}

#[test]
fn video_replaces_clean_frames_unless_kept() {
    let r = resolve(animated(
        json!({"frames":{"count":2},"video":{"format":"webm"},"geometry":["panel-a"]}),
    ));
    assert_eq!(
        r.requests["pulse"].outputs,
        [
            "pulse--000000--geometry.json",
            "pulse--000001--geometry.json",
            "pulse--trace.jsonl",
            "pulse.webm"
        ]
    );
    assert_eq!(r.output_files, 5);
    let r = resolve(animated(
        json!({"frames":{"count":2},"video":{"format":"gif","keep_frames":true}}),
    ));
    assert_eq!(
        r.requests["pulse"].outputs,
        [
            "pulse--000000.png",
            "pulse--000001.png",
            "pulse--trace.jsonl",
            "pulse.gif"
        ]
    );
    assert_eq!(r.output_files, 5);
    assert!((r.requests["pulse"].frame_interval().unwrap() - 0.016666667).abs() < 1e-7);
}

#[test]
fn controls_and_expressions_pose_in_the_host_order_and_flags_match_the_spec() {
    let m = model();
    let doc = Document::parse(include_bytes!("fixtures/render-spec.json")).unwrap();
    let open = doc.resolve(&m).unwrap().requests.remove("open").unwrap();
    assert_eq!(open.controls, BTreeMap::from([("mouth_open".into(), 0.5)]));
    assert_eq!(open.expressions, BTreeMap::from([("happy".into(), 0.5)]));

    let flags = ImageArgs {
        rect: Some("-500,-500,1000,1000".into()),
        scale: Some(0.512),
        motion_responses: Some(catchlight_cli::render::args::MotionResponsesArg::Off),
        control: vec!["mouth_open=0.5".into()],
        expression: vec!["happy=0.5".into()],
        ..ImageArgs::default()
    };
    let from_flags = Document::single(flags.request(&m).unwrap())
        .resolve(&m)
        .unwrap()
        .requests
        .remove("default")
        .unwrap();
    let mut a = serde_json::to_value(&from_flags).unwrap();
    let mut b = serde_json::to_value(&open).unwrap();
    a.as_object_mut().unwrap().remove("outputs");
    b.as_object_mut().unwrap().remove("outputs");
    assert_eq!(a, b);

    let value = |request: &ResolvedRequest, id: &str| {
        let runtime = catchlight_cli::render::frame::FrameRuntime::new(&m, request).unwrap();
        runtime
            .puppet
            .param_value(&ParamId::new(id).unwrap())
            .unwrap()
    };
    let closed = request(json!({"motion_responses":{"mode":"off"}}));
    assert_eq!(value(&closed, "closure"), 0.25);
    assert_eq!(value(&closed, "drive"), 0.25);
    // The expression pulls mouth_open from 0.5 halfway to 1 before the
    // mapping turns 0.75 into closure; its drive setting blends from rest.
    assert_eq!(value(&open, "closure"), 0.25 + 0.75 * 0.75);
    assert_eq!(value(&open, "drive"), 0.25 + 0.75 * 0.5);
    let controls_only = request(json!({"controls":{"mouth_open":1}}));
    assert_eq!(value(&controls_only, "closure"), 1.0);
    assert_eq!(value(&controls_only, "drive"), 0.25);

    // The viseme closes the mouth over the expression, and at half weight
    // lands halfway from the expression's mouth_open of 1.
    let speaking = |pp: f32| {
        request(json!({"motion_responses":{"mode":"off"},
            "expressions":{"happy":1},"visemes":{"pp":pp}}))
    };
    assert_eq!(value(&speaking(1.0), "closure"), 0.25);
    assert_eq!(value(&speaking(0.5), "closure"), 0.25 + 0.75 * 0.5);
    assert_eq!(value(&speaking(1.0), "drive"), 1.0);
    let flags = ImageArgs {
        motion_responses: Some(catchlight_cli::render::args::MotionResponsesArg::Off),
        expression: vec!["happy=1".into()],
        viseme: vec!["pp=0.5".into()],
        ..ImageArgs::default()
    };
    let from_flags = Document::single(flags.request(&m).unwrap())
        .resolve(&m)
        .unwrap()
        .requests
        .remove("default")
        .unwrap();
    assert_eq!(from_flags.visemes, BTreeMap::from([("pp".into(), 0.5)]));
    assert_eq!(value(&from_flags, "closure"), 0.25 + 0.75 * 0.5);
}

#[test]
fn controls_and_expressions_must_name_what_the_model_has() {
    let spec = |settings: Value| json!({"schema":1,"requests":{"default":settings}});
    for (settings, names) in [
        (
            json!({"controls":{"mouth_smile":0.5}}),
            &["control", "mouth_smile", "mouth_open"][..],
        ),
        (
            json!({"controls":{"mouth_open":-0.5}}),
            &["control", "mouth_open", "0..1"],
        ),
        (
            json!({"expressions":{"sad":1}}),
            &["expression", "sad", "happy"],
        ),
        (
            json!({"expressions":{"happy":1.5}}),
            &["expression", "happy", "0..1"],
        ),
        (
            json!({"visemes":{"happy":1}}),
            &["viseme", "happy", "pp", "aa"],
        ),
        (
            json!({"expressions":{"pp":1}}),
            &["expression", "pp", "happy"],
        ),
        (json!({"visemes":{"pp":-0.5}}), &["viseme", "pp", "0..1"]),
    ] {
        assert_bad_naming(spec(settings), names);
    }
    let bare = bare_model();
    for (settings, want) in [
        (json!({"controls":{"mouth_open":1}}), "catchlight.humanoid"),
        (json!({"expressions":{"happy":1}}), "catchlight.expressions"),
        (json!({"visemes":{"pp":1}}), "catchlight.expressions"),
    ] {
        let error = parse(spec(settings))
            .resolve(&bare)
            .unwrap_err()
            .to_string();
        assert!(error.contains(want), "wanted {want}, got {error}");
        assert!(error.contains("has none"), "{error}");
    }
    let duplicate = ImageArgs {
        control: vec!["mouth_open=0.5".into(), "mouth_open=1".into()],
        ..ImageArgs::default()
    };
    let error = duplicate.request(&model()).unwrap_err().to_string();
    assert!(error.contains("duplicate --control mouth_open"), "{error}");
    for text in ["mouth_open", "mouth_open=x", "mouth_open=inf"] {
        let flags = ImageArgs {
            control: vec![text.into()],
            ..ImageArgs::default()
        };
        assert!(flags.request(&model()).is_err(), "{text}");
    }
}

/// `bounds` evaluates the same request a render draws, without a GPU.
#[test]
fn a_control_and_an_expression_move_the_evaluated_model() {
    let dir = common::tmp("render-controls-bounds");
    let path = common::copy_fixture("two_param_grid", &dir);
    let p = path.to_str().unwrap();
    let run = |args: &[&str]| {
        let (code, stdout, stderr) = common::run(args);
        assert_eq!(code, 0, "{args:?}: {stderr}");
        stdout
    };
    common::edit(&path, |model| {
        use catchlight_extension_expressions::{Group, authoring};
        use catchlight_extension_humanoid::authoring::{ControlNames, map};
        let names = ControlNames::StandardOnly;
        map(
            model,
            "mouth_open",
            &ParamId::new("param-0").unwrap(),
            None,
            None,
            names,
        )
        .unwrap();
        for group in [Group::Expression, Group::Viseme] {
            let open = vec![ExpressionSetting::control("mouth_open", 1.0)];
            authoring::set(model, group, "aa", open, names).unwrap();
        }
    });
    let bounds = |extra: &[&str]| -> Value {
        let mut args = vec!["bounds", p, "--motion-responses", "off"];
        args.extend(extra);
        serde_json::from_str(&run(&args)).unwrap()
    };
    let rest = bounds(&[]);
    assert_eq!(rest["pose"]["param-0"], 0.0);
    for extra in [
        ["--control", "mouth_open=1"],
        ["--expression", "aa=1"],
        ["--viseme", "aa=1"],
    ] {
        let posed = bounds(&extra);
        assert_eq!(posed["pose"]["param-0"], 1.0, "{extra:?}");
        assert_ne!(posed["overall"], rest["overall"], "{extra:?}");
        assert_eq!(posed["overall"], bounds(&["--set", "param-0=1"])["overall"]);
    }

    let (code, stdout, stderr) =
        common::run(&["render", p, "--validate", "--control", "mouth_smile=1"]);
    assert_eq!(code, 2);
    assert!(stdout.is_empty());
    assert!(
        stderr.contains("control mouth_smile is not mapped by the model"),
        "{stderr}"
    );
    let (code, stdout, stderr) =
        common::run(&["render", p, "--validate", "--expression", "aa=0.5"]);
    assert_eq!(code, 0, "{stderr}");
    let plan: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        plan["requests"]["default"]["expressions"],
        json!({"aa": 0.5})
    );
    let (code, _, stderr) = common::run(&["bounds", p, "--viseme", "oh=1"]);
    assert_eq!(code, 2);
    assert!(
        stderr.contains("unknown viseme oh; the model has: aa"),
        "{stderr}"
    );
}

/// The example spec's `talk` fades `happy` in while `aa` cross-fades to `pp`.
#[test]
fn a_spec_clips_lanes_ramp_an_expression_and_cross_fade_two_visemes() {
    let m = model();
    let doc = Document::parse(include_bytes!("fixtures/render-spec.json")).unwrap();
    let talk = doc.resolve(&m).unwrap().requests.remove("talk").unwrap();
    let mut runtime = catchlight_cli::render::frame::FrameRuntime::new(&m, &talk).unwrap();
    let value = |runtime: &catchlight_cli::render::frame::FrameRuntime, id: &str| {
        runtime
            .puppet
            .param_value(&ParamId::new(id).unwrap())
            .unwrap()
    };
    for frame in 0..=10 {
        if frame > 0 {
            runtime.advance(&m);
        }
        if ![0, 3, 5, 10].contains(&frame) {
            continue;
        }
        let t = frame as f32 / 10.0;
        // `happy` at weight t opens the mouth to t, then the visemes, whose
        // weights sum to 1, set it to their mix: 1 - t. The mapping turns
        // that into closure, and happy's drive setting blends from rest.
        let closure = 0.25 + 0.75 * (1.0 - t);
        let drive = 0.25 + 0.75 * t;
        for (id, want) in [("closure", closure), ("drive", drive)] {
            let got = value(&runtime, id);
            assert!(
                (got - want).abs() < 1e-5,
                "frame {frame}: {id} {got} != {want}"
            );
        }
    }

    // A request's own weight yields to the lane on the same name.
    let mut with_weights = talk;
    with_weights.visemes = BTreeMap::from([("pp".into(), 1.0)]);
    with_weights.expressions = BTreeMap::from([("happy".into(), 1.0)]);
    let runtime = catchlight_cli::render::frame::FrameRuntime::new(&m, &with_weights).unwrap();
    assert_eq!(value(&runtime, "closure"), 1.0);
    assert_eq!(value(&runtime, "drive"), 0.25);
}

#[test]
fn a_spec_lane_must_name_one_target_the_model_has() {
    let spec = |lane: Value| {
        json!({"schema":1,
            "animations":{"a":{"timestep":0.1,"length":2,"lanes":[lane]}},
            "requests":{"r":{"animation":{"source":"spec","name":"a"}}}})
    };
    let keys = json!([{"frame":0,"value":1}]);
    for (lane, names) in [
        (
            json!({"control":"mouth_smile","interpolation":"Linear","keyframes":keys}),
            &["lane", "control", "mouth_smile", "mouth_open"][..],
        ),
        (
            json!({"expression":"sad","interpolation":"Linear","keyframes":keys}),
            &["lane", "expression", "sad", "happy"],
        ),
        (
            json!({"viseme":"oh","interpolation":"Linear","keyframes":keys}),
            &["lane", "viseme", "oh", "pp", "aa"],
        ),
        (
            json!({"expression":"aa","interpolation":"Linear","keyframes":keys}),
            &["lane", "expression", "aa", "happy"],
        ),
    ] {
        assert_bad_naming(spec(lane), names);
    }
    for lane in [
        json!({"interpolation":"Linear","keyframes":keys}),
        json!({"param":"drive","viseme":"aa","interpolation":"Linear","keyframes":keys}),
    ] {
        let error = Document::parse(&serde_json::to_vec(&spec(lane)).unwrap())
            .unwrap_err()
            .to_string();
        assert!(error.contains("exactly one"), "{error}");
    }
    let bare = bare_model();
    for (lane, want) in [
        (
            json!({"control":"mouth_open","interpolation":"Linear","keyframes":keys}),
            "catchlight.humanoid",
        ),
        (
            json!({"viseme":"aa","interpolation":"Linear","keyframes":keys}),
            "catchlight.expressions",
        ),
    ] {
        let error = parse(spec(lane)).resolve(&bare).unwrap_err().to_string();
        assert!(error.contains(want), "wanted {want}, got {error}");
    }
}

#[test]
fn the_schema_lets_a_lane_name_each_kind_of_target() {
    let schema = schema(false).unwrap();
    let lane = &schema["$defs"]["Lane"];
    for field in ["param", "control", "expression", "viseme"] {
        assert!(lane["properties"].get(field).is_some(), "{field}: {lane}");
    }
    assert_eq!(lane["oneOf"].as_array().unwrap().len(), 4, "{lane}");
    assert_eq!(lane["required"], json!(["interpolation"]), "{lane}");
}
