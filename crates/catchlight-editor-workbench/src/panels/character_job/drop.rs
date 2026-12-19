//! Where files dropped on the Editor go: a model file opens, a drawing or
//! See-through's layers start a character on the character jobs panel,
//! and anything else is artwork for the active model.
//!
//! Which files open a model and which are layers follows the web's
//! `opensModel` and `opensLayers`, in `packages/editor-core/src/editor.ts`.

use std::path::{Path, PathBuf};

use catchlight_editor_protocol::ErrorCode;

use crate::jobs::JobId;
use crate::notices::NoticeLevel;
use crate::panels::structure::artwork_encoding;
use crate::workbench::{Refusal, Workbench};

pub const NO_MODEL_FOR_ARTWORK: &str = "Create a model first, then drop your artwork here.";
pub const NOT_OPENED: &str = "Catchlight opens a .clp project, a .clm model, a drawing (PNG, JPG \
                              or WebP), a See-through PSD or a folder of layers with info.json or \
                              layers.json.";

/// The image formats a drawing may be in.
pub const DRAWING_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

pub fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension))
}

/// The model among these files, if any; the rest is artwork to import.
#[must_use]
pub fn opens_model(paths: &[PathBuf]) -> Option<&Path> {
    paths
        .iter()
        .find(|p| has_extension(p, "clp") || has_extension(p, "clm"))
        .map(PathBuf::as_path)
}

/// Whether these look like a See-through export rather than loose artwork.
/// A folder counts: reading it says whether it holds an export.
#[must_use]
pub fn opens_layers(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| {
        has_extension(p, "psd")
            || p.file_name()
                .is_some_and(|name| name == "info.json" || name == "layers.json")
            || p.is_dir()
    })
}

/// The drawing among these files: one image alone, no export beside it.
#[must_use]
pub fn opens_drawing(paths: &[PathBuf]) -> Option<&Path> {
    match paths {
        [path]
            if !opens_layers(paths)
                && DRAWING_EXTENSIONS.iter().any(|e| has_extension(path, e)) =>
        {
            Some(path)
        }
        _ => None,
    }
}

/// What a drop came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dropped {
    /// A model file opens, on this job when one started now.
    Model(Option<JobId>),
    /// The character jobs panel opens to start a character from the
    /// layers, asking first where its project goes.
    Layers,
    /// With no model open, the panel opens to start a character from the
    /// drawing, asking first where its project goes.
    Drawing,
    /// Artwork for the active model, which the artwork import takes.
    Artwork(Vec<PathBuf>),
    /// The open character jobs panel took them for its selected file.
    Panel,
    /// The brief took them as a new character's art: it is open, or they
    /// start one outside manual mode.
    Brief,
}

impl Workbench {
    /// Routes files dropped on the window or named at launch: while the
    /// brief or the character jobs panel is open, all of them go to it;
    /// else a model file opens, layers and, with no model open, one drawing
    /// start a character on the brief, or on the character jobs panel in
    /// manual mode, and anything else is handed back
    /// as artwork for the active model, or refused with a notice when no
    /// model is open. A mesh draft with unapplied changes
    /// asks before a model opens.
    pub fn drop_files(&mut self, paths: Vec<PathBuf>) -> Result<Dropped, Refusal> {
        if self.brief().is_open() {
            self.drop_on_brief(paths);
            return Ok(Dropped::Brief);
        }
        if self.job_panel().is_open() || self.job_panel().is_recent_open() {
            self.drop_on_job_panel(paths);
            return Ok(Dropped::Panel);
        }
        if let Some(model) = opens_model(&paths) {
            return self.open_file(model).map(Dropped::Model);
        }
        let starts =
            opens_layers(&paths) || (self.active().is_none() && opens_drawing(&paths).is_some());
        if starts && !self.manual_mode() {
            self.open_new_brief_with(paths)?;
            return Ok(Dropped::Brief);
        }
        if opens_layers(&paths) {
            self.open_character_jobs_with(paths)?;
            return Ok(Dropped::Layers);
        }
        if self.active().is_none() {
            if opens_drawing(&paths).is_some() {
                self.open_character_jobs_with(paths)?;
                return Ok(Dropped::Drawing);
            }
            if paths.iter().all(|path| artwork_encoding(path).is_some()) {
                self.notify(NoticeLevel::Error, None, NO_MODEL_FOR_ARTWORK);
                return Err(Refusal::new(ErrorCode::NoSession, NO_MODEL_FOR_ARTWORK));
            }
            self.notify(NoticeLevel::Error, None, NOT_OPENED);
            return Err(Refusal::new(ErrorCode::BadRequest, NOT_OPENED));
        }
        Ok(Dropped::Artwork(paths))
    }
}
