//! Writes the editor protocol out as TypeScript and Python, copies the
//! authoring skill into the editor CLI and translates the renderer's shaders
//! for WebGL2.
//!
//! Generated files are committed and byte-compared by tests in each emitter,
//! so a stale file fails `cargo test`. `cargo xtask generate` with no target
//! writes everything.
//!
//! `u64` renders as a plain number rather than `bigint`: the wire is JSON, and
//! session ids and revisions will not reach 2^53.
//!
//! `Request` is not generated: `#[serde(flatten)]` would restate the whole
//! `Command` union; the transport builds the envelope.
//!
//! The two `ts-rs` warnings about `#[serde(transparent)]` and
//! `deserialize_with` while building with `ts` are expected and harmless.

pub mod python;
pub mod shaders;
pub mod skill;
pub mod source;
pub mod typescript;

use std::collections::BTreeSet;

use anyhow::{Result, bail};
use catchlight_editor_protocol as proto;
use ts_rs::{Config, Dependency, TS};

use source::Source;

pub fn run(args: &[String]) -> Result<()> {
    let target = match args {
        [] => None,
        [one] => Some(one.as_str()),
        [_, other, ..] => bail!("unexpected argument: {other}"),
    };
    match target {
        Some("skill") => return skill::write(),
        Some("shaders") => return shaders::write(),
        _ => {}
    }
    let protocol = Protocol::load()?;
    match target {
        None => {
            typescript::write(&protocol)?;
            python::write(&protocol)?;
            skill::write()?;
            shaders::write()?;
        }
        Some("typescript") => typescript::write(&protocol)?,
        Some("python") => python::write(&protocol)?,
        Some(other) => {
            bail!("unknown generate target: {other} (want typescript, python, skill or shaders)")
        }
    }
    Ok(())
}

fn config() -> Config {
    Config::new().with_large_int("number")
}

/// What both emitters write from: the `ts-rs` declarations, the parsed Rust
/// source, and the `cmd` tag of each command, already held against the
/// protocol's command tables.
pub struct Protocol {
    pub decls: Vec<Decl>,
    pub source: Source,
    pub tags: Vec<String>,
}

impl Protocol {
    pub fn load() -> Result<Self> {
        let decls = declarations(&config());
        check_closed(&decls)?;
        let root = crate::workspace_root()?;
        let foreign: Vec<_> = FOREIGN_SOURCES.iter().map(|path| root.join(path)).collect();
        let source = Source::read(&root.join(PROTOCOL_ROOT), &foreign)?;
        let tags = source.command_tags()?;
        check_classified(&tags)?;
        check_aliased(&tags)?;
        Ok(Self {
            decls,
            source,
            tags,
        })
    }
}

pub struct Decl {
    pub ident: String,
    pub docs: Option<String>,
    pub body: String,
    deps: Vec<Dependency>,
}

macro_rules! decls {
    ($cfg:expr, $($t:ty),* $(,)?) => {
        vec![$(Decl {
            ident: <$t as TS>::ident($cfg),
            docs: <$t as TS>::docs(),
            body: <$t as TS>::decl($cfg),
            deps: <$t as TS>::dependencies($cfg),
        }),*]
    };
}

/// The protocol crate's root; its `mod` declarations are followed from here.
const PROTOCOL_ROOT: &str = "crates/catchlight-editor-protocol/src/lib.rs";

/// Files outside the protocol crate that declare wire types it re-exports.
const FOREIGN_SOURCES: &[&str] = &["crates/catchlight-core/src/motion_response.rs"];

