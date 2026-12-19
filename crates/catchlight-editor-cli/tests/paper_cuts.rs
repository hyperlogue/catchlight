#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! The small refusals every authoring agent hit once, each in the situation
//! that drew it, through the real binary against a real editor.

use std::path::PathBuf;
use std::process::{Child, Output, Stdio};
use std::sync::Arc;

use catchlight_editor_protocol::{Command, NodeKindArg, ParamId, Reply, Request, ResponseBody};
use catchlight_editor_server::{Editor, FileStorage, HttpOptions, bind_http};
use serde_json::Value;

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

/// An editor whose session 1 holds the param `turn` and the part `hat`.
fn serve(tag: &str) -> Served {
    let dir = std::env::temp_dir().join(format!("cl-cuts-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let editor = Arc::new(Editor::with_storage(Arc::new(
        FileStorage::new(&dir).unwrap(),
    )));
    let handle = |command| match editor.handle(Request::new(1, command)) {
        Reply::Ok { body, .. } => body,
        other => panic!("{other:?}"),
    };
    let ResponseBody::Session { session, .. } = handle(Command::SessionNew {
        name: Some("cuts".into()),
        source: None,
    }) else {
        panic!("no session");
    };
    handle(Command::ParamAdd {
        session,
        name: "turn".into(),
        min: -1.0,
        max: 1.0,
        default: 0.0,
        param: Some(ParamId::new("turn").unwrap()),
    });
    handle(Command::NodeAdd {
        session,
        parent: "root".parse().unwrap(),
        kind: NodeKindArg::Part,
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
    /// The binary, reaching this editor, with no session named or
    /// remembered: the only one open is the session.
    fn command(&self, args: &[&str]) -> std::process::Command {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_catchlight-editor-cli"));
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("CATCHLIGHT_") {
                command.env_remove(&name);
            }
        }
        command
            .current_dir(&self.dir)
            .env("CATCHLIGHT_STATE_DIR", self.dir.join("state"))
            .env("CATCHLIGHT_AGENT_SESSION", "cuts-agent")
            .args(["--server", &self.url, "--token", TOKEN])
            .args(args);
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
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

    fn refused(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(!out.status.success(), "{args:?} should fail");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    fn spawn(&self, args: &[&str]) -> Child {
        self.command(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }
}

#[test]
fn a_copy_says_its_id_alone_last_and_get_prints_one_field() {
    let s = serve("copy");
    let said = s.ok(&["node", "duplicate", "hat"]);
    let copy = said.lines().last().unwrap().to_owned();
    assert!(
        !copy.contains(' ') && copy != "hat",
        "the last line is the copy's Id alone: {said}"
    );
    assert!(s.ok(&["node", "tree"]).contains(&copy));

    let got = s.ok(&["node", "duplicate", "hat", "--get", "body.node"]);
    assert_eq!(got.lines().count(), 1, "{got}");
    assert!(!got.contains('"'), "a string prints bare: {got}");

    let whole: Value = serde_json::from_str(&s.ok(&["status", "--get", "body"])).unwrap();
    assert!(
        whole.is_object(),
        "a field that is not a scalar prints as JSON"
    );

    let missing = s.refused(&["status", "--get", "body.status.nodes"]);
    assert!(
        missing.contains("has no \"nodes\"") && missing.contains("node_count"),
        "names the fields there are: {missing}"
    );
    let reply: Value = serde_json::from_str(&s.ok(&["binding", "list", "--json"])).unwrap();
    assert!(reply.get("body").is_some(), "the result is under body");
}

#[test]
fn bindings_list_without_a_node_and_a_missing_cell_names_those_there_are() {
    let s = serve("bindings");
    s.ok(&[
        "binding", "add", "--param", "turn", "--node", "hat", "--target", "tx",
    ]);
    let listed = s.ok(&["binding", "list"]);
    assert!(
        listed.contains("node hat") && listed.contains("binding tx"),
        "{listed}"
    );
    let wrong = s.refused(&[
        "binding", "key", "--param", "turn", "--node", "hat", "--target", "tx", "--cell", "5,0",
        "--value", "1",
    ]);
    assert!(wrong.contains("has cells 0,0 to"), "{wrong}");
    s.ok(&[
        "binding", "key", "--param", "turn", "--node", "hat", "--target", "tx", "--cell", "1,0",
        "--value", "1",
    ]);
}

#[test]
fn a_reply_that_saves_a_version_and_names_one_says_which_to_drop() {
    let s = serve("versions");
    s.ok(&["version", "save", "-l", "first"]);
    let opened: Value = serde_json::from_str(&s.ok(&[
        "review", "open", "--model", "--human", "-m", "Look", "--json",
    ]))
    .unwrap();
    let thread = opened["body"]["thread"]["thread"].to_string();
    let both = s.refused(&[
        "review",
        "reply",
        &thread,
        "-m",
        "Done",
        "--version",
        "1",
        "--save-version",
        "second",
    ]);
    assert!(
        both.contains("drop --version 1") && both.contains("drop --save-version"),
        "{both}"
    );
}

#[test]
fn the_person_waits_for_an_agents_round_or_reply() {
    let s = serve("watch");
    s.ok(&[
        "review",
        "open",
        "--model",
        "--human",
        "-m",
        "The hat is too big",
    ]);
    s.ok(&["review", "send"]);
    let waiting = s.spawn(&["review", "watch", "--human", "--timeout", "30"]);
    std::thread::sleep(std::time::Duration::from_millis(1500));
    s.ok(&["review", "reply", "1", "-m", "Made it smaller."]);
    let out = waiting.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(said.contains("Made it smaller."), "{said}");

    s.ok(&["review", "reply", "1", "--human", "-m", "Better."]);
    let waiting = s.spawn(&["review", "watch", "--human", "--timeout", "30"]);
    std::thread::sleep(std::time::Duration::from_millis(1500));
    s.ok(&["version", "save", "-l", "Round 2"]);
    s.ok(&[
        "review",
        "open",
        "--model",
        "--version",
        "1",
        "-m",
        "Round 2: the hat",
    ]);
    let out = waiting.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(
        said.contains("Round 2: the hat"),
        "an agent's round: {said}"
    );
    assert!(
        !said.contains("Made it smaller."),
        "only what came after: {said}"
    );

    let quiet = s.run(&["review", "watch", "--human", "--timeout", "1"]);
    assert_eq!(quiet.status.code(), Some(0), "already answered");
    s.ok(&["review", "reply", "1", "--human", "-m", "Thanks."]);
    let quiet = s.run(&["review", "watch", "--human", "--timeout", "1"]);
    assert_eq!(
        quiet.status.code(),
        Some(3),
        "nothing since the person's last"
    );
}
