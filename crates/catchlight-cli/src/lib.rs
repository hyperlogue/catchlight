//! `catchlight-cli` — the command line over a `.clm` model file, and over
//! the `.clp` Project file a model is authored in.
//!
//! - This crate never depends on `catchlight-editor-protocol`,
//!   `catchlight-editor-server`, or their clients; an `xtask` test enforces it.
//! - File operations never decode an image; texture bytes move verbatim.
//! - Re-encoding an unchanged structure is byte-identical.
//! - Writes are atomic.
//! - It never authors a character: changes to a model go through the editor
//!   host.

pub mod clip;
pub mod diff;
pub mod expression;
pub mod extension;
pub mod file;
pub mod fragment;
pub mod humanoid;
pub mod migrate;
pub mod poses;
pub mod project;
pub mod render;
pub mod storage;

use std::path::PathBuf;

use catchlight_core::formats::clm::ClmError;
use catchlight_core::id::IdError;
use catchlight_core::{InstallError, LoadError, ModelError};

/// `diff` uses 1 for "the two files differ", so every error is 2.
pub const EXIT_ERROR: u8 = 2;
pub const EXIT_DIFFERS: u8 = 1;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("scene: {0}")]
    Scene(String),
    /// The per-element sizes are measured from the same encoding as the
    /// whole structure, so this is a bug.
    #[error("storage: element sizes exceed the structure")]
    StorageOverattributed,
    #[error(
        "poses budget {budget}: requested {requested}, maximum {limit}; reduce key positions or model complexity"
    )]
    PosesLimit {
        budget: &'static str,
        limit: u64,
        requested: u64,
    },
    /// A render spec, flag or request this program refuses; the message says why.
    #[error("render: {0}")]
    Render(String),
    #[error("render: {what}: {source}")]
    RenderSpec {
        what: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("render animation {name}: {source}")]
    RenderAnimation {
        name: String,
        #[source]
        source: Box<Self>,
    },
    #[error("render cancelled")]
    Cancelled,
    #[error("installing the Ctrl-C handler: {0}")]
    CancellationHandler(#[source] ctrlc::Error),
    #[error("evaluated geometry: {0}")]
    Geometry(#[from] catchlight_core::geometry::GeometryError),
    #[error("render request {request}: {source}")]
    RenderRequest {
        request: String,
        #[source]
        source: Box<Self>,
    },
    #[error("render budget {budget}: requested {requested}, maximum {limit}; {hint}")]
    RenderLimit {
        budget: &'static str,
        limit: u64,
        requested: u64,
        hint: &'static str,
    },
    #[error("{}: {source}", .path.display())]
    Project {
        path: PathBuf,
        #[source]
        source: catchlight_project::ProjectError,
    },
    #[error(
        "{}: {}; it holds {held}",
        .path.display(),
        .asked.as_ref().map_or_else(
            || "say which model with --model".to_string(),
            |asked| format!("not exactly one model is {asked:?}"),
        )
    )]
    ProjectModel {
        path: PathBuf,
        asked: Option<String>,
        held: String,
    },
    #[error("{}: {source}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{} could not be started: {source}", .program.to_string_lossy())]
    Spawn {
        program: std::ffi::OsString,
        #[source]
        source: std::io::Error,
    },
    #[error("waiting for {}: {source}", .program.to_string_lossy())]
    Wait {
        program: std::ffi::OsString,
        #[source]
        source: std::io::Error,
    },
    #[error("JSON encoding: {0}")]
    Json(#[from] serde_json::Error),
    #[error("writing output: {0}")]
    Stdout(#[source] std::io::Error),
    #[error("{} is the input model; write the output somewhere else", .path.display())]
    OutputIsInput { path: PathBuf },
    #[error(
        "{} is a Git LFS pointer, not the file it names; fetch it with `git lfs pull`",
        .path.display()
    )]
    GitLfsPointer { path: PathBuf },
    #[error("{} is not a .clm file: {source}", .path.display())]
    Decode {
        path: PathBuf,
        #[source]
        source: ClmError,
    },
    #[error("{} could not be encoded: {source}", .path.display())]
    Encode {
        path: PathBuf,
        #[source]
        source: ModelError,
    },
    #[error("{} is a complete model that does not load: {source}", .path.display())]
    NotAModel {
        path: PathBuf,
        #[source]
        source: LoadError,
    },
    #[error("{} is an addon fragment that does not load: {source}", .path.display())]
    NotAFragment {
        path: PathBuf,
        #[source]
        source: LoadError,
    },
    #[error("{} has no nodes at all, so it is neither a model nor an addon", .path.display())]
    Empty { path: PathBuf },
    #[error("{value:?} is not a valid id: {source}")]
    BadId {
        value: String,
        #[source]
        source: IdError,
    },
    #[error("{} carries no {kind} with the id {id:?}", .path.display())]
    NoSuchId {
        path: PathBuf,
        kind: &'static str,
        id: String,
    },
    #[error(
        "node {node:?} has no parent, so cutting it out yields a complete model rather than an \
         addon; extract its children instead"
    )]
    ExtractingARoot { node: String },
    #[error("{0}")]
    Install(#[from] InstallError),
    #[error(
        "{} is not a .clm; convert it first with `catchlight-importer --help`",
        .path.display()
    )]
    NotAClm { path: PathBuf },
    #[error("{stage}: {message}")]
    Gpu {
        stage: &'static str,
        message: String,
    },
    #[error("PNG encoding: {0}")]
    Png(#[source] image::ImageError),
    #[error("{} could not be encoded as cbor: {source}", .path.display())]
    Cbor {
        path: PathBuf,
        #[source]
        source: ciborium::ser::Error<std::io::Error>,
    },
    #[error(
        "extension {key:?} is a byte value; say where to write it with --out rather than printing \
         bytes to a terminal"
    )]
    BytesNeedAFile { key: String },
    #[error(transparent)]
    Register(#[from] catchlight_core::extension::RegisterError),
    #[error("extension {key:?} cannot be read by this build: {why}")]
    Unread {
        key: String,
        why: catchlight_core::extension::Unread,
    },
    #[error("extension {key:?} cannot be read: {source}")]
    Extension {
        key: String,
        #[source]
        source: catchlight_core::extension::ExtensionError,
    },
    #[error(
        "{} holds a plain value under {key:?} where this build expects the extension's \
         maintained data, so it cannot be edited here",
        .path.display()
    )]
    NotMaintained { path: PathBuf, key: String },
    /// Every in-memory edit names an already-checked node, so this is a bug.
    #[error("editing the model in memory failed: {0}")]
    Model(#[from] ModelError),
}

/// Pretty JSON and a newline, the shape every JSON-printing command emits.
pub fn print_json(
    out: &mut dyn std::io::Write,
    value: &impl serde::Serialize,
) -> Result<(), Error> {
    let text = serde_json::to_string_pretty(value)?;
    writeln!(out, "{text}").map_err(Error::Stdout)
}

impl Error {
    fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    /// wgpu errors are `Box<dyn Error>`, neither `Send` nor a thiserror `source`.
    fn gpu(stage: &'static str, source: impl std::fmt::Display) -> Self {
        Self::Gpu {
            stage,
            message: source.to_string(),
        }
    }
}
