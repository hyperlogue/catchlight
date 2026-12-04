//! `clip`: the clips of the official `catchlight.animations` extension, read
//! and written as the JSON `clip list` prints. No image is decoded.

use std::path::Path;

use catchlight_core::Model;
use catchlight_core::extension::{Extension, ExtensionError};
use catchlight_core::formats::clm::ClmFile;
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
    for lane in &clip.lanes {
        if let Some(param) = lane.param()
            && !model.param_ids().contains(param)
        {
            return Err(Error::NoSuchId {
                path: path.to_path_buf(),
                kind: "param",
                id: param.to_string(),
            });
        }
    }
    let replaced = model
        .extension_or_default::<Animations>()
        .map_err(|e| extension::unreadable::<Animations>(e, path))?
        .insert(clip.clone());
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
    let no_clip = || Error::NoSuchClip {
        path: path.to_path_buf(),
        name: name.to_string(),
    };
    let mut clm = file::read(path)?;
    let (mut model, _) = file::load(&clm, path)?;
    let animations = match model.extension_mut::<Animations>() {
        Ok(animations) => animations,
        Err(ExtensionError::Missing) => return Err(no_clip()),
        Err(e) => return Err(extension::unreadable::<Animations>(e, path)),
    };
    let removed = animations.remove(name).ok_or_else(no_clip)?;
    if animations.is_empty() {
        model.remove_extension::<Animations>();
    }
    let warnings = save(&mut clm, path, &model)?;
    Ok(Edited {
        result: removed,
        warnings,
    })
}

fn parse(json: &str) -> Result<Clip, Error> {
    let bad = |expected: String| Error::BadValue {
        field: "the clip".into(),
        expected,
        value: excerpt(json),
    };
    let clip: Clip = serde_json::from_str(json)
        .map_err(|e| bad(format!("one clip as JSON, as `clip list` prints it ({e})")))?;
    if clip.name.is_empty() {
        return Err(bad("a non-empty name".into()));
    }
    if !(clip.timestep.is_finite() && clip.timestep > 0.0) {
        return Err(bad("a timestep, in seconds per frame, above zero".into()));
    }
    if clip.length == 0 {
        return Err(bad("a length of at least one frame".into()));
    }
    for lane in &clip.lanes {
        if lane.keyframes().is_empty() {
            return Err(bad(format!("a keyframe on the lane of {}", lane.target)));
        }
        if lane.keyframes().iter().any(|k| !k.value.is_finite()) {
            return Err(bad(format!("finite values on the lane of {}", lane.target)));
        }
    }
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
