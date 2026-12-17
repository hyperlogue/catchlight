//! `clip`: the clips of the official `catchlight.animations` extension, read
//! and written as the JSON `clip list` prints. No image is decoded.

use std::path::Path;

use catchlight_core::Model;
use catchlight_core::extension::Extension;
use catchlight_core::formats::clm::ClmFile;
use catchlight_extension_animations::authoring::{self, AuthoringError};
use catchlight_extension_animations::{Animations, Clip};

use crate::humanoid::{Edited, WarningLine, warning_lines};
use crate::{Error, extension, file};

/// Prints as `{"clips": [...], "warnings": [...]}`.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Listing {
    pub clips: Vec<Clip>,
    pub warnings: Vec<WarningLine>,
}

/// Prints as `{"clip": ..., "replaced": ...}`.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Set {
    pub clip: Clip,
    /// The clip of the same name this one replaced.
    pub replaced: Option<Clip>,
}

pub fn list(path: &Path) -> Result<Listing, Error> {
    let clm = file::read(path)?;
    let animations: Animations = extension::for_edit(&clm, path)?;
    let (model, _) = file::load(&clm, path)?;
    Ok(Listing {
        clips: animations.clips().collect(),
        warnings: warnings(&model),
    })
}

/// Adds the clip `json` describes, as one member of what `list` prints, or
/// replaces the clip of the same name in place.
pub fn set(path: &Path, json: &str) -> Result<Edited<Set>, Error> {
    let clip = parse(json)?;
    let mut clm = file::read(path)?;
    let (mut model, _) = file::load(&clm, path)?;
    let replaced = authoring::set(&mut model, clip.clone()).map_err(|e| refused(e, path, json))?;
    let warnings = save(&mut clm, path, &model)?;
    Ok(Edited {
        result: Set { clip, replaced },
        warnings,
    })
}

/// [`set`] with the clip read from the file `from`.
pub fn set_from(path: &Path, from: &Path) -> Result<Edited<Set>, Error> {
    let json = std::fs::read_to_string(from).map_err(|e| Error::io(from, e))?;
    set(path, &json)
}

/// Removing the last clip drops the extension.
pub fn remove(path: &Path, name: &str) -> Result<Edited<Clip>, Error> {
    let mut clm = file::read(path)?;
    let (mut model, _) = file::load(&clm, path)?;
    let removed = authoring::remove(&mut model, name).map_err(|e| refused(e, path, name))?;
    let warnings = save(&mut clm, path, &model)?;
    Ok(Edited {
        result: removed,
        warnings,
    })
}

/// `given` is the clip's JSON, or the name of the clip to remove.
fn refused(e: AuthoringError, path: &Path, given: &str) -> Error {
    match e {
        AuthoringError::Unplayable(expected) => bad_clip(expected, given),
        AuthoringError::NoParam(param) => Error::NoSuchId {
            path: path.to_path_buf(),
            kind: "param",
            id: param.to_string(),
        },
        AuthoringError::NoClip(name) => Error::NoSuchClip {
            path: path.to_path_buf(),
            name,
        },
        AuthoringError::Unreadable(e) => extension::unreadable::<Animations>(e, path),
    }
}

fn bad_clip(expected: String, json: &str) -> Error {
    Error::BadValue {
        field: "the clip".into(),
        expected,
        value: excerpt(json),
    }
}

fn parse(json: &str) -> Result<Clip, Error> {
    let clip: Clip = serde_json::from_str(json).map_err(|e| {
        bad_clip(
            format!("one clip as JSON, as `clip list` prints it ({e})"),
            json,
        )
    })?;
    authoring::check(&clip).map_err(|e| match e {
        AuthoringError::Unplayable(expected) => bad_clip(expected, json),
        other => bad_clip(other.to_string(), json),
    })?;
    Ok(clip)
}

/// A clip runs to thousands of characters; an error quotes its start.
fn excerpt(json: &str) -> String {
    const SHOWN: usize = 60;
    match json.char_indices().nth(SHOWN) {
        Some((end, _)) => format!("{}…", &json[..end]),
        None => json.to_string(),
    }
}

fn save(clm: &mut ClmFile, path: &Path, model: &Model) -> Result<Vec<WarningLine>, Error> {
    extension::store::<Animations>(clm, model)?;
    let bytes = file::encode(clm, path)?;
    file::write(path, &bytes)?;
    Ok(warnings(model))
}

fn warnings(model: &Model) -> Vec<WarningLine> {
    warning_lines(extension::model_warnings(model, Animations::KEY))
}
