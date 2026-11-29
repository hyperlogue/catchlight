//! `session open` on the committed format-5 model, through the real binary
//! and a real editor behind its HTTP door, prints what reading it changed.

use std::path::Path;
use std::sync::Arc;

use catchlight_editor_server::{Editor, FileStorage, HttpOptions, bind_http};

const TOKEN: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0";

#[test]
fn opening_a_format_5_model_prints_its_few_warnings_and_the_session() {
    let dir = std::env::temp_dir().join(format!("cl-migrated-open-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/models/legacy/format5_spines.clm"),
        dir.join("format5_spines.clm"),
    )
    .unwrap();
    let editor = Arc::new(Editor::with_storage(Arc::new(
        FileStorage::new(&dir).unwrap(),
    )));
    let options = HttpOptions {
        token: Some(TOKEN.to_string()),
        ..HttpOptions::default()
    };
    let server = bind_http(editor, "127.0.0.1:0".parse().unwrap(), options).unwrap();
    let url = format!("http://127.0.0.1:{}", server.addr.port());
    std::thread::spawn(move || {
        let _ = server.serve();
    });

    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_catchlight-editor"));
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("CATCHLIGHT_") {
            command.env_remove(&name);
        }
    }
    let out = command
        .current_dir(&dir)
        .env("CATCHLIGHT_STATE_DIR", dir.join("state"))
        .args(["--server", &url, "--token", TOKEN])
        .args(["session", "open", "format5_spines.clm"])
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success(), "{stderr}");
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "session 1\n");
    assert_eq!(
        stderr,
        "warning: Removed 4 spines, \"Body\" (body), \"Arm\" (arm), \"Tail\" (tail) and 1 more: \
         this version of Catchlight has no spine nodes.\n\
         warning: The art beneath 3 spines, \"Body\" (body), \"Arm\" (arm) and \"Head\" (head), \
         no longer bends. The 3 nodes directly beneath them moved up, each to its nearest \
         ancestor that remains.\n\
         warning: Dropped 1 binding on spine \"Body\" (body); its params stay in the model.\n"
    );
}

/// `catchlight-editor <model>` opens the model before it serves, and says
/// what reading it changed.
#[cfg(unix)]
#[test]
fn the_launcher_warns_on_stderr_when_it_opens_a_format_5_model() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let dir = std::env::temp_dir().join(format!("cl-migrated-launch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/models/legacy/format5_spines.clm"),
        dir.join("format5_spines.clm"),
    )
    .unwrap();
    let connection = dir.join("connection.json");
    let launcher = std::process::Command::new(env!("CARGO_BIN_EXE_catchlight-editor"))
        .args(["--no-open", "--port", "0", "format5_spines.clm"])
        .current_dir(&dir)
        .env(catchlight_editor_protocol::CONNECTION_ENV, &connection)
        .env("CATCHLIGHT_KEEP", dir.join("kept"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !connection.exists() {
        assert!(Instant::now() < deadline, "the launcher never served");
        std::thread::sleep(Duration::from_millis(20));
    }
    let stopped = std::process::Command::new("kill")
        .args(["-TERM", &launcher.id().to_string()])
        .status()
        .unwrap();
    assert!(stopped.success());
    let out = launcher.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let stderr = String::from_utf8(out.stderr).unwrap();
    let warned: Vec<&str> = stderr
        .lines()
        .skip_while(|l| {
            !(l.starts_with("catchlight-editor: opened ") && l.ends_with("/format5_spines.clm"))
        })
        .filter_map(|l| l.strip_prefix("warning: "))
        .collect();
    assert_eq!(
        warned,
        [
            "Removed 4 spines, \"Body\" (body), \"Arm\" (arm), \"Tail\" (tail) and 1 more: this \
             version of Catchlight has no spine nodes.",
            "The art beneath 3 spines, \"Body\" (body), \"Arm\" (arm) and \"Head\" (head), no \
             longer bends. The 3 nodes directly beneath them moved up, each to its nearest \
             ancestor that remains.",
            "Dropped 1 binding on spine \"Body\" (body); its params stay in the model.",
        ],
        "{stderr}"
    );
}
