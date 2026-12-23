//! What the window remembers between runs: `window.json` in the user's state
//! directory, beside the recent projects. A file that is missing or cannot
//! be read starts from the defaults.

use std::io;
use std::path::{Path, PathBuf};

const FILE: &str = "window.json";
const FORMAT: u64 = 1;

/// The window's remembered state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Remembered {
    /// Manual mode was on when the window last changed it.
    pub manual_mode: bool,
    /// A desktop notification tells of a round or a question that lands
    /// while the window is in the background.
    pub notify_rounds: bool,
    /// The review room's left panel's width, in logical pixels, once the
    /// person dragged it.
    pub left_panel: Option<u32>,
    /// The review room's right panel's width, in logical pixels, once the
    /// person dragged it.
    pub right_panel: Option<u32>,
    /// The Brief at the head of the right panel was unfolded; it starts
    /// folded.
    pub brief_open: bool,
    /// Export model stores textures as WebP.
    pub compress_exports: bool,
}

impl Default for Remembered {
    fn default() -> Self {
        Self {
            manual_mode: false,
            notify_rounds: true,
            left_panel: None,
            right_panel: None,
            brief_open: false,
            compress_exports: true,
        }
    }
}

/// Where the window's state is kept.
#[derive(Debug, Clone)]
pub struct WindowMemory {
    dir: PathBuf,
}

impl WindowMemory {
    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// This user's, in the state directory `CATCHLIGHT_STATE_DIR` names
    /// when it is set; `None` when the environment names none.
    #[must_use]
    pub fn for_user() -> Option<Self> {
        catchlight_editor_server::user_state_dir(|name| std::env::var_os(name)).map(Self::in_dir)
    }

    fn path(&self) -> PathBuf {
        self.dir.join(FILE)
    }

    #[must_use]
    pub fn read(&self) -> Remembered {
        let Ok(bytes) = std::fs::read(self.path()) else {
            return Remembered::default();
        };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            tracing::warn!("the window's remembered state cannot be read; it starts again");
            return Remembered::default();
        };
        if value.get("format").and_then(serde_json::Value::as_u64) != Some(FORMAT) {
            return Remembered::default();
        }
        let flag = |key: &str, default: bool| {
            value
                .get(key)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(default)
        };
        let width = |key: &str| {
            value
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .and_then(|width| u32::try_from(width).ok())
        };
        Remembered {
            manual_mode: flag("manual_mode", false),
            notify_rounds: flag("notify_rounds", true),
            left_panel: width("left_panel"),
            right_panel: width("right_panel"),
            brief_open: flag("brief_open", false),
            compress_exports: flag("compress_exports", true),
        }
    }

    pub fn write(&self, remembered: Remembered) -> io::Result<()> {
        let value = serde_json::json!({
            "format": FORMAT,
            "manual_mode": remembered.manual_mode,
            "notify_rounds": remembered.notify_rounds,
            "left_panel": remembered.left_panel,
            "right_panel": remembered.right_panel,
            "brief_open": remembered.brief_open,
            "compress_exports": remembered.compress_exports,
        });
        let bytes = serde_json::to_vec_pretty(&value).map_err(io::Error::other)?;
        keep(&self.dir, FILE, &bytes)
    }
}

/// Keeps `bytes` as `file` in `dir`, making `dir` first.
pub fn keep(dir: &Path, file: &str, bytes: &[u8]) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    replace(&dir.join(file), bytes)
}

/// Writes beside the file and renames over it, so a write cut short never
/// leaves half a file.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&temp, bytes)?;
    std::fs::rename(&temp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}
