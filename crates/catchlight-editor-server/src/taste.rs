//! The person's taste note: a few lines on what they like in a character,
//! such as "subtle hair, never noodle arms", which agents read at the start
//! of every character. It is the person's and no project's, so it lives in
//! their configuration folder beside the image models' settings.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::atomic;
use crate::editor::lock;

/// Short enough to read at the start of every character.
pub const MAX_TASTE_BYTES: usize = 4096;

/// One change at a time, so an add never loses another's line.
static CHANGING: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone)]
pub struct Taste {
    path: PathBuf,
}

fn too_long() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("a taste note is a few short lines, at most {MAX_TASTE_BYTES} bytes"),
    )
}

impl Taste {
    /// This user's, or `None` when the environment names no folder for it.
    #[must_use]
    pub fn for_user() -> Option<Self> {
        Some(Self::in_dir(crate::image_model::config_dir(|name| {
            std::env::var_os(name)
        })?))
    }

    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self {
            path: dir.into().join("taste.md"),
        }
    }

    /// Where the note is kept.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The note; empty when there is none.
    pub fn read(&self) -> io::Result<String> {
        match std::fs::read_to_string(&self.path) {
            Ok(note) => Ok(note.trim_end().to_owned()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            Err(error) => Err(io::Error::new(
                error.kind(),
                format!("{}: {error}", self.path.display()),
            )),
        }
    }

    /// Replaces the note; a blank one removes it.
    pub fn set(&self, note: &str) -> io::Result<String> {
        let _changing = lock(&CHANGING);
        self.write(note)
    }

    /// Adds `line` as the note's last line.
    pub fn add(&self, line: &str) -> io::Result<String> {
        let _changing = lock(&CHANGING);
        let line = line.trim();
        if line.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "give the line to add",
            ));
        }
        let mut note = self.read()?;
        if !note.is_empty() {
            note.push('\n');
        }
        note.push_str(line);
        self.write(&note)
    }

    fn write(&self, note: &str) -> io::Result<String> {
        let note = note.trim_end();
        if note.len() > MAX_TASTE_BYTES {
            return Err(too_long());
        }
        if note.trim().is_empty() {
            match std::fs::remove_file(&self.path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => return Ok(String::new()),
            }
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        atomic::write(&self.path, format!("{note}\n").as_bytes())?;
        Ok(note.to_owned())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl crate::Editor {
    pub(crate) fn taste_command(
        &self,
        command: &catchlight_editor_protocol::Command,
    ) -> Result<
        crate::session::Captured<catchlight_editor_protocol::ResponseBody>,
        crate::EditorError,
    > {
        use catchlight_editor_protocol::{Command, ResponseBody};
        let taste = self.taste.as_ref().ok_or_else(|| {
            crate::EditorError::BadRequest(
                "this editor keeps no taste note: it found no configuration folder for it".into(),
            )
        })?;
        let refused = |error: io::Error| match error.kind() {
            io::ErrorKind::InvalidInput => crate::EditorError::BadRequest(error.to_string()),
            _ => crate::EditorError::Io(error),
        };
        let note = match command {
            Command::TasteSet { note } => taste.set(note),
            Command::TasteAdd { line } => taste.add(line),
            _ => taste.read(),
        }
        .map_err(refused)?;
        Ok(crate::session::Captured::unscoped(ResponseBody::Taste {
            note,
        }))
    }
}
