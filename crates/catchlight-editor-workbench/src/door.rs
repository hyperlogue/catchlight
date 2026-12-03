//! The door local agents drive the native Editor through: the HTTP door
//! `catchlight-editor serve` opens, with no web page, recorded in the same
//! connection file so `catchlight-editor <command>` and the Python client
//! find it unchanged.

use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use catchlight_editor_server::launch::{DEFAULT_PORT, Served};
use catchlight_editor_server::{Editor, HttpOptions, bind_http};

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
    /// Listens on loopback and records the door. The host has no root, so
    /// the record names none. A launch holds the
    /// [`LaunchLock`](catchlight_editor_server::launch::LaunchLock) across
    /// this so that no other editor starts meanwhile.
    pub fn open(host: Arc<Editor>, options: &DoorOptions) -> io::Result<Self> {
        // `GET /token`, which any local process can read, stays off: clients
        // read the token from the connection file.
        let http = || HttpOptions {
            serve_token: false,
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
