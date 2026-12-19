//! Reading the files of a See-through export or a layer folder the person
//! chose or dropped.
//!
//! Which file is which attachment is `catchlight-auto-rig`'s to say; this
//! names each file as a browser's folder picker does, by its path from the
//! chosen folder's parent, and reads only the files that are used.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use catchlight_editor_protocol::ExpressionArtKind;

/// What the layers and the pictures found beside them hold, in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layers {
    /// Each attachment's name and bytes: `psd`, or `info` or `layers` and
    /// `texture:<layer>`, then `drawing` and `head`.
    pub artwork: Vec<(String, Arc<[u8]>)>,
}

/// What reading found: the layers, and the expression pictures and head
/// graph beside them.
#[derive(Debug)]
pub struct Found {
    pub layers: Layers,
    /// Each picture, its bytes and its file's name.
    pub beside: Vec<(ExpressionArtKind, Arc<[u8]>, String)>,
}

/// Every file under `dir`, named from its parent with `/`.
fn walk(dir: &Path, name: &str, out: &mut Vec<(String, PathBuf)>) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let Some(file) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let named = format!("{name}/{file}");
        if entry.file_type()?.is_dir() {
            walk(&entry.path(), &named, out)?;
        } else {
            out.push((named, entry.path()));
        }
    }
    Ok(())
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// Reads the See-through export or `layers.json` layer folder among
/// `paths`, sorted as the host sorts a folder it is given. Runs on a job.
pub fn read(paths: &[PathBuf]) -> Result<Found, String> {
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            walk(path, &file_name(path), &mut files).map_err(|e| e.to_string())?;
        } else {
            files.push((file_name(path), path.clone()));
        }
    }
    let names: Vec<String> = files.iter().map(|(name, _)| name.clone()).collect();
    let found =
        catchlight_editor_server::split::folder_attachments(&names).map_err(|e| e.to_string())?;
    let mut layers = Layers {
        artwork: Vec::new(),
    };
    let mut beside = Vec::new();
    for (attachment, index) in found {
        let (name, path) = &files[index];
        let bytes: Arc<[u8]> = std::fs::read(path)
            .map_err(|e| format!("{name}: {e}"))?
            .into();
        let file = || name.rsplit('/').next().unwrap_or(name).to_owned();
        match attachment.as_str() {
            "mouth_sheet" => beside.push((ExpressionArtKind::MouthSheet, bytes, file())),
            "closed_eyes" => beside.push((ExpressionArtKind::ClosedEyes, bytes, file())),
            "head_graph" => beside.push((ExpressionArtKind::HeadGraph, bytes, file())),
            _ => layers.artwork.push((attachment, bytes)),
        }
    }
    Ok(Found { layers, beside })
}
