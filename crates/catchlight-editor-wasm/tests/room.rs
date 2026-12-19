//! The review room's rules as the browser asks for them: JSON in, JSON out.

#![expect(clippy::unwrap_used, reason = "a test aborts on a broken answer")]

use catchlight_editor_wasm::room;
use serde_json::{Value, json};

fn agent() -> Value {
    json!({ "role": "agent", "id": "a1", "name": "Claude" })
}

fn me() -> Value {
    json!({ "role": "human", "id": "me", "name": "Rin" })
}

fn version(n: u64, author: &Value, label: &str) -> Value {
    json!({
        "version": n, "label": label, "author": author, "time": 0, "rev": n * 10,
        "byte_length": 1, "sha256": "00",
    })
}

fn clip(id: u64, title: &str, version: u64) -> Value {
    json!({
        "clip": id, "title": title, "revision": 1, "timestep": 1.0 / 60.0, "length": 241,
        "lanes": [], "author": agent(), "version": version, "note": "Watch the fringe",
    })
}

fn comment(id: u64, author: &Value, body: &str, delivery: &str, extra: Value) -> Value {
    let mut comment = json!({
        "comment": id, "author": author, "body": body, "delivery": delivery, "rev": 20,
    });
    for (key, value) in extra.as_object().unwrap() {
        comment[key] = value.clone();
    }
    comment
}

fn thread(id: u64, comments: Vec<Value>) -> Value {
    json!({
        "thread": id, "target": { "kind": "model" }, "target_missing": false, "status": "open",
        "pose": [], "comments": comments,
    })
}

fn known() -> Value {
    let span = json!({ "place": { "moment": { "clip": 7, "revision": 1, "from": 1.2, "to": 1.8 },
        "camera": { "center": [0.0, 800.0], "height": 1600.0 },
        "spot": { "min": [10.0, 900.0], "max": [10.0, 900.0], "parts": ["fringe"] } } });
    let question = json!({ "options": [1, 2],
        "place": { "moment": { "clip": 7, "revision": 1, "from": 0.8, "to": 2.2 } } });
    json!({
        "versions": [version(1, &agent(), "first pass"), version(2, &agent(), "calmer hair")],
        "review": { "threads": [
            thread(1, vec![comment(10, &me(), "The fringe snaps back here.", "unsent", span)]),
            thread(2, vec![comment(11, &agent(), "Which reads better?", "delivered", question)]),
        ] },
        "clips": [clip(7, "Hair in motion", 2)],
        "viewer": { "id": "me", "name": "Rin" },
    })
}

fn ask(request: &Value) -> Value {
    serde_json::from_str(&room(&request.to_string()).unwrap()).unwrap()
}

#[test]
fn the_room_shows_rounds_the_card_and_the_held_clips_timeline() {
    let shown = ask(&json!({
        "want": "show",
        "known": known(),
        "working": {
            "held": { "clip": { "review": 7 }, "title": "Hair in motion", "note": null,
                "end": 4.0, "timestep": 1.0 / 60.0, "camera": false, "voice": false },
            "at": { "frame": 84, "time": 1.4, "playing": false, "clip_camera": false },
            "settings": { "speed": "half", "looping": "span", "span": [1.2, 1.8], "camera": "clip" },
            "looking": [11, 2],
            "names": { "fringe": "Fringe" },
        },
    }));
    let chips: Vec<&str> = shown["strip"]["chips"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["label"].as_str().unwrap())
        .collect();
    assert_eq!(chips, ["v1", "v2"]);
    assert_eq!(shown["strip"]["live"]["selected"], true);

    let card = &shown["card"];
    assert_eq!(card["heading"], "Round · v2 · 1 clip");
    assert_eq!(card["by"], "Saved by Claude");
    assert_eq!(card["clips"][0]["playing"], true);
    assert_eq!(card["changed"]["heading"], "What changed since v1");
    assert_eq!(card["changed"]["note"], "Reading what changed…");
    let question = &card["questions"][0];
    assert_eq!(
        question["plays"],
        "Each option plays “Hair in motion” 0.80–2.20 s"
    );
    assert_eq!(question["pick"]["label"], "Pick B · v2 · calmer hair");
    assert_eq!(question["pick"]["version"], 2);

    let transport = &shown["timeline"]["transport"];
    assert_eq!(transport["time_text"], "1.40 / 4.00 s");
    assert_eq!(transport["comment"], "Comment on 1.20–1.80 s");
    assert_eq!(transport["markers"][0]["state"], "unsent");
    assert!((transport["markers"][0]["to"].as_f64().unwrap() - 1.8).abs() < 1e-6);
    assert_eq!(
        shown["timeline"]["list"]["groups"][0]["heading"],
        "v2 · calmer hair"
    );

    let places = shown["places"].as_array().unwrap();
    assert_eq!(
        places[0]["chip"]["label"],
        "Hair in motion · 1.20–1.80 s · spot on Fringe"
    );
    assert_eq!(places[1]["chip"]["show"], "Show");
    assert_eq!(shown["switch"]["buttons"][2]["enabled"], true);
}

