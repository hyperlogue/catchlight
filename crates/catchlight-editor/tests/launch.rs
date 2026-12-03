#![cfg(unix)]
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! A launch that finds an editor running hands over to it: a `serve`
//! beside another opens its page, and beside a native Editor, which has no
//! page, opens the model in its window and opens no browser. Each test has
//! its own connection file and keeps reviews and versions in its own
//! directory.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use catchlight_editor_protocol::{
    CONNECTION_ENV, Command as Cmd, Reply, Request, ResponseBody, SessionId,
};
use catchlight_editor_server::connection::{ConnectionFile, read_connection};
use catchlight_editor_server::launch::hand_over;
use catchlight_editor_server::{
    Editor, GrantedStorage, HttpOptions, NoKeptStore, OnLaunch, bind_http,
};

struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("cl-launch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        // Stands in for the browser opener, so a test sees what it was
        // asked to open.
        for opener in ["xdg-open", "open"] {
            let path = dir.join("bin").join(opener);
            std::fs::write(
                &path,
                format!(
                    "#!/bin/sh\necho \"$@\" >> {}\n",
                    dir.join("opened").display()
                ),
            )
            .unwrap();
            let mut permissions = std::fs::metadata(&path).unwrap().permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
            std::fs::set_permissions(&path, permissions).unwrap();
        }
        Self { dir }
    }

    fn connection(&self) -> PathBuf {
        self.dir.join("connection.json")
    }

    fn model(&self, folder: &str) -> PathBuf {
        let dir = self.dir.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        let model = dir.join("model.clm");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/models/legacy/format5_spines.clm"),
            &model,
        )
        .unwrap();
        model
    }

    fn launcher(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_catchlight-editor"));
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("CATCHLIGHT_") {
                command.env_remove(&name);
            }
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![self.dir.join("bin")];
        paths.extend(std::env::split_paths(&path));
        command
            .current_dir(&self.dir)
            .env(CONNECTION_ENV, self.connection())
            .env("CATCHLIGHT_KEEP", self.dir.join("kept"))
            .env("CATCHLIGHT_STATE_DIR", self.dir.join("state"))
            .env("PATH", std::env::join_paths(paths).unwrap());
        command
    }

    fn launch(&self, args: &[&str]) -> Output {
        self.launcher().args(args).output().unwrap()
    }

    fn opened(&self) -> String {
        std::fs::read_to_string(self.dir.join("opened")).unwrap_or_default()
    }

    /// The opener runs detached from the launch that started it.
    fn opened_eventually(&self) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let opened = self.opened();
            if !opened.is_empty() || Instant::now() >= deadline {
                return opened;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wait_for(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while read_connection(path).is_none() {
        assert!(Instant::now() < deadline, "no {}", path.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A native Editor as the agents' door shows it: no root, no page, and a
/// hook that hears each launch handed over to it.
struct Native {
    host: Arc<Editor>,
    launches: Arc<Mutex<Vec<Option<SessionId>>>>,
    _file: ConnectionFile,
}

impl Native {
    fn start(scratch: &Scratch, granted: &Path) -> Self {
        let storage = Arc::new(GrantedStorage::unrooted());
        storage.grant(granted).unwrap();
        let host = Arc::new(Editor::with_storage(storage).with_kept_store(Arc::new(NoKeptStore)));
        let launches = Arc::new(Mutex::new(Vec::new()));
        let heard = launches.clone();
        let server = bind_http(
            host.clone(),
            "127.0.0.1:0".parse().unwrap(),
            HttpOptions {
                serve_token: false,
                on_launch: Some(OnLaunch(Arc::new(move |session| {
                    heard.lock().unwrap().push(session);
                }))),
                ..HttpOptions::default()
            },
        )
        .unwrap();
        let file = ConnectionFile::write(&scratch.connection(), &server, None).unwrap();
        std::thread::spawn(move || server.serve());
        Self {
            host,
            launches,
            _file: file,
        }
    }

    fn sessions(&self) -> Vec<(SessionId, Option<String>)> {
        let reply = self.host.handle(Request {
            id: 1,
            command: Cmd::SessionList,
        });
        let Reply::Ok {
            body: ResponseBody::Sessions { sessions, .. },
            ..
        } = reply
        else {
            panic!("no session list: {reply:?}");
        };
        sessions.into_iter().map(|s| (s.session, s.file)).collect()
    }
}

#[test]
fn serve_beside_a_native_editor_opens_the_model_in_its_window_and_no_browser() {
    let scratch = Scratch::new("native-serve");
    let model = scratch.model("granted");
    let native = Native::start(&scratch, model.parent().unwrap());
    let key = model.display().to_string();

    let out = scratch.launch(&[&key]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.contains(&format!("opened {key} in the running Editor's window")),
        "{stderr}"
    );
    let sessions = native.sessions();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].1.as_deref(), Some(key.as_str()));
    assert_eq!(*native.launches.lock().unwrap(), [Some(sessions[0].0)]);
    assert_eq!(scratch.opened(), "", "a browser was opened");

    let out = scratch.launch(&[]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.contains("raised the running Editor's window"),
        "{stderr}"
    );
    assert_eq!(native.launches.lock().unwrap().len(), 2);
    assert_eq!(scratch.opened(), "");

    let out = scratch.launch(&[&key]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.contains(&format!(
            "showed {key}, already open as session {}, in the running Editor's window",
            sessions[0].0.0
        )),
        "{stderr}"
    );
    assert_eq!(native.sessions(), sessions, "the model was opened again");
    assert_eq!(native.launches.lock().unwrap()[2], Some(sessions[0].0));
}

#[test]
fn serve_beside_a_native_editor_is_refused_a_model_outside_its_folders() {
    let scratch = Scratch::new("native-refuse");
    let granted = scratch.model("granted");
    let outside = scratch.model("elsewhere");
    let native = Native::start(&scratch, granted.parent().unwrap());

    let out = scratch.launch(&[&outside.display().to_string()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(
        stderr.contains("drop it on the Editor's window or choose File > Open"),
        "{stderr}"
    );
    assert!(native.sessions().is_empty());
    assert!(
        native.launches.lock().unwrap().is_empty(),
        "a refused launch raised the window"
    );
}

#[test]
fn serve_beside_serve_opens_the_model_there_and_its_page() {
    let scratch = Scratch::new("serve-serve");
    let model = scratch.model("models");
    let mut first = scratch
        .launcher()
        .args(["--no-open", "--port", "0", "--root"])
        .arg(model.parent().unwrap())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for(&scratch.connection());
    let running = read_connection(&scratch.connection()).unwrap();

    // A build without `cargo xtask bundle-ui` serves no page.
    let page = hand_over(&running, None).unwrap().page;

    let key = model.display().to_string();
    let out = scratch.launch(&[&key]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let sessions =
        String::from_utf8_lossy(&scratch.launch(&["session", "list"]).stdout).into_owned();
    first.kill().unwrap();
    first.wait().unwrap();
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.contains(&format!("an editor is already running at {}", running.url)),
        "{stderr}"
    );
    assert!(sessions.contains("model"), "{sessions}");
    if page {
        let opened = scratch.opened_eventually();
        assert!(
            opened.starts_with(&format!("{}/#code=", running.url)),
            "{opened}"
        );
        assert!(!opened.contains(&running.token));
    } else {
        assert!(
            stderr.contains(&format!(
                "opened {key} in the editor already running at {}",
                running.url
            )),
            "{stderr}"
        );
        assert_eq!(scratch.opened(), "");
    }
}