pub fn declarations(cfg: &Config) -> Vec<Decl> {
    decls![
        cfg,
        proto::SessionId,
        proto::NodeId,
        proto::ParamId,
        proto::TexId,
        proto::SlotId,
        proto::Command,
        proto::NodeKindArg,
        proto::NodeKind,
        proto::MaskMode,
        proto::Interpolate,
        proto::BlendMode,
        proto::TextureEncoding,
        proto::TextureAlpha,
        proto::ScalarTarget,
        proto::BindingTarget,
        proto::NodePatch,
        proto::AutoMesh,
        proto::Rename,
        proto::EditOp,
        proto::EditHistoryEntry,
        proto::EditStamp,
        proto::IndexRange,
        proto::BindingCellValue,
        proto::BindingCellWrite,
        proto::BindingCellRead,
        proto::BindingIdentity,
        proto::VertexWeight,
        proto::GeometryField,
        proto::GeometryNode,
        proto::ModelTextureHeader,
        proto::SessionSource,
        proto::ExportTextures,
        proto::RigOptions,
        proto::ExpressionArtKind,
        proto::ModelFormat,
        proto::SessionOrigin,
        proto::LimitInfo,
        proto::BindingParams,
        proto::ParamPose,
        proto::ImportTexture,
        proto::SlotAddr,
        proto::SlotPair,
        proto::Presence,
        proto::ThreadId,
        proto::ReviewTarget,
        proto::ReviewAuthor,
        proto::ReviewDelivery,
        proto::ThreadStatus,
        proto::ReviewComment,
        proto::ReviewImage,
        proto::Kept,
        proto::VersionInfo,
        proto::VersionViewing,
        proto::ModelAt,
        proto::ModelItemKind,
        proto::ModelChangeKind,
        proto::ModelChange,
        proto::FieldChange,
        proto::CheckLevel,
        proto::CheckSource,
        proto::CheckProblemKind,
        proto::CheckProblem,
        proto::CheckedRun,
        proto::RestReference,
        proto::RestCheck,
        proto::RestRegion,
        proto::SeamsCheck,
        proto::MotionCheck,
        proto::CheckRun,
        proto::TaskProgress,
        proto::StageProgress,
        proto::CheckSheetCell,
        proto::ReadOnly,
        proto::ReviewThread,
        proto::ReviewAgent,
        proto::ReviewIdentity,
        proto::ReviewHeld,
        proto::Review,
        proto::Camera,
        proto::ReviewPlace,
        proto::ClipMoment,
        proto::ReviewSpot,
        proto::ReviewNudge,
        proto::NudgedNode,
        proto::ReviewClip,
        proto::ReviewClipInfo,
        proto::ClipReplay,
        proto::ClipRecipe,
        proto::StandardClip,
        proto::BriefArt,
        proto::BriefInfo,
        proto::ExpressionCue,
        proto::MadeClip,
        proto::ClipMark,
        proto::SkippedClip,
        proto::CameraKey,
        proto::ReviewSound,
        proto::ClipFrames,
        proto::ClipRenderInfo,
        proto::SheetCell,
        proto::NudgeRenderInfo,
        proto::ExtensionKey,
        proto::ExtensionSet,
        proto::ExtensionRef,
        proto::ExtensionValueInfo,
        proto::ExtensionInfo,
        proto::ExtensionWarningInfo,
        proto::ExpressionGroup,
        proto::ExpressionSetting,
        proto::ExpressionInfo,
        proto::ControlMappingInfo,
        proto::StandardControlInfo,
        proto::TravelUnit,
        proto::ZoneInfo,
        proto::LandmarkInfo,
        proto::LandmarkSlotInfo,
        proto::ClipInfo,
        proto::LaneInfo,
        proto::LaneTargetInfo,
        proto::ClipData,
        proto::ClipLane,
        proto::ClipKeyframe,
        proto::LaneInterpolation,
        proto::PreviewOptions,
        proto::Beside,
        proto::PreviewTile,
        proto::PreviewPose,
        proto::PoseInput,
        proto::PoseInputKind,
        proto::LiveInput,
        proto::PreviewBackground,
        proto::Reply,
        proto::ErrorCode,
        proto::ResponseBody,
        proto::Event,
        proto::SessionInfo,
        proto::StatusInfo,
        proto::TreeNode,
        proto::NodeInfo,
        proto::MeshInfo,
        proto::MaskInfo,
        proto::ResponseSource,
        proto::ResponseInput,
        proto::MotionResponse,
        proto::TexInfo,
        proto::ParamInfo,
        proto::BindingInfo,
        proto::SlotInfo,
        proto::WeldInfo,
        proto::PreviewInfo,
        proto::PreviewPanel,
        proto::PreviewDiffers,
        proto::RepaintedLayer,
        proto::LeftUnder,
        proto::ApiKeySource,
        proto::ImageService,
        proto::JobUnit,
        proto::JobTuningValue,
        proto::JobServiceChoice,
        proto::JobPromptChoice,
        proto::JobSettings,
        proto::CharacterJobInfo,
        proto::JobFileState,
        proto::JobFileInfo,
        proto::JobFileVersionInfo,
        proto::JobOrigin,
        proto::JobLayerSetInfo,
        proto::JobUnitState,
        proto::JobUnitInfo,
        proto::JobPlannedUnit,
        proto::JobPlanInfo,
        proto::JobRunUnitInfo,
        proto::JobRunInfo,
        proto::JobTuningInfo,
        proto::JobRigInfo,
        proto::JobProviderInfo,
        proto::JobSpentInfo,
        proto::JobResponseInfo,
        proto::HandEditKind,
        proto::HandEdit,
        proto::JobSettingBy,
    ]
}

