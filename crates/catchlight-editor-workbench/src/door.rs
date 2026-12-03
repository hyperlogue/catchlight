//! The door local agents drive the native Editor through: the HTTP door
//! `catchlight-editor serve` opens, with no web page, recorded in the same
//! connection file so `catchlight-editor <command>` and the Python client
//! find it unchanged.

use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use catchlight_editor_protocol::{Command, Reply, Request, ResponseBody, SessionId};
use catchlight_editor_server::connection::Connection;
use catchlight_editor_server::launch::{DEFAULT_PORT, Served, hand_over, open_on, post};
use catchlight_editor_server::{Editor, HttpOptions, OnLaunch, bind_http};

/// Where the door listens and what records it.
#[derive(Debug, Clone)]
pub struct DoorOptions {
    /// The connection file; the per-user one unless a test names its own.
    pub connection: PathBuf,
    /// `None` tries the default port, then any free one.
    pub port: Option<u16>,
}

/// An open door. Dropping it removes the connection file; the listener
/// serves until the process ends.
#[derive(Debug)]
pub struct Door {
    url: String,
    connection: PathBuf,
    served: Served,
}

impl Door {
    /// Listens on loopback and records the door. `on_launch` hears later
    /// launches handing over to this Editor. The host has no root, so
    /// the record names none. A launch holds the
    /// [`LaunchLock`](catchlight_editor_server::launch::LaunchLock) across
    /// this so that no other editor starts meanwhile.
    pub fn open(
        host: Arc<Editor>,
        options: &DoorOptions,
        on_launch: Option<OnLaunch>,
    ) -> io::Result<Self> {
        // `GET /token`, which any local process can read, stays off: clients
        // read the token from the connection file.
        let http = || HttpOptions {
            serve_token: false,
            on_launch: on_launch.clone(),
            ..HttpOptions::default()
        };
        let loopback = |port| SocketAddr::from(([127, 0, 0, 1], port));
        let server = match options.port {
            Some(port) => bind_http(host, loopback(port), http())?,
            None => bind_http(host.clone(), loopback(DEFAULT_PORT), http())
                .or_else(|_| bind_http(host, loopback(0), http()))?,
        };
        let url = format!("http://{}", server.addr);
        let served = Served::write(&options.connection, &server, None)?;
        std::thread::Builder::new()
            .name("editor-door".into())
            .spawn(move || {
                if let Err(error) = server.serve() {
                    tracing::error!(%error, "the agents' door closed");
                }
            })?;
        Ok(Self {
            url,
            connection: options.connection.clone(),
            served,
        })
    }

    /// `http://127.0.0.1:<port>`.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    #[must_use]
    pub fn connection(&self) -> &Path {
        &self.connection
    }

    /// Removes the connection file on SIGINT, SIGTERM or SIGHUP and exits
    /// as a shell reports the signal.
    pub fn remove_on_termination(&self) -> io::Result<()> {
        self.served.remove_on_termination()
    }
}

/// A launch that found an editor already running hands over to it: opens
/// its model there, if it names one, and brings that editor forward.
/// Returns what to tell the person, or why it could not.
pub fn hand_over_to(running: &Connection, model: Option<&Path>) -> Result<String, String> {
    let session = match model {
        Some(model) => Some(open_there(running, model)?),
        None => None,
    };
    let handed = hand_over(running, session)
        .ok_or_else(|| format!("the editor at {} did not answer", running.url))?;
    // Only a native Editor, which has no page and no root, shows a window.
    let window = !handed.page && running.root.is_none();
    Ok(match (model, !window) {
        (Some(model), false) => {
            format!("opened {} in the running Editor's window", model.display())
        }
        (None, false) => "raised the running Editor's window".to_owned(),
        (Some(model), true) => format!(
            "opened {} in the editor already running at {}",
            model.display(),
            running.url
        ),
        (None, true) => format!("an editor is already running at {}", running.url),
    })
}

/// The running editor's session on `model`: the one already open, else a
/// new one.
fn open_there(running: &Connection, model: &Path) -> Result<SessionId, String> {
    let shown = model.display();
    let path = std::path::absolute(model)
        .and_then(|path| crate::host::storage_key(&path))
        .map_err(|e| format!("could not open {shown}: {e}"))?;
    if let Some(open) = open_on(running, &path) {
        return Ok(open);
    }
    let request = serde_json::to_string(&Request {
        id: 0,
        command: Command::SessionOpen { path },
    })
    .map_err(|e| e.to_string())?;
    let reply = post(running, "/request", &request)
        .and_then(|reply| serde_json::from_slice::<Reply>(&reply).ok())
        .ok_or_else(|| format!("the editor at {} did not answer", running.url))?;
    match reply {
        Reply::Ok {
            body: ResponseBody::Session { session, .. },
            ..
        } => Ok(session),
        Reply::Err { message, .. } => Err(format!("could not open {shown}: {message}")),
        other => Err(format!(
            "could not open {shown}: the editor answered {other:?}"
        )),
    }
}
