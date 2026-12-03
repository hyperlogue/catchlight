//! The remembered session: the one later commands target without `--session`.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use catchlight_editor_protocol::{Command, EDITOR_DIR, Reply, Request, ResponseBody, SessionId};

use crate::transport;

fn current_path() -> PathBuf {
    current_path_from(&|name| std::env::var_os(name))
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

/// The remembered session, if the editor `transport` reached numbered it.
pub fn remembered(
    transport: &mut transport::Transport,
    endpoint: &transport::Endpoint,
) -> Result<Option<SessionId>> {
    let Some(current) = read_current()?.filter(|c| c.endpoint == endpoint.describe()) else {
        return Ok(None);
    };
    let instance = instance_of(transport)?;
    Ok((current.instance == instance).then_some(SessionId(current.session)))
}

fn instance_of(transport: &mut transport::Transport) -> Result<String> {
    let request = Request {
        id: 1,
        command: Command::SessionList,
    };
    match transport.call(request, serde_json::Map::new())? {
        Reply::Ok {
            body: ResponseBody::Sessions { instance, .. },
            ..
        } => Ok(instance),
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
