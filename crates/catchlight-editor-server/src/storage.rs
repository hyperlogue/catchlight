//! Where a session's bytes live.
//!
//! A wire `path` is an opaque storage key, not a filesystem path. Keys are
//! `/`-separated by convention; nothing parses them further. A write must be
//! atomic: a reader sees the previous bytes or the new ones, never a truncated
//! file.

use std::io;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{PoisonError, RwLock};

pub trait Storage: Send + Sync + std::fmt::Debug {
    fn read(&self, key: &str) -> io::Result<Vec<u8>>;

    /// Must be atomic (see the module docs).
    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()>;

    /// The file a key names, for what must be a file of its own rather
    /// than bytes read and written whole: a `.clp` Project. A store that
    /// is not files has none.
    #[cfg(not(target_arch = "wasm32"))]
    fn path(&self, key: &str) -> io::Result<PathBuf> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("this store keeps no files; {key:?} cannot be a project file"),
        ))
    }
}

#[must_use]
pub fn parent_key(key: &str) -> &str {
    match key.rsplit_once('/') {
        Some((parent, _)) => parent,
        None => "",
    }
}

/// An empty base yields `name` unchanged, so a flat store stays flat.
#[must_use]
pub fn join_key(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_string()
    } else {
        format!("{}/{}", base.trim_end_matches('/'), name)
    }
}

/// For a session title only; nothing addresses anything by it.
#[must_use]
pub fn key_stem(key: &str) -> String {
    let last = key.rsplit('/').next().unwrap_or(key);
    let stem = last.rsplit_once('.').map_or(last, |(stem, _)| stem);
    if stem.is_empty() {
        "untitled".to_string()
    } else {
        stem.to_string()
    }
}

/// The default on wasm, so a caller that forgot
/// [`with_storage`](crate::Editor::with_storage) gets a named error.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoStorage;

impl Storage for NoStorage {
    fn read(&self, key: &str) -> io::Result<Vec<u8>> {
        Err(unconfigured(key))
    }

    fn write(&self, key: &str, _bytes: &[u8]) -> io::Result<()> {
        Err(unconfigured(key))
    }
}

fn unconfigured(key: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("no storage backend configured; cannot reach {key:?}"),
    )
}

/// Files under one root directory, and nothing outside it.
///
/// A key is a path relative to the root, or an absolute one inside it. The
/// root is resolved once at construction, so a later working-directory
/// change does not move a session's file.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub struct FileStorage {
    /// Canonical, so a resolved key is compared against it component-wise.
    root: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileStorage {
    pub fn new(root: impl AsRef<Path>) -> io::Result<Self> {
        let root = root.as_ref();
        let resolved = std::fs::canonicalize(root)
            .map_err(|e| io::Error::new(e.kind(), format!("the root {}: {e}", root.display())))?;
        Ok(Self { root: resolved })
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where `key` really is, symlinks followed; a file not written yet is
    /// resolved through its directory. A key that lands outside the root is
    /// refused with [`io::ErrorKind::PermissionDenied`].
    pub fn resolve(&self, key: &str) -> io::Result<PathBuf> {
        // `Path::join` returns an absolute argument unchanged.
        let resolved = locate(&self.root.join(key))?;
        // An unresolved root is empty, and every path starts with the empty path.
        if !self.root.as_os_str().is_empty() && resolved.starts_with(&self.root) {
            Ok(resolved)
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{key} is outside the editor's root {}", self.root.display()),
            ))
        }
    }
}

/// Where `path` really is, symlinks followed; a file not written yet is
/// resolved through its directory.
#[cfg(not(target_arch = "wasm32"))]
fn locate(path: &Path) -> io::Result<PathBuf> {
    match std::fs::canonicalize(path) {
        Ok(resolved) => Ok(resolved),
        Err(e) if e.kind() == io::ErrorKind::NotFound => match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => Ok(std::fs::canonicalize(parent)?.join(name)),
            _ => Err(e),
        },
        Err(e) => Err(e),
    }
}

