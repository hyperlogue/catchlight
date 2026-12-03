//! The editor host the native Editor runs, and the files it may reach.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use catchlight_editor_server::{
    Editor, GrantedStorage, ImageModel, KeptStore, SidecarKeptStore, UserKeptStore, user_kept_dir,
};

/// A direct host call on the UI thread taking longer than this is logged, so
/// we learn whether calling the host there hurts.
const SLOW_CALL: Duration = Duration::from_millis(4);

/// Lets the host's storage reach a folder the person handed the Editor.
pub trait Grants: Send + Sync + std::fmt::Debug {
    /// Serves `dir` and everything under it from now on.
    fn grant(&self, dir: &Path) -> io::Result<PathBuf>;
}

impl Grants for GrantedStorage {
    fn grant(&self, dir: &Path) -> io::Result<PathBuf> {
        Self::grant(self, dir)
    }
}

/// The host as `catchlight-editor serve` builds its own, except that files
/// are reached only under `root`, if one is given, and under the folders
/// granted as the person hands the Editor files. Reviews and versions are
/// kept in the per-user store, or beside each model when the platform names
/// no per-user directory.
pub fn native_host(root: Option<&Path>) -> io::Result<(Arc<Editor>, Arc<GrantedStorage>)> {
    native_host_keeping(root, None)
}

/// [`native_host`], keeping reviews and versions in `kept` instead, when
/// given: a check keeps nothing of the person's.
pub fn native_host_keeping(
    root: Option<&Path>,
    kept: Option<Arc<dyn KeptStore>>,
) -> io::Result<(Arc<Editor>, Arc<GrantedStorage>)> {
    let storage = Arc::new(match root {
        Some(root) => GrantedStorage::new(root)?,
        None => GrantedStorage::unrooted(),
    });
    // Every key the workbench makes is absolute; this resolves only the
    // relative keys an agent may send.
    let base = storage
        .root()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let kept: Arc<dyn KeptStore> = match (kept, user_kept_dir()) {
        (Some(kept), _) => kept,
        (None, Some(dir)) => Arc::new(UserKeptStore::new(base, dir)),
        (None, None) => {
            tracing::warn!(
                "no per-user data directory; keeping reviews and versions beside each model"
            );
            Arc::new(SidecarKeptStore::new(base))
        }
    };
    let editor = Editor::with_storage(storage.clone())
        .with_kept_store(kept)
        .with_image_model(ImageModel::for_user());
    Ok((Arc::new(editor), storage))
}

/// Grants the folder of a file the person handed over and returns the
/// file's storage key: its absolute path.
pub fn grant_file(grants: &dyn Grants, path: &Path) -> io::Result<String> {
    let path = std::path::absolute(path)?;
    let dir = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} names no file", path.display()),
        )
    })?;
    grants.grant(dir)?;
    storage_key(&path)
}

/// The host's key for an absolute path.
pub fn storage_key(path: &Path) -> io::Result<String> {
    let key = path.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a UTF-8 path", path.display()),
        )
    })?;
    // Storage keys are `/`-separated: the host takes a title from the last
    // segment. Windows accepts `/` in an absolute path that is not verbatim.
    #[cfg(windows)]
    let key = key.replace('\\', "/");
    #[cfg(not(windows))]
    let key = key.to_owned();
    Ok(key)
}

/// Runs a direct host call, logging it if it was slow.
pub fn timed<R>(what: &str, call: impl FnOnce() -> R) -> R {
    let started = Instant::now();
    let result = call();
    let took = started.elapsed();
    if took > SLOW_CALL {
        tracing::warn!(
            command = what,
            millis = took.as_secs_f64() * 1000.0,
            "a direct host call on the UI thread was slow"
        );
    }
    result
}
