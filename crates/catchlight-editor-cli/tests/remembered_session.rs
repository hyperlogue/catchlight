#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

//! The session a command remembers belongs to the editor that numbered it:
//! every editor numbers from 1, so another one's session 1 is not it.

use std::path::Path;
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::{Duration, Instant};

use catchlight_editor_protocol::{Command as Wire, Reply, Request};
use catchlight_editor_server::{Editor, serve_unix};

/// A new editor at `name`, holding sessions 1 to `sessions`.
fn serve_with(dir: &Path, name: &str, sessions: u64) {
    let editor = Arc::new(Editor::new());
    for id in 1..=sessions {
        let opened = editor.handle(Request::new(
            id,
            Wire::SessionNew {
                name: None,
                source: None,
            },
        ));
        assert!(matches!(opened, Reply::Ok { .. }), "{opened:?}");
    }
    let socket = dir.join(name);
    // A listener left behind keeps its thread, unreachable once its path is gone.
    let _ = std::fs::remove_file(&socket);
    let listening = socket.clone();
    std::thread::spawn(move || serve_unix(editor, &listening));
    let deadline = Instant::now() + Duration::from_secs(20);
    while std::os::unix::net::UnixStream::connect(&socket).is_err() {
        assert!(Instant::now() < deadline, "no editor at {name}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A new editor at `name`, holding sessions 1 and 2, so that none is the
/// only one open.
fn serve(dir: &Path, name: &str) {
    serve_with(dir, name, 2);
}

fn cli(dir: &Path, socket: &str, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_catchlight-editor-cli"));
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("CATCHLIGHT_") {
            command.env_remove(&name);
        }
    }
    command
        .current_dir(dir)
        .env("XDG_CACHE_HOME", dir.join("cache"))
        // Relative: an absolute temp path can outgrow `sun_path`.
        .args(["--socket", socket])
        .args(args)
        .output()
        .unwrap()
}

fn select(dir: &Path, socket: &str) {
    let out = cli(dir, socket, &["session", "use", "1"]);
    assert!(out.status.success(), "{out:?}");
}

/// Whether a command naming no session finds one.
fn selected(dir: &Path, socket: &str) -> bool {
    let out = cli(dir, socket, &["node", "tree"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() || err.contains("no session selected"),
        "{err}"
    );
    out.status.success()
}

#[test]
fn a_remembered_session_is_used_only_on_the_editor_that_numbered_it() {
    let dir = std::env::temp_dir().join(format!("cl-remembered-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    serve(&dir, "a.sock");
    serve(&dir, "b.sock");

    select(&dir, "a.sock");
    assert!(selected(&dir, "a.sock"));
    assert!(!selected(&dir, "b.sock"), "b's session 1 is not a's");

    select(&dir, "b.sock");
    assert!(selected(&dir, "b.sock"));
    serve(&dir, "b.sock");
    assert!(
        !selected(&dir, "b.sock"),
        "a new editor at the same socket numbered its session 1 afresh"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_closed_remembered_session_says_so_and_names_the_open_ones() {
    let dir = std::env::temp_dir().join(format!("cl-closed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    serve(&dir, "c.sock");
    let out = cli(&dir, "c.sock", &["session", "new"]);
    assert!(out.status.success(), "{out:?}");
    select(&dir, "c.sock");
    let out = cli(&dir, "c.sock", &["session", "close"]);
    assert!(out.status.success(), "{out:?}");

    let out = cli(&dir, "c.sock", &["review", "list"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("session 1, the one `session use` remembered, is closed; open now: 2 ("),
        "{err}"
    );
    let out = cli(&dir, "c.sock", &["session", "list"]);
    assert!(out.status.success(), "listing needs no session: {out:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn with_none_remembered_the_one_session_open_is_the_session() {
    let dir = std::env::temp_dir().join(format!("cl-only-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    serve_with(&dir, "d.sock", 1);
    assert!(selected(&dir, "d.sock"), "the only session open");
    let out = cli(&dir, "d.sock", &["session", "new"]);
    assert!(out.status.success(), "{out:?}");
    std::fs::remove_dir_all(dir.join("cache")).ok();
    assert!(!selected(&dir, "d.sock"), "two open: which is not said");
    std::fs::remove_dir_all(&dir).ok();
}