/// The working directory; one that cannot be resolved roots nothing, so
/// every key is refused.
#[cfg(not(target_arch = "wasm32"))]
impl Default for FileStorage {
    fn default() -> Self {
        std::env::current_dir()
            .and_then(Self::new)
            .unwrap_or_else(|_| Self {
                root: PathBuf::new(),
            })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Storage for FileStorage {
    fn read(&self, key: &str) -> io::Result<Vec<u8>> {
        std::fs::read(self.resolve(key)?)
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        crate::atomic::write(&self.resolve(key)?, bytes)
    }

    fn path(&self, key: &str) -> io::Result<PathBuf> {
        self.resolve(key)
    }
}

/// Files under an optional root and under directories granted while the
/// editor runs, as when a person picks a file through a system dialog, and
/// nothing else.
///
/// Relative keys resolve against the root, and are refused without one. A
/// key is served when it resolves, symlinks followed, inside the root or a
/// granted directory. Shared behind an `Arc`, it is granted to through one
/// handle while the editor reads and writes through another.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default)]
pub struct GrantedStorage {
    /// Canonical, as every granted directory is.
    root: Option<PathBuf>,
    /// Only ever grows. Held for reading only while a key is checked
    /// against it, never across a read or write of a file.
    granted: RwLock<Vec<PathBuf>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl GrantedStorage {
    pub fn new(root: impl AsRef<Path>) -> io::Result<Self> {
        let root = FileStorage::new(root)?.root;
        Ok(Self {
            root: Some(root),
            granted: RwLock::default(),
        })
    }

    /// Serves nothing until a directory is granted, and no relative key ever.
    #[must_use]
    pub fn unrooted() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// Serves `dir` and everything under it from now on. The directory is
    /// resolved now, so a symlink later pointed elsewhere grants nothing
    /// more. Returns it as resolved.
    pub fn grant(&self, dir: impl AsRef<Path>) -> io::Result<PathBuf> {
        let dir = dir.as_ref();
        let resolved = std::fs::canonicalize(dir)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", dir.display())))?;
        if !resolved.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                format!("{} is not a directory", dir.display()),
            ));
        }
        let mut granted = self.granted.write().unwrap_or_else(PoisonError::into_inner);
        if !granted.contains(&resolved) {
            granted.push(resolved.clone());
        }
        Ok(resolved)
    }

