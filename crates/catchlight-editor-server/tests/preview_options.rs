//! A session preview poses and draws as `catchlight-cli render` does:
//! controls, expressions and visemes by name, kept parts, a background and
//! an explicit camera and size.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

use std::collections::HashMap;

use catchlight_core::{Model, ModelNodeKind, NodeId};
use catchlight_editor_core::{Manifest, ModelManifestExt, TextureData};
use catchlight_editor_protocol::*;
use catchlight_editor_server::{Attachments, Editor};
use serde_json::{Value, json};

fn png(rgba: [u8; 4]) -> Vec<u8> {
    let mut img = image::RgbaImage::new(64, 64);
    for px in img.pixels_mut() {
        *px = image::Rgba(rgba);
    }
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

/// A red square `left` and a blue one `right`, each 64 units on a side,
/// centred 64 units either side of the origin.
fn model() -> Model {
    let manifest = Manifest::from_json(
        r#"{"textures":[{"id":"red","path":"red.png"},{"id":"blue","path":"blue.png"}],
            "nodes":[
              {"id":"left","kind":"part","texture":"red","mesh":{"auto":"quad"},"translate":[-64,0,0]},
              {"id":"right","kind":"part","texture":"blue","mesh":{"auto":"quad"},"translate":[64,0,0]}
            ]}"#,
    )
    .unwrap();
    let texture = |rgba| TextureData {
        encoding: catchlight_core::formats::clm::TextureEncoding::Png,
        bytes: png(rgba).into(),
    };
    let data = HashMap::from([
        ("red".to_string(), texture([220, 40, 40, 255])),
        ("blue".to_string(), texture([40, 40, 220, 255])),
    ]);
    let mut model = Model::from_manifest(&manifest, &data).unwrap();
    let parts: Vec<NodeId> = model
        .nodes_in_order()
        .into_iter()
        .filter(|id| matches!(model.node(id).unwrap().kind, ModelNodeKind::Part(_)))
        .collect();
    for (part, name) in parts.iter().zip(["left", "right"]) {
        model
            .rename_node_id(part, NodeId::new(name).unwrap())
            .unwrap();
    }
    model
}

fn send(editor: &Editor, command: Value) -> Reply {
    editor.handle(Request::new(1, serde_json::from_value(command).unwrap()))
}

fn ok(editor: &Editor, command: Value) {
    let reply = send(editor, command);
    assert!(matches!(reply, Reply::Ok { .. }), "{reply:?}");
}

/// `slide` fades `left` out; `head_yaw` at +1, the expression `happy` and
/// the viseme `aa` each set it to 1.
fn session() -> (Editor, SessionId) {
    let editor = Editor::new();
    let mut attachments = Attachments::none();
    attachments.insert("model", model().to_clm_bytes().unwrap());
    let session = match editor
        .handle_with(
            Request::new(
                1,
                Command::SessionNew {
                    name: None,
                    source: Some(SessionSource::Clm {}),
                },
            ),
            attachments,
        )
        .0
    {
        Reply::Ok {
            body: ResponseBody::Session { session, .. },
            ..
        } => session,
        other => panic!("{other:?}"),
    };
    let s = session.0;
    ok(
        &editor,
        json!({"cmd": "param_add", "session": s, "name": "Slide", "param": "slide"}),
    );
    ok(
        &editor,
        json!({"cmd": "binding_add", "session": s, "node": "left", "target": "opacity", "param": "slide"}),
    );
    let rev = editor.revision(session).unwrap();
    ok(
        &editor,
        json!({"cmd": "binding_cells_set", "session": s, "if_rev": rev, "node": "left",
               "target": "opacity", "param": "slide",
               "cells": [{"cell": [0, 0], "value": {"scalar": 1.0}},
                         {"cell": [1, 0], "value": {"scalar": 0.0}}]}),
    );
    ok(
        &editor,
        json!({"cmd": "humanoid_map", "session": s, "control": "head_yaw", "param": "slide",
               "stops": [0.0, 0.0, 1.0]}),
    );
    for (group, name) in [("expression", "happy"), ("viseme", "aa")] {
        ok(
            &editor,
            json!({"cmd": "expression_set", "session": s, "group": group, "name": name,
                   "settings": [{"param": "slide", "value": 1.0}]}),
        );
    }
    (editor, session)
}

