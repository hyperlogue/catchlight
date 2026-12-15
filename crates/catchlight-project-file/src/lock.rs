//! One writer per `.clp`: whoever opens it to write holds `<name>.clp-lock`
//! beside it for as long. The operating system lets go of the lock when
//! its process ends, however it ends, so nothing is ever left locked.
//!
//! Not on the `.clp` itself: a Windows lock keeps every other handle out,
//! SQLite's own among them.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// Held until dropped.
#[derive(Debug)]
pub struct WriterLock {
    /// Closing it is what lets go.
    _file: File,
    /// Windows removes the file itself.
    #[cfg(unix)]
    path: PathBuf,
}

pub enum Taken {
    Held(WriterLock),
    /// By this holder, in its own words; empty when it cannot be read.
    Elsewhere(String),
}

fn beside(clp: &Path) -> PathBuf {
    let mut name = clp.as_os_str().to_owned();
    name.push("-lock");
    PathBuf::from(name)
}

#[cfg(unix)]
pub fn take(clp: &Path) -> io::Result<Taken> {
    use std::fs::TryLockError;
    use std::io::Write as _;
    use std::os::unix::fs::MetadataExt as _;

    let path = beside(clp);
    // A holder letting go removes the file before it unlocks, so a file
    // opened just before that is locked here as a file nobody can find.
    // Seeing that, start again; it cannot happen many times in a row.
    for _ in 0..16 {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                let holder = std::fs::read_to_string(&path).unwrap_or_default();
                return Ok(Taken::Elsewhere(holder.trim().to_string()));
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }
        let mine = file.metadata()?;
        let found = std::fs::metadata(&path)
            .is_ok_and(|at| at.dev() == mine.dev() && at.ino() == mine.ino());
        if !found {
            continue;
        }
        file.set_len(0)?;
        writeln!(file, "{}", holder())?;
        return Ok(Taken::Held(WriterLock { _file: file, path }));
    }
    Err(io::Error::other(format!(
        "{} keeps changing hands",
        path.display()
    )))
}

#[cfg(unix)]
impl Drop for WriterLock {
    fn drop(&mut self) {
        // Before the lock goes with `file`: see `take`.
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Windows opens the file for itself alone and has it deleted when the
/// handle closes, which a process ending does too.
#[cfg(windows)]
pub fn take(clp: &Path) -> io::Result<Taken> {
    use std::os::windows::fs::OpenOptionsExt as _;

    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;

    let path = beside(clp);
    let opened = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(&path);
    match opened {
        Ok(file) => Ok(Taken::Held(WriterLock { _file: file })),
        // Access is denied to a file whose holder is just letting go.
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(ERROR_SHARING_VIOLATION | ERROR_ACCESS_DENIED)
            ) =>
        {
            Ok(Taken::Elsewhere(String::new()))
        }
        Err(e) => Err(e),
    }
}

#[cfg(unix)]
fn holder() -> String {
    let program = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "a program".to_string());
    format!("{program}, process {}", std::process::id())
}
