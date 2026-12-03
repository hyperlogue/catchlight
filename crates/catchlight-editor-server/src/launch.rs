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

use crate::HttpServer;
use crate::connection::{Connection, ConnectionFile};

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

fn context(error: io::Error, what: String) -> io::Error {
    io::Error::new(error.kind(), format!("{what}: {error}"))
}

/// A port reused by anything else, or a newer editor with another token, fails.
#[must_use]
pub fn live(connection: &Connection) -> bool {
    post(connection, "/request", r#"{"id":0,"cmd":"session_list"}"#).is_some()
}

/// The body of a 200 to one authenticated POST, or `None`.
#[must_use]
pub fn post(connection: &Connection, path: &str, body: &str) -> Option<Vec<u8>> {
    let addr = connection
        .url
        .strip_prefix("http://")
        .and_then(|a| a.parse::<SocketAddr>().ok())
        .filter(|addr| addr.ip().is_loopback())?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        connection.token,
        body.len()
    );
    let mut response = Vec::new();
    stream.write_all(request.as_bytes()).ok()?;
    stream.read_to_end(&mut response).ok()?;
    let head = response.windows(4).position(|w| w == b"\r\n\r\n")?;
    response
        .starts_with(b"HTTP/1.1 200")
        .then(|| response.split_off(head + 4))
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
}
