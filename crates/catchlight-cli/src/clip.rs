//! `clip`: the clips of the official `catchlight.animations` extension, as
//! the JSON `clip list` prints. No image is decoded.

use std::path::Path;

use catchlight_core::Model;
use catchlight_core::extension::Extension;
use catchlight_extension_animations::{Animations, Clip};

use crate::humanoid::{WarningLine, warning_lines};
use crate::{Error, extension, file};

/// Prints as `{"clips": [...], "warnings": [...]}`.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Listing {
    pub clips: Vec<Clip>,
    pub warnings: Vec<WarningLine>,
}

pub fn list(path: &Path) -> Result<Listing, Error> {
    let clm = file::read(path)?;
    let animations: Animations = extension::for_read(&clm, path)?;
    let (model, _) = file::load(&clm, path)?;
    Ok(Listing {
        clips: animations.clips().collect(),
        warnings: warnings(&model),
    })
}

fn warnings(model: &Model) -> Vec<WarningLine> {
    warning_lines(extension::model_warnings(model, Animations::KEY))
}
