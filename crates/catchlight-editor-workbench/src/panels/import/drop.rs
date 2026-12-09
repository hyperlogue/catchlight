//! Where files dropped on the Editor go: a model file opens, a See-through
//! export imports, and anything else is artwork for the active model, or,
//! with no model open, one image alone is a drawing to import.
//!
//! The rules are the web's `opensModel` and `opensLayers`, in
//! `packages/editor-core/src/editor.ts`, and its drop handler.

use std::path::{Path, PathBuf};

use crate::jobs::JobId;
use crate::notices::NoticeLevel;
use crate::workbench::{Refusal, Workbench};

pub const NO_MODEL_FOR_ARTWORK: &str = "Create a model first, then drop your artwork here.";

/// The image formats a drawing to split may be in.
pub const DRAWING_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension))
}

/// The model among these files, if any; the rest is artwork to import.
#[must_use]
pub fn opens_model(paths: &[PathBuf]) -> Option<&Path> {
    paths
        .iter()
        .find(|p| has_extension(p, "clm"))
        .map(PathBuf::as_path)
}

/// Whether these look like a See-through export rather than loose artwork.
/// A folder counts: the browser could not be handed one, and reading it
/// says whether it holds an export.
#[must_use]
pub fn opens_layers(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| {
        has_extension(p, "psd")
            || p.file_name().is_some_and(|name| name == "info.json")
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
    /// The import dialog opens on the export, reading it.
    Layers,
    /// With no model open, the import dialog opens on the drawing.
    Drawing,
    /// Artwork for the active model, which the artwork import takes.
    Artwork(Vec<PathBuf>),
}

impl Workbench {
    /// Routes files dropped on the Editor. A mesh draft with unapplied
    /// changes asks before a model opens or layers import; artwork is
    /// handed back for the artwork import to guard and run.
    pub fn drop_files(&mut self, paths: Vec<PathBuf>) -> Result<Dropped, Refusal> {
        if let Some(model) = opens_model(&paths) {
            return self.open_file(model).map(Dropped::Model);
        }
        if opens_layers(&paths) {
            self.import_step(super::Step::Open(Some(super::Route::Layers), paths))?;
            return Ok(Dropped::Layers);
        }
        if self.active().is_none() {
            if opens_drawing(&paths).is_some() {
                self.import_step(super::Step::Open(Some(super::Route::Drawing), paths))?;
                return Ok(Dropped::Drawing);
            }
            self.notify(NoticeLevel::Error, None, NO_MODEL_FOR_ARTWORK);
            return Err(Refusal::new(
                catchlight_editor_protocol::ErrorCode::NoSession,
                NO_MODEL_FOR_ARTWORK,
            ));
        }
        Ok(Dropped::Artwork(paths))
    }
}
