//! The person's design preferences: a few lines on what they like in a
//! character, such as "subtle hair, never noodle arms", which agents read
//! at the start of every character. They are the person's and no
//! project's, so they live in their configuration folder beside the image
//! models' settings.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::atomic;
use crate::editor::lock;

/// Short enough to read at the start of every character.
pub const MAX_PREFERENCES_BYTES: usize = 4096;

const FILE: &str = "design-preferences.md";
/// What the file was called before it was renamed; moved once on first use.
const OLD_FILE: &str = "taste.md";

/// One change at a time, so an add never loses another's line.
static CHANGING: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone)]
pub struct DesignPreferences {
    path: PathBuf,
}

fn too_long() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("design preferences are a few short lines, at most {MAX_PREFERENCES_BYTES} bytes"),
    )
}

/// The number of lines `text` holds.
#[must_use]
pub fn lines(text: &str) -> u32 {
    u32::try_from(text.lines().filter(|line| !line.trim().is_empty()).count()).unwrap_or(u32::MAX)
}

impl DesignPreferences {
    /// This user's, or `None` when the environment names no folder for them.
    #[must_use]
    pub fn for_user() -> Option<Self> {
        Some(Self::in_dir(crate::image_model::config_dir(|name| {
            std::env::var_os(name)
        })?))
    }

    /// The preferences kept in `dir`, moving a file kept under the old name.
    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        let path = dir.join(FILE);
        let old = dir.join(OLD_FILE);
        if !path.exists()
            && old.is_file()
            && let Err(error) = std::fs::rename(&old, &path)
        {
            tracing::warn!(%error, from = %old.display(), "could not move the design preferences");
        }
        Self { path }
    }

    /// Where they are kept.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Their text; empty when there are none.
    pub fn read(&self) -> io::Result<String> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => Ok(text.trim_end().to_owned()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            Err(error) => Err(io::Error::new(
                error.kind(),
                format!("{}: {error}", self.path.display()),
            )),
        }
    }

    /// Replaces them; a blank text removes them.
    pub fn set(&self, text: &str) -> io::Result<String> {
        let _changing = lock(&CHANGING);
        self.write(text)
    }

    /// Adds `line` as their last line.
    pub fn add(&self, line: &str) -> io::Result<String> {
        let _changing = lock(&CHANGING);
        let line = line.trim();
        if line.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "give the line to add",
            ));
        }
        let mut text = self.read()?;
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(line);
        self.write(&text)
    }

    fn write(&self, text: &str) -> io::Result<String> {
        let text = text.trim_end();
        if text.len() > MAX_PREFERENCES_BYTES {
            return Err(too_long());
        }
        if text.trim().is_empty() {
            match std::fs::remove_file(&self.path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => return Ok(String::new()),
            }
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        atomic::write(&self.path, format!("{text}\n").as_bytes())?;
        Ok(text.to_owned())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl crate::Editor {
    pub(crate) fn preferences_command(
        &self,
        command: &catchlight_editor_protocol::Command,
    ) -> Result<
        crate::session::Captured<catchlight_editor_protocol::ResponseBody>,
        crate::EditorError,
    > {
        use catchlight_editor_protocol::{Command, ResponseBody};
        let preferences = self.preferences.as_ref().ok_or_else(|| {
            crate::EditorError::BadRequest(
                "this editor keeps no design preferences: it found no configuration folder for them"
                    .into(),
            )
        })?;
        let refused = |error: io::Error| match error.kind() {
            io::ErrorKind::InvalidInput => crate::EditorError::BadRequest(error.to_string()),
            _ => crate::EditorError::Io(error),
        };
        let body = match command {
            Command::PreferencesSet { text } => ResponseBody::PreferencesSaved {
                lines: lines(&preferences.set(text).map_err(refused)?),
            },
            Command::PreferencesAdd { line } => ResponseBody::PreferencesSaved {
                lines: lines(&preferences.add(line).map_err(refused)?),
            },
            _ => ResponseBody::Preferences {
                text: preferences.read().map_err(refused)?,
            },
        };
        Ok(crate::session::Captured::unscoped(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_kept_under_the_old_name_is_moved_once() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(OLD_FILE), "subtle hair\n").unwrap();
        let preferences = DesignPreferences::in_dir(dir.path());
        assert_eq!(preferences.read().unwrap(), "subtle hair");
        assert!(!dir.path().join(OLD_FILE).exists());
        std::fs::write(dir.path().join(OLD_FILE), "stale\n").unwrap();
        let again = DesignPreferences::in_dir(dir.path());
        assert_eq!(again.read().unwrap(), "subtle hair");
    }

    #[test]
    fn lines_count_only_lines_with_words() {
        assert_eq!(lines(""), 0);
        assert_eq!(lines("subtle hair\n\nnever noodle arms"), 2);
    }
}
