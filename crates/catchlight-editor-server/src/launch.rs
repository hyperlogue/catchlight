//! What every program that starts an editor needs, so that one editor runs
//! per user: a lock held from the liveness check until the new connection
//! file is written, the check itself, and a connection file that leaves with
//! its process, on a signal too.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Tried first so a bookmark keeps working; any free port when it is taken.
pub const DEFAULT_PORT: u16 = 7323;

use catchlight_editor_protocol::{Reply, ResponseBody, SessionId};

use crate::HttpServer;
use crate::connection::{Connection, ConnectionFile, read_connection};

/// Held from the liveness check until the new record is written, so two
/// launches at once cannot both start. The OS drops it with the process.
#[derive(Debug)]
pub struct LaunchLock(#[expect(dead_code, reason = "held for its OS lock")] std::fs::File);

impl LaunchLock {
    /// Waits for the lock beside `connection`, creating its directory.
    pub fn take(connection: &Path) -> io::Result<Self> {
        let parent = connection.parent().unwrap_or_else(|| Path::new("."));
        let mut dir = std::fs::DirBuilder::new();
        dir.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
        dir.create(parent)
            .map_err(|e| context(e, format!("creating {}", parent.display())))?;
        let path = connection.with_extension("lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| context(e, format!("opening {}", path.display())))?;
        file.lock()
            .map_err(|e| context(e, format!("locking {}", path.display())))?;
        Ok(Self(file))
    }
}

/// What a launch finds at the connection file.
#[derive(Debug)]
pub enum Found {
    /// No editor answers there. The lock is held until the new editor's
    /// record is written, so no other launch starts one meanwhile.
    Nothing(LaunchLock),
    /// An editor answers; the launch hands over to it.
    Running(Connection),
}

/// The one check every launch makes before starting an editor. A record
/// whose door takes the connection but never answers may be a busy editor,
/// so it is refused rather than overwritten.
pub fn find(connection: &Path) -> io::Result<Found> {
    let lock = LaunchLock::take(connection)?;
    let Some(recorded) = read_connection(connection) else {
        return Ok(Found::Nothing(lock));
    };
    match ask(&recorded, "/request", SESSION_LIST) {
        Ok(_) => Ok(Found::Running(recorded)),
        Err(Unanswered::Silent) => Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            format!(
                "the editor at {} (process {}) did not answer; try again, or stop it",
                recorded.url, recorded.pid
            ),
        )),
        Err(Unanswered::Gone) => Ok(Found::Nothing(lock)),
    }
}

const SESSION_LIST: &str = r#"{"id":0,"cmd":"session_list"}"#;

/// A running editor's answer to a launch handed over to it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct Handed {
    /// Opens the editor's page once, in a browser.
    pub code: String,
    /// Whether the editor has a page; one without shows its own window.
    pub page: bool,
}

/// The session the running editor already has open on `file`, its storage
/// key: a launch shows that one rather than opening the file again.
#[must_use]
pub fn open_on(running: &Connection, file: &str) -> Option<SessionId> {
    let listed = post(running, "/request", SESSION_LIST)?;
    let Reply::Ok {
        body: ResponseBody::Sessions { sessions, .. },
        ..
    } = serde_json::from_slice(&listed).ok()?
    else {
        return None;
    };
    sessions
        .into_iter()
        .filter(|info| info.viewing.is_none() && info.file.as_deref() == Some(file))
        .map(|info| info.session)
        .min_by_key(|session| session.0)
}

/// What a launch did with the model it named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reached {
    /// The running editor opened it.
    Opened,
    /// It was already open there, as this session, which is shown instead.
    AlreadyOpen(SessionId),
}

/// The line a launch handed over to `running` tells the person. Only a
/// native Editor, with no page and no root, shows its own window.
#[must_use]
pub fn told(running: &Connection, handed: &Handed, model: Option<(&str, Reached)>) -> String {
    let url = &running.url;
    if !handed.page && running.root.is_none() {
        return match model {
            Some((model, Reached::Opened)) => {
                format!("opened {model} in the running Editor's window")
            }
            Some((model, Reached::AlreadyOpen(session))) => format!(
                "showed {model}, already open as session {}, in the running Editor's window",
                session.0
            ),
            None => "raised the running Editor's window".to_owned(),
        };
    }
    match model {
        Some((model, Reached::Opened)) => {
            format!("opened {model} in the editor already running at {url}")
        }
        Some((model, Reached::AlreadyOpen(session))) => format!(
            "{model} is already open as session {} in the editor running at {url}",
            session.0
        ),
        None => format!("an editor is already running at {url}"),
    }
}

