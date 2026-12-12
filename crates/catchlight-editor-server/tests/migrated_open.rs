#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! Opening a file in an older format tells the user what reading it changed.

#[path = "../../../tests/support/v5_spine.rs"]
mod v5;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use catchlight_editor_protocol::{
    Command, NodeKind, Reply, Request, ResponseBody, SessionId, SessionSource, TreeNode,
};
use catchlight_editor_server::{Attachments, Editor, FileStorage};

fn opened_from(model: Vec<u8>) -> Vec<String> {
    let mut attachments = Attachments::none();
    attachments.insert("model", model);
    let (reply, _) = Editor::new().handle_with(
        Request {
            id: 1,
            command: Command::SessionNew {
                name: None,
                source: Some(SessionSource::Clm {}),
            },
        },
        attachments,
    );
    let Reply::Ok {
        body: ResponseBody::Session { warnings, .. },
        ..
    } = reply
    else {
        panic!("{reply:?}")
    };
    warnings
}

#[test]
fn opening_a_file_with_a_spine_returns_what_its_removal_changed() {
    assert_eq!(opened_from(v5::file()), v5::WARNINGS);
}

#[test]
fn a_hundred_spines_open_with_a_few_warnings() {
    assert_eq!(opened_from(v5::hundred()), v5::HUNDRED);
}

#[test]
fn a_new_session_has_nothing_to_warn_about() {
    let (reply, _) = Editor::new().handle_with(
        Request {
            id: 1,
            command: Command::SessionNew {
                name: None,
                source: None,
            },
        },
        Attachments::none(),
    );
    let Reply::Ok {
        body: ResponseBody::Session { warnings, .. },
        ..
    } = reply
    else {
        panic!("{reply:?}")
    };
    assert!(warnings.is_empty());
}

fn tree(node: &TreeNode) -> Vec<(String, String, NodeKind)> {
    let mut out = Vec::new();
    for child in &node.children {
        out.push((node.id.to_string(), child.id.to_string(), child.kind));
        out.extend(tree(child));
    }
    out
}

/// What opening `tests/models/legacy/format5_spines.clm` warns.
const LEGACY: [&str; 3] = [
    "Removed 4 spines, \"Body\" (body), \"Arm\" (arm), \"Tail\" (tail) and 1 more: this \
     version of Catchlight has no spine nodes.",
    "The art beneath 3 spines, \"Body\" (body), \"Arm\" (arm) and \"Head\" (head), no longer \
     bends. The 3 nodes directly beneath them moved up, each to its nearest ancestor that remains.",
    "Dropped 1 binding on spine \"Body\" (body); its params stay in the model.",
];

/// A directory holding a copy of the committed format-5 model.
fn legacy_dir(tag: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(tag);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/models/legacy/format5_spines.clm"),
        dir.join("format5_spines.clm"),
    )
    .unwrap();
    dir
}

/// The committed format-5 model, opened by path as the launcher opens one.
#[test]
fn the_committed_format_5_model_opens_by_path_without_its_spines() {
    let dir = legacy_dir("migrated-open-legacy");
    let editor = Editor::with_storage(Arc::new(FileStorage::new(&dir).unwrap()));

    let reply = editor.handle(Request {
        id: 1,
        command: Command::SessionOpen {
            path: "format5_spines.clm".into(),
            unlocked: false,
        },
    });
    let Reply::Ok {
        body: ResponseBody::Session { session, warnings },
        ..
    } = reply
    else {
        panic!("{reply:?}")
    };
    assert_eq!(warnings, LEGACY);

    let reply = editor.handle(Request {
        id: 2,
        command: Command::NodeTree { session },
    });
    let Reply::Ok {
        body: ResponseBody::Tree { root },
        ..
    } = reply
    else {
        panic!("{reply:?}")
    };
    assert_eq!(root.id.as_str(), "root");
    let edges: Vec<(String, String, NodeKind)> = tree(&root);
    let expected: Vec<(String, String, NodeKind)> = ["torso", "hand", "face"]
        .into_iter()
        .map(|part| ("root".into(), part.into(), NodeKind::Part))
        .collect();
    assert_eq!(edges, expected);
    assert_eq!(session, SessionId(1));
}

/// A client attaching after the open, as a page does to the launcher's
/// session, reads the warnings from the session list.
#[test]
fn the_session_list_repeats_what_opening_each_session_changed() {
    let dir = legacy_dir("migrated-open-list");
    let editor = Editor::with_storage(Arc::new(FileStorage::new(&dir).unwrap()));
    for command in [
        Command::SessionOpen {
            path: "format5_spines.clm".into(),
            unlocked: false,
        },
        Command::SessionNew {
            name: None,
            source: None,
        },
    ] {
        let reply = editor.handle(Request { id: 1, command });
        assert!(matches!(reply, Reply::Ok { .. }), "{reply:?}");
    }
    let reply = editor.handle(Request {
        id: 2,
        command: Command::SessionList,
    });
    let Reply::Ok {
        body: ResponseBody::Sessions { sessions, .. },
        ..
    } = reply
    else {
        panic!("{reply:?}")
    };
    let listed: Vec<(SessionId, Vec<String>)> = sessions
        .into_iter()
        .map(|s| (s.session, s.warnings))
        .collect();
    assert_eq!(
        listed,
        [
            (SessionId(1), LEGACY.map(String::from).to_vec()),
            (SessionId(2), Vec::new()),
        ]
    );
}

/// `catchlight-editor-server <model>` says what reading it changed as it
/// opens it.
#[cfg(unix)]
#[test]
fn the_server_binary_warns_on_stderr_when_it_opens_a_format_5_model() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command as Process, Stdio};
    use std::time::Duration;

    let dir = legacy_dir("migrated-open-binary");
    let mut server = Process::new(env!("CARGO_BIN_EXE_catchlight-editor-server"))
        .args(["--http", "127.0.0.1:0", "--root"])
        .arg(&dir)
        .arg("format5_spines.clm")
        .current_dir(&dir)
        .env("XDG_RUNTIME_DIR", &dir)
        .env("CATCHLIGHT_KEEP", dir.join("kept"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = server.stderr.take().unwrap();
    let (lines, read) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            if lines.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let mut said = Vec::new();
    while let Ok(line) = read.recv_timeout(Duration::from_secs(30)) {
        let served = line.starts_with("catchlight-editor-server: http://");
        said.push(line);
        if served {
            break;
        }
    }
    let _ = server.kill();
    let _ = server.wait();
    let opened = said
        .iter()
        .position(|l| l.ends_with("opened format5_spines.clm"))
        .unwrap_or_else(|| panic!("{said:#?}"));
    let warned: Vec<&str> = said[opened + 1..]
        .iter()
        .filter_map(|l| l.strip_prefix("warning: "))
        .collect();
    assert_eq!(warned, LEGACY, "{said:#?}");
}