/// Both squares at one world unit a pixel: `left` centred on (64, 64) and
/// `right` on (192, 64).
fn whole(options: Value) -> Value {
    let mut whole = json!({"size": [256, 128], "camera": {"center": [0.0, 0.0], "height": 128.0}});
    for (key, value) in options.as_object().unwrap() {
        whole[key] = value.clone();
    }
    whole
}

fn preview(editor: &Editor, session: SessionId, options: Value) -> image::RgbaImage {
    previewed(editor, session, options).0
}

fn previewed(
    editor: &Editor,
    session: SessionId,
    options: Value,
) -> (image::RgbaImage, PreviewInfo) {
    let mut command = options;
    command["cmd"] = "preview_render".into();
    command["session"] = session.0.into();
    let (reply, payload) = editor.handle_with(
        Request::new(1, serde_json::from_value(command).unwrap()),
        Attachments::none(),
    );
    let Reply::Ok {
        body: ResponseBody::Preview { preview },
        ..
    } = reply
    else {
        panic!("{reply:?}");
    };
    let image = image::load_from_memory(&payload.unwrap().bytes)
        .unwrap()
        .to_rgba8();
    assert_eq!(
        [image.width(), image.height()],
        [preview.width, preview.height]
    );
    (image, preview)
}

fn refused(editor: &Editor, session: SessionId, options: Value) -> (ErrorCode, String) {
    let mut command = options.clone();
    command["cmd"] = "preview_render".into();
    command["session"] = session.0.into();
    match send(editor, command) {
        Reply::Err { code, message, .. } => (code, message),
        other => panic!("{options}: {other:?}"),
    }
}

const RED: [u8; 4] = [220, 40, 40, 255];
const BLUE: [u8; 4] = [40, 40, 220, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];

fn near(px: &image::Rgba<u8>, want: [u8; 4]) -> bool {
    px.0.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 3)
}

#[test]
fn controls_expressions_and_visemes_pose_through_the_models_mappings() {
    let (editor, s) = session();
    let rest = preview(&editor, s, whole(json!({})));
    assert!(
        near(rest.get_pixel(64, 64), RED),
        "{:?}",
        rest.get_pixel(64, 64)
    );
    assert!(near(rest.get_pixel(192, 64), BLUE));
    assert!(near(rest.get_pixel(2, 2), WHITE), "white by default");

    for posed in [
        json!({"controls": [{"name": "head_yaw", "value": 1.0}]}),
        json!({"expressions": [{"name": "happy", "value": 1.0}]}),
        json!({"visemes": [{"name": "aa", "value": 1.0}]}),
        json!({"pose": [{"param": "slide", "value": 1.0}]}),
    ] {
        let image = preview(&editor, s, whole(posed.clone()));
        assert!(
            near(image.get_pixel(64, 64), WHITE),
            "{posed}: {:?}",
            image.get_pixel(64, 64)
        );
        assert!(near(image.get_pixel(192, 64), BLUE), "{posed}");
    }
    let half = preview(
        &editor,
        s,
        whole(json!({"controls": [{"name": "head_yaw", "value": 0.5}]})),
    );
    let px = half.get_pixel(64, 64);
    assert!(px[1] > 60 && px[1] < 240, "half faded: {px:?}");

    let back = preview(&editor, s, whole(json!({})));
    assert_eq!(rest, back, "a preview leaves no live input behind");
}

#[test]
fn keep_draws_only_the_parts_named_over_transparency() {
    let (editor, s) = session();
    let kept = preview(&editor, s, whole(json!({"keep": ["right"]})));
    assert_eq!(kept.get_pixel(64, 64)[3], 0, "left is not drawn");
    assert_eq!(
        kept.get_pixel(2, 2)[3],
        0,
        "transparent behind the kept parts"
    );
    assert!(near(kept.get_pixel(192, 64), BLUE));

    let on_white = preview(
        &editor,
        s,
        whole(json!({"keep": ["right"], "background": {"srgb": [1.0, 1.0, 1.0], "alpha": 1.0}})),
    );
    assert!(near(on_white.get_pixel(64, 64), WHITE));
}

#[test]
fn a_kept_part_outside_the_camera_is_named_and_without_one_is_framed() {
    let (editor, s) = session();
    let on_left = json!({"keep": ["right"], "camera": {"center": [-64.0, 0.0], "height": 64.0}});
    let (away, info) = previewed(&editor, s, whole(on_left));
    assert!(away.pixels().all(|p| p[3] == 0), "drawn, and empty");
    assert_eq!(info.outside, ["right"]);

    let (both, info) = previewed(&editor, s, whole(json!({"keep": ["left", "right"]})));
    assert!(info.outside.is_empty(), "each lies in the frame");
    assert!(near(both.get_pixel(64, 64), RED));

    let mut fitted = whole(json!({"keep": ["right"]}));
    fitted.as_object_mut().unwrap().remove("camera");
    let (fitted, info) = previewed(&editor, s, fitted);
    assert!(info.outside.is_empty());
    assert!(near(fitted.get_pixel(128, 64), BLUE), "framed on the part");
    assert_eq!(fitted.get_pixel(2, 64)[3], 0, "with room round it");
}