/// Tells the running editor a launch came to it, with the session it
/// opened there, if any. `None` when it gave no answer.
#[must_use]
pub fn hand_over(running: &Connection, session: Option<SessionId>) -> Option<Handed> {
    let body = session.map_or_else(String::new, |session| {
        serde_json::json!({ "session": session }).to_string()
    });
    serde_json::from_slice(&post(running, "/launch", &body)?).ok()
}

fn context(error: io::Error, what: String) -> io::Error {
    io::Error::new(error.kind(), format!("{what}: {error}"))
}

/// A port reused by anything else, or a newer editor with another token, fails.
#[must_use]
pub fn live(connection: &Connection) -> bool {
    post(connection, "/request", SESSION_LIST).is_some()
}

/// The body of a 200 to one authenticated POST, or `None`.
#[must_use]
pub fn post(connection: &Connection, path: &str, body: &str) -> Option<Vec<u8>> {
    ask(connection, path, body).ok()
}

/// Why a POST brought no 200.
enum Unanswered {
    /// Nothing listens there, or something answered that is not this
    /// editor: another program on the port, or an editor with another token.
    Gone,
    /// The connection was taken but no whole answer came back in time.
    Silent,
}

fn ask(connection: &Connection, path: &str, body: &str) -> Result<Vec<u8>, Unanswered> {
    let addr = connection
        .url
        .strip_prefix("http://")
        .and_then(|a| a.parse::<SocketAddr>().ok())
        .filter(|addr| addr.ip().is_loopback())
        .ok_or(Unanswered::Gone)?;
    let mut stream =
        TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|_| Unanswered::Gone)?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        connection.token,
        body.len()
    );
    let mut response = Vec::new();
    stream
        .write_all(request.as_bytes())
        .map_err(|_| Unanswered::Silent)?;
    let read = stream.read_to_end(&mut response);
    match response.windows(4).position(|w| w == b"\r\n\r\n") {
        None => Err(Unanswered::Silent),
        Some(_) if !response.starts_with(b"HTTP/1.1 200") => Err(Unanswered::Gone),
        Some(_) if read.is_err() => Err(Unanswered::Silent),
        Some(head) => Ok(response.split_off(head + 4)),
    }
}

/// The connection file of the editor this process serves. Dropping it, or
/// a signal once [`Self::remove_on_termination`] is called, removes it.
#[derive(Debug)]
pub struct Served {
    file: Arc<Mutex<Option<ConnectionFile>>>,
}

impl Served {
    /// `root` is the editor's [`FileStorage::root`](crate::FileStorage::root),
    /// or `None` for a host with no root.
    pub fn write(path: &Path, server: &HttpServer, root: Option<&Path>) -> io::Result<Self> {
        Ok(Self {
            file: Arc::new(Mutex::new(Some(ConnectionFile::write(path, server, root)?))),
        })
    }

    /// Exits on the first SIGINT, SIGTERM or SIGHUP with the shell's code
    /// for it, removing the file first: a signal skips destructors.
    pub fn remove_on_termination(&self) -> io::Result<()> {
        let file = self.file.clone();
        on_termination(move |code| {
            if let Ok(mut file) = file.lock() {
                file.take();
            }
            std::process::exit(code);
        })
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        if let Ok(mut file) = self.file.lock() {
            file.take();
        }
    }
}

/// Runs `stop` with the shell's exit code for the first SIGINT, SIGTERM or
/// SIGHUP: 128 plus the signal's number.
#[cfg(unix)]
fn on_termination(stop: impl FnOnce(i32) + Send + 'static) -> io::Result<()> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGTERM, SIGHUP])?;
    std::thread::spawn(move || {
        if let Some(signal) = signals.forever().next() {
            stop(128 + signal);
        }
    });
    Ok(())
}