    /// Resolved, in the order they were granted.
    #[must_use]
    pub fn granted(&self) -> Vec<PathBuf> {
        self.granted
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Where `key` really is, symlinks followed. A key that lands outside
    /// the root and every granted directory is refused with
    /// [`io::ErrorKind::PermissionDenied`].
    pub fn resolve(&self, key: &str) -> io::Result<PathBuf> {
        let path = Path::new(key);
        let joined = match &self.root {
            Some(root) => root.join(path),
            None if path.is_absolute() => path.to_path_buf(),
            None => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("{key} is relative, and the editor has no root to resolve it against"),
                ));
            }
        };
        let resolved = locate(&joined)?;
        let served = self.root.iter().any(|root| resolved.starts_with(root))
            || self
                .granted
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .any(|dir| resolved.starts_with(dir));
        if served {
            Ok(resolved)
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                match &self.root {
                    Some(root) => format!(
                        "{key} is outside the editor's root {} and every folder granted to it",
                        root.display()
                    ),
                    None => format!(
                        "{key} is outside every folder granted to the editor; to open it, \
                         drop it on the Editor's window or choose File > Open"
                    ),
                },
            ))
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Storage for GrantedStorage {
    fn read(&self, key: &str) -> io::Result<Vec<u8>> {
        std::fs::read(self.resolve(key)?)
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        crate::atomic::write(&self.resolve(key)?, bytes)
    }

    fn path(&self, key: &str) -> io::Result<PathBuf> {
        self.resolve(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_and_join_round_trip() {
        assert_eq!(parent_key("models/akari.clm"), "models");
        assert_eq!(parent_key("akari.clm"), "");
        assert_eq!(join_key("models", "tex0.png"), "models/tex0.png");
        assert_eq!(join_key("", "tex0.png"), "tex0.png");
        assert_eq!(join_key("models/", "tex0.png"), "models/tex0.png");
    }

    #[test]
    fn stem_drops_one_extension_and_every_segment() {
        assert_eq!(key_stem("models/akari.clm"), "akari");
        assert_eq!(key_stem("akari.clm"), "akari");
        assert_eq!(key_stem("akari"), "akari");
        assert_eq!(key_stem("a/b/c.tar.gz"), "c.tar");
        assert_eq!(key_stem(""), "untitled");
        assert_eq!(key_stem(".clm"), "untitled");
    }

    #[test]
    fn no_storage_names_the_key_it_could_not_reach() {
        let err = NoStorage.read("models/akari.clm").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Unsupported);
        assert!(err.to_string().contains("models/akari.clm"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn file_storage_write_is_visible_to_read() {
        let dir = scratch_dir("visible");
        let store = FileStorage::new(&dir).unwrap();
        let key = dir.join("m.clm").display().to_string();
        store.write(&key, b"hello").unwrap();
        assert_eq!(store.read(&key).unwrap(), b"hello");
        store.write(&key, b"world!").unwrap();
        assert_eq!(store.read(&key).unwrap(), b"world!");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_key_reaches_what_is_under_the_root_and_nothing_else() {
        let root = scratch_dir("root");
        let elsewhere = scratch_dir("elsewhere");
        std::fs::create_dir(root.join("sub")).unwrap();
        let store = FileStorage::new(&root).unwrap();

        store.write("m.clm", b"under the root").unwrap();
        assert_eq!(store.read("sub/../m.clm").unwrap(), b"under the root");
        let absolute = root.join("sub/m.clm").display().to_string();
        store.write(&absolute, b"absolute, inside").unwrap();
        assert_eq!(store.read("sub/m.clm").unwrap(), b"absolute, inside");

        std::fs::write(elsewhere.join("m.clm"), b"outside").unwrap();
        let outside = elsewhere.join("m.clm").display().to_string();
        let escape = format!(
            "../{}/m.clm",
            elsewhere.file_name().unwrap().to_string_lossy()
        );
        for key in [outside.as_str(), escape.as_str(), "..", "sub/../../x.clm"] {
            let read = store.read(key).unwrap_err();
            assert_eq!(
                read.kind(),
                io::ErrorKind::PermissionDenied,
                "{key}: {read}"
            );
            assert!(
                read.to_string().contains("outside the editor's root"),
                "{read}"
            );
            let written = store.write(key, b"escaped").unwrap_err();
            assert_eq!(written.kind(), io::ErrorKind::PermissionDenied, "{key}");
        }
        assert_eq!(std::fs::read(elsewhere.join("m.clm")).unwrap(), b"outside");

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&elsewhere, root.join("link")).unwrap();
            let followed = store.write("link/new.clm", b"escaped").unwrap_err();
            assert_eq!(followed.kind(), io::ErrorKind::PermissionDenied);
            assert!(!elsewhere.join("new.clm").exists());
            assert!(store.read("link/m.clm").is_err());
        }

        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&elsewhere).ok();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_unresolved_root_reaches_nothing() {
        let store = FileStorage {
            root: PathBuf::new(),
        };
        let here = std::env::temp_dir().display().to_string();
        let refused = store.resolve(&here).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_granted_folder_is_served_beside_the_root_and_nothing_else() {
        let root = scratch_dir("granting-root");
        let picked = scratch_dir("granting-picked");
        let elsewhere = scratch_dir("granting-elsewhere");
        std::fs::write(elsewhere.join("m.clm"), b"outside").unwrap();
        let store = GrantedStorage::new(&root).unwrap();
        assert_eq!(
            store.root(),
            Some(std::fs::canonicalize(&root).unwrap().as_path())
        );
        let inside = picked.join("m.clm").display().to_string();
        let refused = store.write(&inside, b"before the grant").unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        assert!(
            refused.to_string().contains("every folder granted"),
            "{refused}"
        );

        let granted = store.grant(&picked).unwrap();
        assert_eq!(store.granted(), std::slice::from_ref(&granted));
        store.grant(picked.join(".")).unwrap();
        assert_eq!(store.granted(), [granted], "a folder is granted once");
        store.write(&inside, b"picked").unwrap();
        assert_eq!(store.read(&inside).unwrap(), b"picked");
        store.write("m.clm", b"under the root").unwrap();
        assert_eq!(store.read("m.clm").unwrap(), b"under the root");

        let escape = format!(
            "{}/../{}/m.clm",
            picked.display(),
            elsewhere.file_name().unwrap().to_string_lossy()
        );
        let outside = elsewhere.join("m.clm").display().to_string();
        for key in [outside.as_str(), escape.as_str()] {
            let read = store.read(key).unwrap_err();
            assert_eq!(read.kind(), io::ErrorKind::PermissionDenied, "{key}");
            let written = store.write(key, b"escaped").unwrap_err();
            assert_eq!(written.kind(), io::ErrorKind::PermissionDenied, "{key}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&elsewhere, picked.join("link")).unwrap();
            let followed = store
                .read(&picked.join("link/m.clm").display().to_string())
                .unwrap_err();
            assert_eq!(followed.kind(), io::ErrorKind::PermissionDenied);
        }
        assert_eq!(std::fs::read(elsewhere.join("m.clm")).unwrap(), b"outside");

        let file = store.grant(elsewhere.join("m.clm")).unwrap_err();
        assert_eq!(file.kind(), io::ErrorKind::NotADirectory);
        assert!(store.grant(elsewhere.join("missing")).is_err());

        for dir in [root, picked, elsewhere] {
            std::fs::remove_dir_all(dir).ok();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn without_a_root_only_granted_folders_are_served_and_no_relative_key() {
        let picked = scratch_dir("unrooted");
        let store = GrantedStorage::unrooted();
        assert_eq!(store.root(), None);
        let inside = picked.join("m.clm").display().to_string();
        assert_eq!(
            store.write(&inside, b"x").unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        store.grant(&picked).unwrap();
        store.write(&inside, b"picked").unwrap();
        assert_eq!(store.read(&inside).unwrap(), b"picked");
        let relative = store.read("m.clm").unwrap_err();
        assert_eq!(relative.kind(), io::ErrorKind::PermissionDenied);
        assert!(relative.to_string().contains("no root"), "{relative}");
        std::fs::remove_dir_all(&picked).ok();
    }

    /// The UI thread grants while door threads read and write.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_grant_from_one_thread_serves_every_other() {
        let picked = scratch_dir("shared-grant");
        let store = std::sync::Arc::new(GrantedStorage::unrooted());
        let editor_side: std::sync::Arc<dyn Storage> = store.clone();
        let key = picked.join("m.clm").display().to_string();
        let door = std::thread::spawn(move || {
            while editor_side.write(&key, b"door").is_err() {
                std::thread::yield_now();
            }
            editor_side.read(&key).unwrap()
        });
        let ui = std::thread::spawn(move || store.grant(&picked).unwrap());
        let granted = ui.join().unwrap();
        assert_eq!(door.join().unwrap(), b"door");
        std::fs::remove_dir_all(granted).ok();
    }

    #[test]
    fn a_root_that_does_not_exist_is_refused_by_name() {
        let missing = scratch_dir("missing").join("not-here");
        let err = FileStorage::new(&missing).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(err.to_string().contains("not-here"), "{err}");
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn scratch_dir(what: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nth = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("cl-storage-{}-{what}-{nth}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).ok();
        dir
    }
}