#[test]
fn a_background_is_any_colour_or_none() {
    let (editor, s) = session();
    let green = preview(
        &editor,
        s,
        whole(json!({"background": {"srgb": [0.0, 1.0, 0.0], "alpha": 1.0}})),
    );
    assert!(
        near(green.get_pixel(2, 2), [0, 255, 0, 255]),
        "{:?}",
        green.get_pixel(2, 2)
    );
    assert!(near(green.get_pixel(64, 64), RED));

    let clear = preview(
        &editor,
        s,
        whole(json!({"background": {"srgb": [0.0, 0.0, 0.0], "alpha": 0.0}})),
    );
    assert_eq!(clear.get_pixel(2, 2)[3], 0);
    assert!(
        near(clear.get_pixel(64, 64), RED),
        "straight alpha: the art keeps its own colour"
    );
}

#[test]
fn the_camera_and_size_frame_the_preview() {
    let (editor, s) = session();
    let right = preview(
        &editor,
        s,
        json!({"size": [40, 20], "camera": {"center": [64.0, 0.0], "height": 16.0}}),
    );
    assert_eq!([right.width(), right.height()], [40, 20]);
    for px in right.pixels() {
        assert!(near(px, BLUE), "the right square fills the frame: {px:?}");
    }
    let default = preview(&editor, s, json!({}));
    assert_eq!([default.width(), default.height()], [512, 512]);
}

#[test]
fn a_preview_refuses_what_render_refuses() {
    let (editor, s) = session();
    for (options, code, want) in [
        (
            json!({"controls": [{"name": "mouth_open", "value": 1.0}]}),
            ErrorCode::BadRequest,
            "control mouth_open is not mapped by the model; it maps: head_yaw",
        ),
        (
            json!({"controls": [{"name": "head_yaw", "value": 2.0}]}),
            ErrorCode::BadRequest,
            "control head_yaw must be finite in -1..1",
        ),
        (
            json!({"expressions": [{"name": "sad", "value": 1.0}]}),
            ErrorCode::BadRequest,
            "unknown expression sad; the model has: happy",
        ),
        (
            json!({"visemes": [{"name": "aa", "value": 1.5}]}),
            ErrorCode::BadRequest,
            "viseme aa weight must be finite in 0..1",
        ),
        (
            json!({"expressions": [{"name": "happy", "value": 1.0}, {"name": "happy", "value": 0.0}]}),
            ErrorCode::BadRequest,
            "named twice",
        ),
        (json!({"keep": ["nowhere"]}), ErrorCode::NoNode, "nowhere"),
        (
            json!({"background": {"srgb": [1.0, 1.0, 1.0], "alpha": 2.0}}),
            ErrorCode::BadRequest,
            "0..1",
        ),
        (
            json!({"camera": {"center": [0.0, 0.0], "height": 0.0}}),
            ErrorCode::BadRequest,
            "height above zero",
        ),
    ] {
        let (got, message) = refused(&editor, s, options.clone());
        assert_eq!(got, code, "{options}: {message}");
        assert!(message.contains(want), "{options}: {message}");
    }
}

#[test]
fn keep_takes_a_node_for_every_part_under_it_and_a_zone_for_its_parts() {
    let (editor, s) = session();
    let root = editor
        .with_model(s, |model| model.root().unwrap().clone())
        .unwrap();
    let all = preview(&editor, s, whole(json!({"keep": [root.as_str()]})));
    assert!(near(all.get_pixel(64, 64), RED) && near(all.get_pixel(192, 64), BLUE));

    ok(
        &editor,
        json!({"cmd": "humanoid_mark_zone", "session": s, "zone": "mystudio.right", "nodes": ["right"]}),
    );
    let zone = preview(&editor, s, whole(json!({"keep": ["mystudio.right"]})));
    assert_eq!(zone.get_pixel(64, 64)[3], 0, "left is in no such zone");
    assert!(near(zone.get_pixel(192, 64), BLUE));
}