/// Windows names no signal, so every way of stopping exits as Ctrl-C does.
#[cfg(not(unix))]
fn on_termination(stop: impl FnOnce(i32) + Send + 'static) -> io::Result<()> {
    let mut stop = Some(stop);
    ctrlc::set_handler(move || {
        if let Some(stop) = stop.take() {
            stop(130);
        }
    })
    .map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Editor, HttpOptions, bind_http};

    #[test]
    fn a_record_whose_port_answers_with_another_token_is_not_live() {
        let server = bind_http(
            Arc::new(Editor::new()),
            "127.0.0.1:0".parse().unwrap(),
            HttpOptions {
                serve_token: false,
                ..HttpOptions::default()
            },
        )
        .unwrap();
        let mut record = Connection {
            url: format!("http://{}", server.addr),
            token: server.token.clone(),
            pid: 1,
            version: String::new(),
            root: None,
        };
        std::thread::spawn(move || server.serve());
        assert!(live(&record));
        record.token = "someone-else".into();
        assert!(!live(&record));
        record.url = "http://127.0.0.1:1".into();
        assert!(!live(&record));
    }

    #[test]
    fn the_served_record_leaves_when_dropped() {
        let dir = std::env::temp_dir().join(format!("catchlight-served-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("connection.json");
        let lock = LaunchLock::take(&path).unwrap();
        let server = bind_http(
            Arc::new(Editor::new()),
            "127.0.0.1:0".parse().unwrap(),
            HttpOptions::default(),
        )
        .unwrap();
        let served = Served::write(&path, &server, None).unwrap();
        drop(lock);
        assert!(path.exists());
        drop(served);
        assert!(!path.exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_launch_finds_a_live_editor_and_starts_past_a_dead_ones_record() {
        let dir = std::env::temp_dir().join(format!("catchlight-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("connection.json");
        assert!(matches!(find(&path).unwrap(), Found::Nothing(_)));

        let dead = Connection {
            url: "http://127.0.0.1:1".into(),
            token: "t".into(),
            pid: 1,
            version: String::new(),
            root: None,
        };
        std::fs::write(&path, serde_json::to_vec(&dead).unwrap()).unwrap();
        assert!(matches!(find(&path).unwrap(), Found::Nothing(_)));

        let server = bind_http(
            Arc::new(Editor::new()),
            "127.0.0.1:0".parse().unwrap(),
            HttpOptions::default(),
        )
        .unwrap();
        let served = Served::write(&path, &server, None).unwrap();
        std::thread::spawn(move || server.serve());
        match find(&path).unwrap() {
            Found::Running(running) => assert_eq!(running, read_connection(&path).unwrap()),
            Found::Nothing(_) => panic!("the live editor was not found"),
        }
        drop(served);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_handed_over_launch_reaches_the_hook_and_says_whether_there_is_a_page() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let hook = heard.clone();
        let server = bind_http(
            Arc::new(Editor::new()),
            "127.0.0.1:0".parse().unwrap(),
            HttpOptions {
                on_launch: Some(crate::OnLaunch(Arc::new(move |session| {
                    hook.lock().unwrap().push(session);
                }))),
                ..HttpOptions::default()
            },
        )
        .unwrap();
        let record = Connection {
            url: format!("http://{}", server.addr),
            token: server.token.clone(),
            pid: 1,
            version: String::new(),
            root: None,
        };
        std::thread::spawn(move || server.serve());
        let handed = hand_over(&record, Some(SessionId(4))).unwrap();
        assert!(!handed.page);
        assert!(!handed.code.is_empty());
        assert!(hand_over(&record, None).is_some());
        assert_eq!(*heard.lock().unwrap(), [Some(SessionId(4)), None]);
        assert!(
            post(&record, "/launch", "{").is_none(),
            "a malformed body is refused"
        );
    }

    #[test]
    fn a_record_whose_door_takes_the_connection_but_never_answers_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("catchlight-silent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("connection.json");
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let silent = Connection {
            url: format!("http://{}", busy.local_addr().unwrap()),
            token: "t".into(),
            pid: 42,
            version: String::new(),
            root: None,
        };
        let written = serde_json::to_vec(&silent).unwrap();
        std::fs::write(&path, &written).unwrap();
        let why = find(&path).unwrap_err();
        assert!(why.to_string().contains("did not answer"), "{why}");
        assert_eq!(std::fs::read(&path).unwrap(), written);
        drop(busy);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_handed_over_launch_says_whether_it_opened_or_showed_the_model() {
        let mut running = Connection {
            url: "http://127.0.0.1:7323".into(),
            token: String::new(),
            pid: 1,
            version: String::new(),
            root: None,
        };
        let window = Handed {
            code: String::new(),
            page: false,
        };
        let shown = Some(("a.clm", Reached::AlreadyOpen(SessionId(1))));
        let opened = Some(("a.clm", Reached::Opened));
        assert_eq!(
            told(&running, &window, opened),
            "opened a.clm in the running Editor's window"
        );
        assert_eq!(
            told(&running, &window, shown),
            "showed a.clm, already open as session 1, in the running Editor's window"
        );
        assert_eq!(
            told(&running, &window, None),
            "raised the running Editor's window"
        );
        running.root = Some("/models".into());
        assert_eq!(
            told(&running, &window, shown),
            "a.clm is already open as session 1 in the editor running at http://127.0.0.1:7323"
        );
        assert_eq!(
            told(&running, &window, opened),
            "opened a.clm in the editor already running at http://127.0.0.1:7323"
        );
    }
}
