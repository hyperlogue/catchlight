//! Artwork from image files, read and added on a job (`importArtwork` in
//! `authoring.ts`).

use std::path::{Path, PathBuf};

use catchlight_editor_protocol::{
    AutoMesh, Command, ErrorCode, NodeId, NodeKindArg, Reply, ResponseBody, SessionId,
    TextureEncoding,
};
use catchlight_editor_server::{Attachments, Editor};

use super::editable;
use crate::jobs::JobId;
use crate::notices::NoticeLevel;
use crate::workbench::{Refusal, Workbench};

/// Said when a file is not artwork (`importArtwork`).
pub const ARTWORK_ONLY: &str =
    "Choose PNG, TGA or WebP artwork. Open a .clp project or a .clm model to load a complete one.";

/// The mesh an imported part starts with: a 2 × 2 grid over its art.
const IMPORT_GRID: u32 = 2;

/// How a file's bytes are encoded, by its extension; `None` for a file that
/// is not artwork.
#[must_use]
pub fn artwork_encoding(path: &Path) -> Option<TextureEncoding> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some(TextureEncoding::Png),
        "tga" => Some(TextureEncoding::Tga),
        "webp" => Some(TextureEncoding::Webp),
        _ => None,
    }
}

/// The part name a file gives: its name without the last extension.
fn part_name(path: &Path) -> String {
    path.file_stem()
        .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned())
}

/// Posts [`ARTWORK_ONLY`] and refuses when any of `files` is not artwork.
pub fn refuse_non_artwork(
    workbench: &mut Workbench,
    session: SessionId,
    files: &[PathBuf],
) -> Result<(), Refusal> {
    if files.iter().all(|file| artwork_encoding(file).is_some()) {
        return Ok(());
    }
    workbench.notify(NoticeLevel::Error, Some(session), ARTWORK_ONLY);
    Err(Refusal::new(ErrorCode::BadRequest, ARTWORK_ONLY))
}

/// The host's answer to one command a job sends; the request id only
/// correlates replies on a wire.
fn call(host: &Editor, command: Command, attachments: Attachments) -> Result<ResponseBody, String> {
    match host
        .handle_with(crate::host::by_person(0, command), attachments)
        .0
    {
        Reply::Ok { body, .. } => Ok(body),
        Reply::Err { message, .. } => Err(message),
        Reply::Event(_) => Err("the host answered with an event".to_owned()),
    }
}

/// Reads `file` and makes it `node`'s artwork, on a job thread.
pub fn add_texture(
    host: &Editor,
    session: SessionId,
    node: NodeId,
    file: &Path,
) -> Result<(), String> {
    let encoding = artwork_encoding(file).ok_or_else(|| ARTWORK_ONLY.to_owned())?;
    let bytes = std::fs::read(file).map_err(|error| format!("{}: {error}", file.display()))?;
    let mut attachments = Attachments::none();
    attachments.insert("texture", bytes);
    call(
        host,
        Command::TextureAdd {
            session,
            node,
            encoding,
            texture: None,
        },
        attachments,
    )
    .map(drop)
}

/// One file as a new part under `parent`; the part is deleted again when its
/// artwork or mesh fails.
fn import_one(
    host: &Editor,
    session: SessionId,
    parent: NodeId,
    file: &Path,
) -> Result<NodeId, String> {
    let created = call(
        host,
        Command::NodeAdd {
            session,
            parent,
            kind: NodeKindArg::Part,
            name: Some(part_name(file)),
            node: None,
        },
        Attachments::none(),
    )?;
    let ResponseBody::Node { node, .. } = created else {
        return Err("The image part could not be created.".to_owned());
    };
    let finished = add_texture(host, session, node.clone(), file).and_then(|()| {
        call(
            host,
            Command::MeshAuto {
                session,
                node: node.clone(),
                mode: AutoMesh::Grid {
                    threshold: None,
                    cols: Some(IMPORT_GRID),
                    rows: Some(IMPORT_GRID),
                    axes_x: None,
                    axes_y: None,
                    margin: None,
                },
            },
            Attachments::none(),
        )
    });
    match finished {
        Ok(_) => Ok(node),
        Err(message) => {
            if let Err(cleanup) = call(
                host,
                Command::NodeDelete {
                    session,
                    node: node.clone(),
                },
                Attachments::none(),
            ) {
                tracing::warn!(node = %node, cleanup, "a failed import left its part behind");
            }
            Err(message)
        }
    }
}

impl Workbench {
    /// Imports image files as parts under the root, in order, each with its
    /// art and a starting mesh, then selects the last. Reading and adding
    /// run on a job; a failure stops there and is posted as a notice, with
    /// earlier files kept.
    pub fn import_artwork(
        &mut self,
        session: SessionId,
        files: Vec<PathBuf>,
    ) -> Result<JobId, Refusal> {
        if !self.manual_mode() {
            let refusal = Refusal::new(ErrorCode::BadRequest, crate::room::MANUAL_ONLY);
            self.notify(NoticeLevel::Warning, Some(session), refusal.message.clone());
            return Err(refusal);
        }
        let replica = editable(self, session)?;
        let root = replica
            .model()
            .root()
            .cloned()
            .ok_or_else(|| Refusal::new(ErrorCode::Fragment, "the model has no root"))?;
        refuse_non_artwork(self, session, &files)?;
        let label = match files.as_slice() {
            [one] => format!("Importing {}", part_name(one)),
            _ => format!("Importing {} images", files.len()),
        };
        let names: Vec<String> = files
            .iter()
            .filter_map(|file| file.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        Ok(self.spawn_job(
            crate::JobKind::ImportArtwork,
            label,
            Some(session),
            move |host| {
                let mut last = None;
                for file in &files {
                    match import_one(host, session, root.clone(), file) {
                        Ok(node) => last = Some(node),
                        Err(message) => {
                            return Err(format!("Could not import {}: {message}", file.display()));
                        }
                    }
                }
                Ok(last)
            },
            move |workbench, imported: Result<Option<NodeId>, String>| match imported {
                Ok(Some(node)) => {
                    workbench.draft_import(session, &names);
                    // The tab may have closed meanwhile.
                    workbench.select(session, Some(node)).ok();
                }
                Ok(None) => {}
                Err(message) => {
                    workbench.notify(NoticeLevel::Error, Some(session), message);
                }
            },
        ))
    }
}
