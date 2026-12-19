//! The remembered session: the one later commands target without `--session`.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use catchlight_editor_protocol::{
    Command, EDITOR_DIR, Reply, Request, ResponseBody, SessionId, SessionInfo,
};

use crate::transport;

fn current_path() -> PathBuf {
    current_path_from(&|name| std::env::var_os(name))
}

/// Where the remembered session is kept; what else the CLI keeps between
/// commands lies beside it.
pub fn state_path() -> PathBuf {
    current_path()
}

/// `CATCHLIGHT_STATE_DIR`, which keeps a test's or an agent's editor off the
/// person's own state, keeps this with it; else the per-user cache.
fn current_path_from(var: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> PathBuf {
    if let Some(state) = var("CATCHLIGHT_STATE_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
    {
        return state.join(EDITOR_DIR).join("current");
    }
    let base = var("XDG_CACHE_HOME")
        .or_else(|| var("LOCALAPPDATA").filter(|_| cfg!(windows)))
        .map(PathBuf::from)
        .or_else(|| var("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join(EDITOR_DIR).join("current")
}

/// The remembered session and the editor that numbered it. Every editor
/// numbers its sessions from 1, so the id alone could name another editor's.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Current {
    /// [`transport::Endpoint::describe`]: never the token.
    endpoint: String,
    instance: String,
    session: u64,
}

/// A file this cannot read as a [`Current`] selects nothing.
fn read_current() -> Result<Option<Current>> {
    let path = current_path();
    match std::fs::read(&path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

pub fn write_current(
    transport: &mut transport::Transport,
    endpoint: &transport::Endpoint,
    session: SessionId,
) -> Result<()> {
    let current = Current {
        endpoint: endpoint.describe(),
        instance: instance_of(transport)?,
        session: session.0,
    };
    let path = current_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    std::fs::write(&path, serde_json::to_vec(&current)?)
        .with_context(|| format!("writing {}", path.display()))
}

/// The remembered session, if the editor `transport` reached numbered it;
/// `Err` says it has been closed since, and what is open instead.
pub fn remembered(
    transport: &mut transport::Transport,
    endpoint: &transport::Endpoint,
) -> Result<std::result::Result<Option<SessionId>, String>> {
    let Some(current) = read_current()?.filter(|c| c.endpoint == endpoint.describe()) else {
        return Ok(Ok(None));
    };
    let (instance, sessions) = listing(transport)?;
    if current.instance != instance {
        return Ok(Ok(None));
    }
    let session = SessionId(current.session);
    if sessions.iter().any(|s| s.session == session) {
        return Ok(Ok(Some(session)));
    }
    Ok(Err(closed(session, &sessions)))
}

/// The one session open, not counting versions opened to look at; `None`
/// with none or several.
pub fn only_open(transport: &mut transport::Transport) -> Result<Option<SessionId>> {
    Ok(the_only(&listing(transport)?.1))
}

fn the_only(sessions: &[SessionInfo]) -> Option<SessionId> {
    let mut editable = sessions.iter().filter(|s| s.viewing.is_none());
    match (editable.next(), editable.next()) {
        (Some(only), None) => Some(only.session),
        _ => None,
    }
}

fn closed(session: SessionId, open: &[SessionInfo]) -> String {
    let gone = format!(
        "session {}, the one `session use` remembered, is closed",
        session.0
    );
    if open.is_empty() {
        return format!("{gone}, and no session is open; open one with `session open <path>`");
    }
    let open: Vec<String> = open
        .iter()
        .map(|s| match &s.file {
            Some(file) => format!("{} ({file})", s.session.0),
            None => format!("{} ({})", s.session.0, s.title),
        })
        .collect();
    format!(
        "{gone}; open now: {}. Pick one with `session use <id>` or `--session <id>`",
        open.join(", ")
    )
}

fn instance_of(transport: &mut transport::Transport) -> Result<String> {
    Ok(listing(transport)?.0)
}

fn listing(transport: &mut transport::Transport) -> Result<(String, Vec<SessionInfo>)> {
    let request = Request::new(1, Command::SessionList);
    match transport.call(request, serde_json::Map::new())? {
        Reply::Ok {
            body: ResponseBody::Sessions { instance, sessions },
            ..
        } => Ok((instance, sessions)),
        other => bail!("session_list answered {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;

    use super::*;

    fn path_with(vars: &[(&str, &str)]) -> PathBuf {
        current_path_from(&|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        })
    }

    #[test]
    fn a_state_directory_keeps_the_remembered_session_off_the_users_cache() {
        let state = if cfg!(windows) { r"C:\state" } else { "/state" };
        assert_eq!(
            path_with(&[("XDG_CACHE_HOME", "/c"), ("CATCHLIGHT_STATE_DIR", state)]),
            Path::new(state).join(EDITOR_DIR).join("current")
        );
        assert_eq!(
            path_with(&[
                ("XDG_CACHE_HOME", "/c"),
                ("CATCHLIGHT_STATE_DIR", "relative")
            ]),
            Path::new("/c").join(EDITOR_DIR).join("current")
        );
    }
}
