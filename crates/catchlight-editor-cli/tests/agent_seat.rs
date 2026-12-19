#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! What an agent does through the real binary against a real editor behind
//! its HTTP door: review as the person, and the commands that once had no
//! subcommand.

use std::path::PathBuf;
use std::process::Output;
use std::sync::Arc;

use catchlight_editor_protocol::{Command, ParamId, Reply, Request, ResponseBody, SessionId};
use catchlight_editor_server::{
    DesignPreferences, Editor, FileStorage, HttpOptions, ImageModel, bind_http,
};
use serde_json::{Value, json};

const TOKEN: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0";

struct Served {
    url: String,
    dir: PathBuf,
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// An editor whose session 1 holds the param `turn` (-2..2) and the part
/// `hat`; with `image_models`, one that keeps image models in its folder.
fn serve(tag: &str, image_models: bool) -> Served {
    let dir = std::env::temp_dir().join(format!("cl-seat-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut editor = Editor::with_storage(Arc::new(FileStorage::new(&dir).unwrap()))
        .with_preferences(Some(DesignPreferences::in_dir(dir.join("config"))));
    if image_models {
        editor = editor.with_image_model(Some(ImageModel::in_dir(dir.join("models"))));
    }
    let editor = Arc::new(editor);
    let handle = |command| match editor.handle(Request::new(1, command)) {
        Reply::Ok { body, .. } => body,
        other => panic!("{other:?}"),
    };
    let ResponseBody::Session { session, .. } = handle(Command::SessionNew {
        name: Some("seat".into()),
        source: None,
    }) else {
        panic!("no session");
    };
    assert_eq!(session, SessionId(1));
    handle(Command::ParamAdd {
        session,
        name: "turn".into(),
        min: -2.0,
        max: 2.0,
        default: 0.0,
        param: Some(ParamId::new("turn").unwrap()),
    });
    handle(Command::NodeAdd {
        session,
        parent: "root".parse().unwrap(),
        kind: catchlight_editor_protocol::NodeKindArg::Part,
        name: Some("hat".into()),
        node: Some("hat".parse().unwrap()),
    });
    let options = HttpOptions {
        token: Some(TOKEN.to_string()),
        ..HttpOptions::default()
    };
    let server = bind_http(editor, "127.0.0.1:0".parse().unwrap(), options).unwrap();
    let url = format!("http://127.0.0.1:{}", server.addr.port());
    std::thread::spawn(move || {
        let _ = server.serve();
    });
    Served { url, dir }
}

impl Served {
    fn run(&self, args: &[&str]) -> Output {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_catchlight-editor-cli"));
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("CATCHLIGHT_") {
                command.env_remove(&name);
            }
        }
        command
            .current_dir(&self.dir)
            .env("CATCHLIGHT_STATE_DIR", self.dir.join("state"))
            .env("CATCHLIGHT_AGENT_SESSION", "seat-agent")
            .args(["--server", &self.url, "--token", TOKEN, "--session", "1"])
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "{args:?}: {:?}\n{text}{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        text
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut all = vec!["--json"];
        all.extend(args);
        let reply: Value = serde_json::from_str(&self.ok(&all)).unwrap();
        reply["body"].clone()
    }

    fn refused(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(!out.status.success(), "{args:?} should fail");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    fn write(&self, name: &str, text: &str) -> String {
        let path = self.dir.join(name);
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_owned()
    }
}

#[test]
fn a_person_thread_keeps_its_pose_and_span_through_reply_send_and_resolve() {
    let s = serve("person", false);
    let clip = s.write(
        "clip.json",
        r#"{"title": "Head turn", "timestep": 0.016666668, "length": 240,
            "lanes": [{"param": "turn", "interpolation": "Linear",
                       "keyframes": [{"frame": 0, "value": -2}, {"frame": 239, "value": 2}]}]}"#,
    );
    s.ok(&["review", "clip", "put", &clip]);
    let pose = s.write("pose.json", r#"[{"param": "turn", "value": 1.25}]"#);

    let opened = s.json(&[
        "review",
        "open",
        "--node",
        "hat",
        "--human",
        "-m",
        "It snaps back here.",
        "--pose",
        &pose,
        "--clip",
        "1",
        "--from",
        "1.2",
        "--to",
        "1.8",
        "--spot",
        "-10,5",
        "--part",
        "hat",
        "--camera",
        "0,100,400",
    ]);
    let thread = &opened["thread"];
    assert_eq!(thread["pose"], json!([{"param": "turn", "value": 1.25}]));
    let first = &thread["comments"][0];
    assert_eq!(first["author"], json!({"role": "human"}));
    assert_eq!(first["delivery"], "unsent");
    assert_eq!(
        first["place"],
        json!({
            "moment": {"clip": 1, "revision": 1, "from": 1.2, "to": 1.8},
            "camera": {"center": [0.0, 100.0], "height": 400.0},
            "spot": {"min": [-10.0, 5.0], "max": [-10.0, 5.0], "parts": ["hat"]},
        })
    );
    let id = thread["thread"].as_u64().unwrap().to_string();

    let replied = s.json(&[
        "review",
        "reply",
        &id,
        "--human",
        "-m",
        "Keep the brim still.",
        "--clip",
        "1",
        "--at",
        "1.5",
    ]);
    assert_eq!(replied["thread"]["comments"][1]["delivery"], "unsent");
    s.ok(&["review", "send"]);
    let sent = s.json(&["review", "list"]);
    let comments = &sent["review"]["threads"][0]["comments"];
    assert_eq!(comments[0]["delivery"], "sent");
    assert_eq!(comments[1]["delivery"], "sent");

    let fetched = s.ok(&["review", "fetch"]);
    assert!(fetched.contains("opened at pose: turn=1.25"), "{fetched}");
    assert!(fetched.contains("from 1.20 s to 1.80 s"), "{fetched}");
    s.ok(&["review", "reply", &id, "-m", "Settled in two swings."]);

    let resolved = s.json(&["review", "resolve", &id]);
    assert_eq!(resolved["thread"]["status"], "resolved");
    let reopened = s.json(&["review", "reopen", &id]);
    assert_eq!(reopened["thread"]["status"], "open");

    let why = s.refused(&["review", "open", "--model", "--pose", "-"]);
    assert!(why.contains("-m"), "{why}");
    let about = s.ok(&["review", "reply", &id, "-m", "x", "--part", "hat"]);
    assert!(about.contains("about hat"), "a part with no spot: {about}");
}

#[test]
fn an_unsent_comment_is_edited_and_then_deleted_with_its_thread() {
    let s = serve("delete", false);
    s.ok(&["review", "open", "--model", "--human", "-m", "one"]);
    s.ok(&["review", "reply", "1", "--human", "-m", "two"]);
    let edited = s.json(&[
        "review",
        "edit",
        "1",
        "--comment",
        "2",
        "-m",
        "two, said better",
    ]);
    assert_eq!(edited["thread"]["comments"][1]["body"], "two, said better");
    s.ok(&["review", "delete", "1", "--comment", "2"]);
    let left = s.json(&["review", "list"]);
    let comments = &left["review"]["threads"][0]["comments"];
    assert_eq!(comments.as_array().unwrap().len(), 1, "{comments}");
    s.ok(&["review", "delete", "1", "--comment", "1"]);
    let review = s.json(&["review", "list", "--all"]);
    assert_eq!(review["review"]["threads"], json!([]));
}

#[test]
fn reads_and_edits_that_had_no_subcommand_have_one() {
    let s = serve("reach", false);
    s.ok(&[
        "node",
        "add",
        "--parent",
        "root",
        "--kind",
        "motion_response",
        "--id",
        "sway",
    ]);
    let response = s.write(
        "response.json",
        r#"{"inputs": [{"source": {"kind": "pose_param", "param": "turn"}, "gain": 0.5}],
            "period_s": 0.6, "damping_ratio": 0.5, "output_param": null}"#,
    );
    s.ok(&["node", "response", "sway", &response]);
    let info = s.ok(&["node", "info", "sway"]);
    assert!(
        info.contains(r#"motion-response {"inputs":[{"source""#),
        "{info}"
    );
    assert!(info.contains(r#""period_s":0.6"#), "{info}");
    let why = s.refused(&["node", "response", "hat", &response]);
    assert!(why.contains("not a motion response"), "{why}");

    let structure = s.json(&["structure", "get", "--detail"]);
    let ids: Vec<&str> = structure["structure"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["root", "hat", "sway"]);
    let mut nodes = structure["structure"]["nodes"].as_array().unwrap().clone();
    nodes.retain(|n| n["id"] != "sway");
    for node in &mut nodes {
        let id = node["id"].as_str().unwrap();
        node["id"] = json!(format!("copy-{id}"));
        if let Some(parent) = node["parent"].as_str() {
            node["parent"] = json!(format!("copy-{parent}"));
        }
    }
    let mut copy = structure["structure"].clone();
    copy["nodes"] = Value::Array(nodes);
    copy["params"] = json!([]);
    let file = s.write("copy.json", &copy.to_string());
    s.ok(&["structure", "import", &file, "--parent", "hat"]);
    let tree = s.ok(&["node", "tree"]);
    assert!(tree.contains("    copy-root [group]"), "{tree}");
    assert!(tree.contains("      copy-hat [part]"), "{tree}");

    let geometry = s.json(&[
        "geometry",
        "--node",
        "hat",
        "--fields",
        "world,uvs",
        "--param",
        "turn=1",
    ]);
    assert_eq!(geometry["pose"], json!([{"param": "turn", "value": 1.0}]));
    assert_eq!(geometry["nodes"][0]["node"], "hat");

    s.ok(&["export-clm", "out.clm"]);
    let bytes = std::fs::read(s.dir.join("out.clm")).unwrap();
    assert!(!bytes.is_empty());
}

#[test]
fn image_models_are_read_and_chosen_and_nothing_draws_without_one() {
    let s = serve("models", true);
    let before = s.json(&["character-job", "image-model", "--service", "gemini"]);
    assert_eq!(before["result"], "image_model");
    let chosen = s.json(&[
        "character-job",
        "image-model",
        "--service",
        "gemini",
        "--model",
        "gemini-test-model",
    ]);
    assert_eq!(chosen["model"], "gemini-test-model");
    let after = s.json(&["character-job", "image-model", "--service", "gemini"]);
    assert_eq!(after["model"], "gemini-test-model");

    let bare = serve("draw", false);
    let why = bare.refused(&["character-job", "draw", "mouth-sheet", "--out", "m.png"]);
    assert!(why.contains("image model"), "{why}");
    assert!(!bare.dir.join("m.png").exists());
}

/// A white drawing, 4 by 4 pixels.
const DRAWING: [u8; 72] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 4, 0, 0, 0, 4, 8, 2, 0,
    0, 0, 38, 147, 9, 41, 0, 0, 0, 15, 73, 68, 65, 84, 120, 156, 99, 248, 143, 4, 24, 136, 227, 0,
    0, 219, 144, 47, 209, 110, 69, 176, 178, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

#[test]
fn a_brief_is_its_art_and_words_and_holds_back_no_paid_run() {
    let s = serve("brief", false);
    s.ok(&["save", "seat.clp"]);
    std::fs::write(s.dir.join("girl.png"), DRAWING).unwrap();
    s.ok(&["character-job", "create", "--drawing", "girl.png"]);
    let set = s.ok(&[
        "brief",
        "set",
        "--art",
        "drawing",
        "--words",
        "shy, lively hair",
    ]);
    assert!(set.contains("words: shy, lively hair"), "{set}");
    let got = s.ok(&["brief", "get"]);
    assert_eq!(
        got,
        "art: drawing version 1, given as girl.png\nwords: shy, lively hair\n"
    );
    for gone in [
        &["brief", "set", "--for", "streaming"][..],
        &["brief", "set", "--budget", "3"],
        &["brief", "ask-budget"],
    ] {
        s.refused(gone);
    }
    let job = s.ok(&["character-job", "get"]);
    assert!(!job.contains("budget"), "{job}");

    s.ok(&["character-job", "set", "--blush", "off"]);
    let job = s.ok(&["character-job", "get"]);
    assert!(job.contains("  blush set by "), "{job}");
}

#[test]
fn the_design_preferences_are_read_and_added_to_outside_any_project() {
    let s = serve("preferences", false);
    assert!(
        s.ok(&["preferences", "get"])
            .contains("no design preferences yet")
    );
    assert_eq!(
        s.ok(&["preferences", "add", "subtle hair"]),
        "Design preferences saved: 1 line.\n"
    );
    assert_eq!(
        s.ok(&["preferences", "add", "never noodle arms"]),
        "Design preferences saved: 2 lines.\n"
    );
    assert_eq!(
        s.ok(&["preferences", "get"]),
        "subtle hair\nnever noodle arms\n"
    );
    assert_eq!(
        std::fs::read_to_string(s.dir.join("config/design-preferences.md")).unwrap(),
        "subtle hair\nnever noodle arms\n"
    );
    let text = s.write("preferences.md", "bold eyes\n");
    s.ok(&["preferences", "set", "--file", &text]);
    assert_eq!(s.json(&["preferences", "get"])["text"], "bold eyes");
}

#[test]
fn a_status_line_is_set_read_back_and_cleared() {
    let s = serve("status-line", false);
    assert!(s.ok(&["review", "status"]).contains("no status line"));
    s.ok(&["review", "status", "Fitting hair sway, 3 of 5"]);
    assert_eq!(
        s.ok(&["review", "status"]),
        "now: Fitting hair sway, 3 of 5\n"
    );
    let read: Value = serde_json::from_str(&s.ok(&["--json", "review", "status"])).unwrap();
    assert_eq!(read["activity"], "Fitting hair sway, 3 of 5");
    s.ok(&["review", "status", "--clear"]);
    assert!(s.ok(&["review", "status"]).contains("no status line"));
    s.refused(&["review", "status", "x", "--clear"]);
}

/// The preferences reach an agent's context only when it asks for them.
#[test]
fn only_preferences_get_prints_the_design_preferences() {
    const SECRET: &str = "PREFERENCE-LINE-7c1f";
    let s = serve("printed-once", false);
    s.ok(&["save", "seat.clp"]);
    std::fs::write(s.dir.join("girl.png"), DRAWING).unwrap();
    s.ok(&["character-job", "create", "--drawing", "girl.png"]);
    let file = s.write("preferences.md", &format!("{SECRET} set\n"));
    let mut printed = vec![
        s.ok(&["preferences", "set", "--file", &file]),
        s.ok(&["--json", "preferences", "set", "--file", &file]),
        s.ok(&["preferences", "add", &format!("{SECRET} added")]),
        s.ok(&["--json", "preferences", "add", "subtle hair"]),
    ];
    assert!(s.ok(&["preferences", "get"]).contains(SECRET));
    assert!(s.ok(&["--json", "preferences", "get"]).contains(SECRET));

    let others: &[&[&str]] = &[
        &["brief", "set", "--words", "shy"],
        &["brief", "get"],
        &["session", "list"],
        &["status"],
        &["character-job", "get"],
        &["review", "list"],
        &["version", "list"],
        &["--json", "brief", "get"],
        &["--json", "status"],
        &["--json", "session", "list"],
        &["--help"],
        &["preferences", "--help"],
    ];
    for args in others {
        printed.push(s.ok(args));
    }
    let index = s.ok(&["guide"]);
    let topics: Vec<String> = index
        .split("catchlight-editor-cli guide ")
        .skip(1)
        .filter_map(|rest| rest.split_whitespace().next())
        .map(|topic| {
            topic
                .trim_matches(|c: char| !c.is_alphanumeric() && c != '-')
                .to_owned()
        })
        .collect();
    assert!(!topics.is_empty(), "the index names its topics:\n{index}");
    printed.push(index);
    for topic in &topics {
        printed.push(s.ok(&["guide", topic]));
    }
    for (i, out) in printed.iter().enumerate() {
        assert!(
            !out.contains(SECRET),
            "output {i} printed the design preferences:\n{out}"
        );
    }
}

/// An editor whose session 1 holds `tests/models/<file>`.
fn serve_model(tag: &str, file: &str) -> Served {
    let dir = std::env::temp_dir().join(format!("cl-seat-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let editor = Arc::new(Editor::with_storage(Arc::new(
        FileStorage::new(&dir).unwrap(),
    )));
    let bytes = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/models")
            .join(file),
    )
    .unwrap();
    let mut attachments = catchlight_editor_server::Attachments::none();
    attachments.insert("model", bytes);
    let (reply, _) = editor.handle_with(
        Request::new(
            1,
            Command::SessionNew {
                name: Some("seat".into()),
                source: Some(catchlight_editor_protocol::SessionSource::Clm {}),
            },
        ),
        attachments,
    );
    assert!(
        matches!(
            reply,
            Reply::Ok {
                body: ResponseBody::Session {
                    session: SessionId(1),
                    ..
                },
                ..
            }
        ),
        "{reply:?}"
    );
    let options = HttpOptions {
        token: Some(TOKEN.to_string()),
        ..HttpOptions::default()
    };
    let server = bind_http(editor, "127.0.0.1:0".parse().unwrap(), options).unwrap();
    let url = format!("http://127.0.0.1:{}", server.addr.port());
    std::thread::spawn(move || {
        let _ = server.serve();
    });
    Served { url, dir }
}

/// A part of `node`'s subtree, depth first.
fn first_part(node: &Value) -> Option<String> {
    if node["kind"] == "part" {
        return Some(node["id"].as_str()?.to_owned());
    }
    node["children"].as_array()?.iter().find_map(first_part)
}

/// Width and height from a PNG's header.
fn png_size(path: &std::path::Path) -> [u32; 2] {
    let bytes = std::fs::read(path).unwrap();
    assert!(
        bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "{}",
        path.display()
    );
    let word = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    [word(16), word(20)]
}

#[test]
fn a_persons_nudge_is_kept_shown_and_drawn_beside_its_frame() {
    let s = serve_model("nudge", "quad_over_bg.clm");
    let tree = s.json(&["node", "tree"]);
    let part = first_part(&tree["root"]).unwrap();
    let mesh = s.json(&["mesh", "get", &part]);
    let vertices = mesh["mesh"]["verts"].as_array().unwrap().len();
    let offsets: Vec<[f32; 2]> = (0..vertices).map(|i| [0.0, i as f32]).collect();
    let nudge = s.write(
        "nudge.json",
        &json!({"nodes": [{"node": part, "offsets": offsets, "rotate": 0.25}]}).to_string(),
    );

    let opened = s.json(&[
        "review", "open", "--model", "--human", "-m", "", "--nudge", &nudge,
    ]);
    let place = &opened["thread"]["comments"][0]["place"];
    assert_eq!(place["nudge"]["nodes"][0]["node"], json!(part));
    assert_eq!(place["nudge"]["nodes"][0]["rotate"], json!(0.25));

    let shown = s.ok(&["review", "show", "1"]);
    let moved = vertices - 1;
    assert!(
        shown.contains(&format!(
            "nudged {part}: {moved} of {vertices} vertices moved, up to {:.1}, turned 14.3°",
            moved as f32
        )),
        "{shown}"
    );
    assert!(
        shown.contains("`review nudge show 1 --comment 1`"),
        "{shown}"
    );

    let drawn = s.ok(&[
        "review",
        "nudge",
        "show",
        "1",
        "--out",
        "nudge.png",
        "--size",
        "64x48",
        "--offsets",
        "offsets",
    ]);
    assert!(
        drawn.contains("the nudge on comment 1 of thread 1 -> nudge.png"),
        "{drawn}"
    );
    assert!(drawn.contains(&format!("offsets of {part} -> ")), "{drawn}");
    assert_eq!(png_size(&s.dir.join("nudge.png")), [64 * 2 + 4, 48]);
    let kept: Vec<[f32; 2]> = serde_json::from_str(
        &std::fs::read_to_string(s.dir.join("offsets").join(format!("{part}.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(kept, offsets, "what `deform vertices --file` reads");

    let reply = s.json(&["review", "nudge", "show", "1", "--out", "again.png"]);
    assert_eq!(reply["render"]["cell"], json!([768, 768]));
    assert_eq!(reply["render"]["comment"], json!(1));

    s.ok(&["review", "open", "--model", "--human", "-m", "no nudge"]);
    let why = s.refused(&["review", "nudge", "show", "2"]);
    assert!(why.contains("holds no nudge"), "{why}");
}

#[test]
fn a_preview_beside_the_drawing_writes_and_names_a_picture_a_tile() {
    let s = serve("beside", false);
    s.ok(&["save", "seat.clp"]);
    std::fs::write(s.dir.join("girl.png"), DRAWING).unwrap();
    s.ok(&["character-job", "create", "--drawing", "girl.png"]);
    let framing = ["--camera", "0,0,8", "--size", "16x16"];
    let mut whole = vec!["preview", "--beside", "drawing", "--out", "whole.png"];
    whole.extend(framing);
    let said = s.ok(&whole);
    assert!(said.starts_with("wrote "), "{said}");
    assert!(said.contains("drawing | live | differs"), "{said}");
    assert!(s.dir.join("whole.png").exists());

    let mut tiles = vec![
        "preview", "--beside", "drawing", "--tiles", "2x1", "--out", "t.png",
    ];
    tiles.extend(framing);
    let said = s.ok(&tiles);
    assert!(
        said.starts_with("2x1 tiles, the most differing first:"),
        "{said}"
    );
    for tile in ["r1c1", "r1c2"] {
        let path = s.dir.join(format!("t-{tile}.png"));
        assert!(path.exists(), "{tile}");
        assert!(said.contains(path.to_str().unwrap()), "{said}");
    }
    let mut json = vec!["--json"];
    json.extend(&tiles);
    let reply: Value = serde_json::from_str(&s.ok(&json)).unwrap();
    assert_eq!(reply["body"]["tiles"].as_array().unwrap().len(), 2);

    let why = s.refused(&["preview", "--tiles", "2x2", "--out", "t.png"]);
    assert!(why.contains("--beside"), "{why}");
    let why = s.refused(&["preview", "--beside", "version:9", "--out", "v.png"]);
    assert!(why.contains('9'), "{why}");
    let why = s.refused(&["preview", "--focus", "tail", "--out", "f.png"]);
    assert!(why.contains("tail"), "{why}");
    let why = s.refused(&["preview", "--pose", "mouth:aa=1", "--out", "p.png"]);
    assert!(why.contains("kind:name=value"), "{why}");

    let why = s.refused(&["character-job", "repaint", "layers/torso"]);
    assert!(why.contains("no layers"), "{why}");
    let why = s.refused(&[
        "character-job",
        "repaint",
        "layers/torso",
        "--box",
        "4,4,2,8",
    ]);
    assert!(why.contains("box"), "{why}");
    let why = s.refused(&[
        "character-job",
        "repaint",
        "layers/torso",
        "--preview",
        "p.png",
        "--rig",
    ]);
    assert!(why.contains("--rig"), "{why}");
}