pub fn check_closed(decls: &[Decl]) -> Result<()> {
    let listed: BTreeSet<&str> = decls.iter().map(|d| d.ident.as_str()).collect();
    let missing: BTreeSet<&str> = decls
        .iter()
        .flat_map(|d| &d.deps)
        .map(|dep| dep.ts_name.as_str())
        .filter(|name| !listed.contains(name))
        .collect();
    if !missing.is_empty() {
        bail!(
            "the protocol names {} that `declarations` in crates/xtask/src/generate/mod.rs \
             does not list: {}.\n\
             Add them there — a type left out is a type no generated module can see.",
            if missing.len() == 1 {
                "a type"
            } else {
                "types"
            },
            missing.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    Ok(())
}

/// Holds the tags read from the source against the compiled `COMMAND_KINDS`,
/// which `commands!` builds from the same variants: a difference means
/// [`Source`] misread the enum.
pub fn check_classified(tags: &[String]) -> Result<()> {
    let compiled: Vec<&str> = proto::COMMAND_KINDS.iter().map(|(tag, _)| *tag).collect();
    if compiled != tags {
        bail!(
            "the `Command` tags read from the protocol source ({}) differ from the \
             compiled COMMAND_KINDS ({}); teach crates/xtask/src/generate/source.rs \
             to read the enum as `commands!` declares it",
            tags.join(", "),
            compiled.join(", ")
        );
    }
    Ok(())
}

pub struct ByteRow {
    pub tag: &'static str,
    /// `(kind, name)` per attachment, `kind` being `"fixed"` or `"family"`.
    pub attachments: Vec<(&'static str, &'static str)>,
    pub payload: bool,
}

pub fn byte_rows() -> Vec<ByteRow> {
    proto::COMMAND_BYTES
        .iter()
        .map(|(tag, bytes)| ByteRow {
            tag,
            attachments: bytes
                .attachments
                .iter()
                .map(|a| match a {
                    proto::Attachment::Fixed(name) => ("fixed", *name),
                    proto::Attachment::Family(name) => ("family", *name),
                    proto::Attachment::Optional(name) => ("optional", *name),
                })
                .collect(),
            payload: bytes.payload,
        })
        .collect()
}

pub const BYTES_DOC: &[&str] = &[
    "What bytes each command carries, keyed by its `cmd` tag.",
    "",
    "A command absent from this table carries none. `attachments` names what",
    "travels in beside the command: a `fixed` name is one the command needs,",
    "an `optional` one is a name whose own fields decide whether it is there,",
    "and a `family` admits any number of `<name>:<suffix>` attachments.",
    "`payload` says the reply carries bytes back.",
];

pub fn tags_of(kind: proto::CommandKind, tags: &[String]) -> Vec<&str> {
    tags.iter()
        .map(String::as_str)
        .filter(|tag| {
            proto::COMMAND_KINDS
                .iter()
                .any(|(name, k)| name == tag && *k == kind)
        })
        .collect()
}

pub struct Kind {
    pub kind: proto::CommandKind,
    pub name: &'static str,
    pub doc: &'static [&'static str],
}

pub const KINDS: &[Kind] = &[
    Kind {
        kind: proto::CommandKind::Edit,
        name: "EditCommand",
        doc: &[
            "A command that changes a session's model, or which sessions exist.",
            "",
            "The session's revision moves, so every view of it re-reads. These are the",
            "commands that cost an undo entry and a React render, and the only ones",
            "that must reach the editor that owns the model.",
        ],
    },
    Kind {
        kind: proto::CommandKind::Presence,
        name: "PresenceCommand",
        doc: &[
            "A command that publishes shared view state: pose, camera, selection.",
            "",
            "It goes to the editor because other clients read it back, and it changes no",
            "model: no revision, no undo entry, invisible to a panel.",
        ],
    },
    Kind {
        kind: proto::CommandKind::Review,
        name: "ReviewCommand",
        doc: &[
            "A command that changes a session's review threads.",
            "",
            "Like presence it goes to the editor and changes no model: no revision, no",
            "undo entry. Other clients learn of it from `review_changed`.",
        ],
    },
    Kind {
        kind: proto::CommandKind::Version,
        name: "VersionCommand",
        doc: &[
            "A command that changes a session's saved versions.",
            "",
            "Like review it goes to the editor and changes no model: no revision, no",
            "undo entry. Other clients learn of it from `versions_changed`.",
        ],
    },
    Kind {
        kind: proto::CommandKind::ReplicaQuery,
        name: "ReplicaQueryCommand",
        doc: &[
            "A read that is a pure function of the model.",
            "",
            "A client holding a replica answers it locally, with no round trip. The",
            "editor answers it the same way, from the same bytes.",
        ],
    },
    Kind {
        kind: proto::CommandKind::ServerQuery,
        name: "ServerQueryCommand",
        doc: &[
            "A read that needs the editor itself: its session bookkeeping, its store or",
            "its renderer.",
            "",
            "A replica cannot answer one, so these always go over the wire.",
        ],
    },
];

/// `query` spans both read kinds: which side answers is a routing decision.
pub const QUERY_UNION_DOC: &[&str] = &[
    "A command that reads, whoever answers it.",
    "",
    "The union of the two query kinds, for a caller that only cares that nothing",
    "changed. A client routes on the halves; a caller sends either.",
];

pub fn check_aliased(tags: &[String]) -> Result<()> {
    let mut emitted: BTreeSet<&str> = BTreeSet::new();
    for Kind { kind, .. } in KINDS {
        let arms = tags_of(*kind, tags);
        if arms.is_empty() {
            bail!("no command is classified {kind:?}; the split would be empty");
        }
        emitted.extend(arms);
    }
    let found: BTreeSet<&str> = tags.iter().map(String::as_str).collect();
    let unaliased: Vec<&str> = found.difference(&emitted).copied().collect();
    if !unaliased.is_empty() {
        bail!(
            "KINDS in crates/xtask/src/generate/mod.rs emits no alias for {}.\n\
             Add the missing CommandKind there.",
            unaliased.join(", ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_closed_names_a_type_left_off_the_list() {
        let cfg = config();
        let decls = decls![&cfg, proto::WeldInfo];
        let err = check_closed(&decls).expect_err("WeldInfo names NodeId and SlotPair");
        let message = err.to_string();
        assert!(message.contains("NodeId"), "{message}");
        assert!(message.contains("SlotPair"), "{message}");
    }

    #[test]
    fn the_generated_modules_are_closed_over_their_dependencies() {
        check_closed(&declarations(&config())).expect("every wire type is listed");
    }

    #[test]
    fn every_command_has_its_own_tag_and_lands_in_an_alias() {
        let tags = Protocol::load().expect("the protocol loads").tags;
        // serde accepts two variants renamed alike; the first would shadow the other.
        let unique: BTreeSet<&str> = tags.iter().map(String::as_str).collect();
        assert_eq!(unique.len(), tags.len(), "a tag is used twice");
        check_classified(&tags).expect("the source reads as the compiled enum");
        check_aliased(&tags).expect("every command lands in an alias");
    }

    #[test]
    fn a_misread_command_enum_is_refused() {
        let mut tags: Vec<String> = proto::COMMAND_KINDS
            .iter()
            .map(|(tag, _)| tag.to_string())
            .collect();
        tags.pop();
        let message = check_classified(&tags).unwrap_err().to_string();
        assert!(message.contains("source.rs"), "{message}");
    }
}
