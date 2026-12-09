//! Reading the files of a See-through export the person chose or dropped.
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
    /// The PSD's stem or the export's folder: the new model's name.
    pub title: String,
    /// Each attachment's name and bytes: `psd`, or `info` and
    /// `texture:<layer>`, then `drawing` and `head`.
    pub artwork: Vec<(String, Arc<[u8]>)>,
}

impl Layers {
    /// The number of layer images.
    #[must_use]
    pub fn images(&self) -> usize {
        self.artwork
            .iter()
            .filter(|(name, _)| name.starts_with("texture:"))
            .count()
    }

    #[must_use]
    pub fn has(&self, attachment: &str) -> bool {
        self.artwork.iter().any(|(name, _)| name == attachment)
    }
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

/// Reads the See-through export among `paths`: files, or folders holding
/// one. Runs on a job.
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
    let found = catchlight_auto_rig::see_through::attachments(&names).map_err(|e| e.to_string())?;
    let mut layers = Layers {
        title: "see-through".to_owned(),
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
            _ => {
                if attachment == "psd" {
                    let file = name.rsplit('/').next().unwrap_or(name);
                    strip_suffix_ignore_case(file, ".psd").clone_into(&mut layers.title);
                } else if attachment == "info" {
                    let mut folders: Vec<&str> = name.split('/').collect();
                    folders.pop();
                    if let Some(folder) = folders.into_iter().rfind(|f| *f != "optimized") {
                        folder.clone_into(&mut layers.title);
                    }
                }
                layers.artwork.push((attachment, bytes));
            }
        }
    }
    Ok(Found { layers, beside })
}

fn strip_suffix_ignore_case<'a>(text: &'a str, suffix: &str) -> &'a str {
    let at = text.len().saturating_sub(suffix.len());
    match text.get(at..) {
        Some(end) if end.eq_ignore_ascii_case(suffix) => &text[..at],
        _ => text,
    }
}

/// Keeps only the last path segment and maps characters outside the
/// storage key charset to `_`, as the web's `fileKey` does.
#[must_use]
pub fn file_key(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let safe: String = last
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = safe.trim_start_matches(['.', '-']);
    if safe.is_empty() {
        "untitled.clm".to_owned()
    } else {
        safe.to_owned()
    }
}