#[test]
fn send_draws_a_sheet_close_on_the_spot_and_a_whole_frame() {
    let frames = ask(&json!({
        "want": "frames", "known": known(), "session": 3, "viewport": [1600, 900],
    }));
    let frames = frames.as_array().unwrap();
    assert_eq!(frames.len(), 1, "only the unsent comment at a place");
    let draws = frames[0]["draws"].as_array().unwrap();
    assert_eq!(draws.len(), 2);
    let sheet = &draws[0]["command"];
    assert_eq!(sheet["cmd"], "clip_render");
    assert_eq!(sheet["frames"]["count"], 8);
    assert_eq!(sheet["columns"], 4);
    assert_eq!(
        sheet["revision"], 20,
        "the revision the comment was written on"
    );
    assert_eq!(draws[0]["fallback"]["cmd"], "clip_render");
    assert_eq!(draws[1]["command"]["size"], json!([768, 432]));
}

#[test]
fn a_verdict_opens_the_clips_own_thread_over_the_whole_clip() {
    let write = ask(&json!({
        "want": "verdict", "known": known(), "clip": 7, "verdict": "needs_work",
    }));
    assert_eq!(write["kind"], "open");
    assert_eq!(write["body"], "Needs work");
    assert_eq!(write["place"]["moment"]["to"], 4.0);
    let refused = room(
        &json!({ "want": "verdict", "known": known(), "clip": 9,
        "verdict": "right" })
        .to_string(),
    );
    assert!(refused.is_err());
}

#[test]
fn an_option_compares_in_the_options_order() {
    let sides = ask(
        &json!({ "want": "option", "options": [4, 5, 6], "version": 4,
        "before": 6 }),
    );
    assert_eq!(sides, json!([4, 6, "A"]));
    let sides = ask(&json!({ "want": "option", "options": [4, 5], "version": 5,
        "before": null }));
    assert_eq!(sides, json!([4, 5, "B"]));
}

#[test]
fn a_version_the_host_saved_on_its_own_is_no_round_and_the_drawing_is_b() {
    let mut known = known();
    let mut automatic = version(3, &agent(), "Before re-rig");
    automatic["automatic"] = json!(true);
    known["versions"].as_array_mut().unwrap().push(automatic);
    let shown = ask(&json!({
        "want": "show",
        "known": known,
        "working": {
            "compare": { "a": { "version": 2 }, "b": "drawing", "ready": [true, true],
                "layout": "side_by_side", "flip": "A", "camera": true, "pose": true,
                "time": true },
            "drawing": true,
        },
    }));
    let chips: Vec<&str> = shown["strip"]["chips"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["label"].as_str().unwrap())
        .collect();
    assert_eq!(chips, ["v1", "v2"]);
    assert_eq!(shown["card"]["version"], 2);
    let b = &shown["compare"]["sides"][1];
    assert_eq!(b["label"], "Drawing");
    let choices: Vec<&Value> = b["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["side"])
        .collect();
    assert_eq!(choices.last(), Some(&&json!("drawing")));
    assert_eq!(choices.len(), 4, "Live, v2, v1 and the drawing");
}
