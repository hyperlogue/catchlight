//! The commands a client sends, with what each does to the model and the
//! bytes it carries.

use serde::{Deserialize, Serialize};

use crate::*;

/// Declares [`Command`] and the tables read from it. Each variant carries,
/// in this order, its docs, its `#[serde(rename)]` wire tag and
/// `#[command(<CommandKind>)]`, with `, attach(<Attachment>, ...)` for the
/// attachments it takes or `, payload` when its reply carries bytes.
///
/// The enum stays written out so `xtask generate` can parse it with `syn`.
macro_rules! commands {
    (@bytes attach($($attachment:ident($name:literal)),+ $(,)?)) => {
        CommandBytes {
            attachments: &[$(Attachment::$attachment($name)),+],
            payload: false,
        }
    };
    (@bytes attach($($attachment:ident($name:literal)),+ $(,)?), payload) => {
        CommandBytes {
            attachments: &[$(Attachment::$attachment($name)),+],
            payload: true,
        }
    };
    (@bytes payload) => {
        CommandBytes {
            attachments: &[],
            payload: true,
        }
    };
    (@carried) => { None };
    (@carried $($bytes:tt)+) => { Some(&commands!(@bytes $($bytes)+)) };
    (
        $(#[$meta:meta])*
        pub enum Command {
            $(
                $(#[doc = $doc:literal])*
                #[serde(rename = $tag:literal)]
                #[command($kind:ident $(, $($bytes:tt)+)?)]
                $variant:ident $({ $($fields:tt)* })?,
            )*
        }
    ) => {
        $(#[$meta])*
        pub enum Command {
            $(
                $(#[doc = $doc])*
                #[serde(rename = $tag)]
                $variant $({ $($fields)* })?,
            )*
        }

        /// Every command's wire tag paired with its [`CommandKind`].
        pub const COMMAND_KINDS: &[(&str, CommandKind)] = &[$(($tag, CommandKind::$kind)),*];

        /// Every command that carries bytes; a command absent here carries none.
        pub const COMMAND_BYTES: &[(&str, CommandBytes)] = &[
            $($(($tag, commands!(@bytes $($bytes)+)),)?)*
        ];

        impl Command {
            /// The `cmd` tag.
            pub const fn tag(&self) -> &'static str {
                match self {
                    $(Self::$variant { .. } => $tag,)*
                }
            }

            /// What applying this command does to the session's model.
            pub const fn kind(&self) -> CommandKind {
                match self {
                    $(Self::$variant { .. } => CommandKind::$kind,)*
                }
            }

            /// The bytes a command of this tag may carry.
            pub const fn bytes(&self) -> Option<&'static CommandBytes> {
                match self {
                    $(Self::$variant { .. } => commands!(@carried $($($bytes)+)?),)*
                }
            }
        }
    };
}

commands! {
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "cmd", deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Command {
    #[serde(rename = "session_create")]
    #[command(
        Edit,
        attach(
            Optional("model"),
            Optional("structure"),
            Optional("manifest"),
            Optional("psd"),
            Optional("info"),
            Optional("drawing"),
            Optional("head"),
            Optional("layers"),
            Family("mouth"),
            Family("blink"),
            Optional("mouth_sheet"),
            Optional("closed_eyes"),
            Family("texture"),
            Family("extension"),
        )
    )]
    SessionNew {
        #[serde(default)]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<SessionSource>,
    },
    /// Draw one picture for a [`SessionSource::SeeThrough`] as the reply's PNG
    /// payload, from the same artwork attachments, with `service`'s image
    /// model, `openai` when absent. Each call is a paid image edit.
    #[serde(rename = "expression_art_draw")]
    #[command(
        ServerQuery,
        attach(
            Optional("psd"),
            Optional("info"),
            Optional("drawing"),
            Optional("head"),
            Family("texture"),
        ),
        payload
    )]
    ExpressionArtDraw {
        art: ExpressionArtKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        service: Option<ImageService>,
    },
    /// Which of `service`'s image models draws expression art and where its
    /// key comes from, but never the key; `openai` when absent.
    #[serde(rename = "image_model_get")]
    #[command(ServerQuery)]
    ImageModelGet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        service: Option<ImageService>,
    },
    /// Change this user's image model for `service`, `openai` when absent.
    /// Attachment `openai_key` or `gemini_key`, whichever is that service's,
    /// replaces its saved key.
    #[serde(rename = "image_model_set")]
    #[command(ServerQuery, attach(Optional("openai_key"), Optional("gemini_key")))]
    ImageModelSet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        service: Option<ImageService>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default)]
        remove_key: bool,
    },
    /// The person's design preferences: a few short lines such as "subtle
    /// hair, never noodle arms", kept in their own configuration folder and
    /// in no project, which agents read at the start of every character.
    /// Only this command answers with them.
    #[serde(rename = "preferences_get")]
    #[command(ServerQuery)]
    PreferencesGet,
    /// Replace the person's design preferences with `text`; a blank one
    /// clears them. They are the person's: an agent writes them only when
    /// they say so.
    #[serde(rename = "preferences_set")]
    #[command(ServerQuery)]
    PreferencesSet {
        text: String,
    },
    /// Add `line` to the end of the person's design preferences; an agent
    /// adds one only once the person agrees to it.
    #[serde(rename = "preferences_add")]
    #[command(ServerQuery)]
    PreferencesAdd {
        line: String,
    },
    /// The session's character job, if its model has one.
    #[serde(rename = "character_job_get")]
    #[command(ServerQuery)]
    CharacterJobGet {
        session: SessionId,
    },
    /// Start the session's character job, named after the session. Attach
    /// a `drawing`; or layers: `psd`, `info` with each layer as
    /// `texture:<layer>`, or a layer folder's `layers.json` as `layers` with
    /// each file it names as `texture:<file>`, with any of `drawing`,
    /// `head`, `mouth_sheet` and `closed_eyes`; or each file of a folder of
    /// layers as `folder:<folder>/<file>`, which the editor sorts. Nothing
    /// attached starts an empty job. `file_name` is where they came from.
    #[serde(rename = "character_job_create")]
    #[command(
        ServerQuery,
        attach(
            Optional("drawing"),
            Optional("psd"),
            Optional("info"),
            Optional("layers"),
            Family("texture"),
            Optional("head"),
            Optional("mouth_sheet"),
            Optional("closed_eyes"),
            Family("folder"),
        )
    )]
    CharacterJobCreate {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_name: Option<String>,
    },
    /// Change the job's rig settings, services, prompts and the units a
    /// run of the whole job asks for, all or none.
    #[serde(rename = "character_job_settings_set")]
    #[command(ServerQuery)]
    CharacterJobSettingsSet {
        session: SessionId,
        #[serde(flatten)]
        settings: JobSettings,
    },
    /// Start a run of `units` and the units they need, or of the whole job
    /// when empty, and answer at once; [`Command::CharacterJobGet`] tells
    /// how it goes. Each request is paid, and each reply is kept in the
    /// session's Project before the next is sent. One run goes at a time.
    #[serde(rename = "character_job_run")]
    #[command(ServerQuery)]
    CharacterJobRun {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        units: Vec<JobUnit>,
        /// For this run only, in place of the job's own choice.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        services: Vec<JobServiceChoice>,
        /// Refused with [`ErrorCode::RevisionConflict`] unless the job is
        /// still at this revision.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_revision: Option<u64>,
    },
    /// Stop the session's run before its next request; what it paid for is
    /// kept.
    #[serde(rename = "character_job_cancel")]
    #[command(ServerQuery)]
    CharacterJobCancel {
        session: SessionId,
    },
    /// Make `version` of the file `key` current; with `layers/`, make the
    /// layer set `version` current.
    #[serde(rename = "character_job_file_select")]
    #[command(ServerQuery)]
    CharacterJobFileSelect {
        session: SessionId,
        key: String,
        version: u32,
    },
    /// Add attachment `file` as the current, given version of the file
    /// `key`. With `layers/`, the layers attached as for
    /// [`Command::CharacterJobCreate`] become the current layer set. A
    /// layer is as large as the canvas or as its current picture.
    #[serde(rename = "character_job_file_give")]
    #[command(
        ServerQuery,
        attach(
            Optional("file"),
            Optional("drawing"),
            Optional("psd"),
            Optional("info"),
            Optional("layers"),
            Family("texture"),
            Optional("head"),
            Optional("mouth_sheet"),
            Optional("closed_eyes"),
            Family("folder"),
        )
    )]
    CharacterJobFileGive {
        session: SessionId,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_name: Option<String>,
    },
    /// A file's bytes as the reply's payload: `version`, else the current
    /// one. A layer's current version comes on its whole canvas, an older
    /// one in its own box; `layers/` is the layer set `version`, else the
    /// current one, put together.
    #[serde(rename = "character_job_file_get")]
    #[command(ServerQuery, payload)]
    CharacterJobFileGet {
        session: SessionId,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u32>,
    },
    /// Repaint each layer `keys` names (`layers/<tag>`) with the job
    /// drawing's colour wherever it shows at rest, as the current layer
    /// set puts it together, and no other part paints over it at rest: no
    /// layer above it, and none of the parts the rig paints itself, such
    /// as its shadows. Give the result as that layer's new
    /// current version. With `preview`, change nothing and answer with a
    /// PNG of each layer before and after.
    #[serde(rename = "character_job_repaint")]
    #[command(ServerQuery, payload)]
    CharacterJobRepaint {
        session: SessionId,
        keys: Vec<String>,
        /// Repaint only within `[x0, y0, x1, y1]`, canvas pixels, the far
        /// edges excluded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within: Option<[u32; 4]>,
        /// Keep this many pixels away from the edge of what shows; 1 when
        /// absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        erode: Option<u32>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        preview: bool,
    },
    /// Rig the job's current files with its settings into the session's
    /// model, as one undoable edit. A model that held anything is saved as
    /// an automatic version first. What was set by hand since the last rig
    /// is set again on the new one where it has what it names, and the
    /// reply lists what was and was not carried; `replace_hand_edits`
    /// starts clean.
    #[serde(rename = "character_job_rig")]
    #[command(Edit)]
    CharacterJobRig {
        session: SessionId,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        replace_hand_edits: bool,
    },
    /// Open what the server's store holds at `path`.
    ///
    /// A `.clp` Project opens to be edited, one session per model it holds,
    /// and the reply names the first; a Project some session here already
    /// has open answers with that session. While another program has the
    /// Project open to write, its sessions are read-only, unless `unlocked`
    /// takes the writing over: for a lock nothing will let go of, since two
    /// programs that both write end with one of them refused.
    ///
    /// A `.clm` model opens to be looked at: its session takes no edits.
    /// Fork it to edit.
    #[serde(rename = "session_open")]
    #[command(Edit)]
    SessionOpen {
        path: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unlocked: bool,
    },
    #[serde(rename = "session_fork")]
    #[command(Edit)]
    SessionFork {
        session: SessionId,
        if_rev: u64,
        #[serde(default)]
        name: Option<String>,
    },
    #[serde(rename = "model_export")]
    #[command(ServerQuery, payload)]
    ModelExport {
        session: SessionId,
        if_rev: u64,
        #[serde(default, skip_serializing_if = "ExportTextures::is_original")]
        textures: ExportTextures,
    },
    #[serde(rename = "session_list")]
    #[command(ServerQuery)]
    SessionList,
    /// Close the session. One kept in a Project is saved first, and stays
    /// open if that fails, unless `force` closes it whatever is lost.
    #[serde(rename = "session_close")]
    #[command(Edit)]
    SessionClose {
        session: SessionId,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        force: bool,
    },
    /// A new `path` must be unused. Keep the session in a new `.clp`
    /// Project there, saved as it is edited. With the current path or
    /// none, wait until every edit so far is in the session's Project.
    #[serde(rename = "session_save")]
    #[command(Edit)]
    Save {
        session: SessionId,
        #[serde(default)]
        path: Option<String>,
    },
    /// Write the session's model, or a saved `version` of it, as a `.clm`
    /// at `path`: the model alone, with nothing else its Project holds.
    #[serde(rename = "clm_export")]
    #[command(ServerQuery)]
    ExportClm {
        session: SessionId,
        path: String,
        #[serde(default, skip_serializing_if = "ExportTextures::is_original")]
        textures: ExportTextures,
        /// With `original` textures, its bytes exactly as they were saved.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u64>,
    },
    #[serde(rename = "manifest_export")]
    #[command(ServerQuery)]
    ExportManifest {
        session: SessionId,
        path: String,
    },
    #[serde(rename = "session_get")]
    #[command(ServerQuery)]
    Status {
        session: SessionId,
    },
    #[serde(rename = "model_check")]
    #[command(ReplicaQuery)]
    Check {
        session: SessionId,
    },
    #[serde(rename = "node_tree_get")]
    #[command(ReplicaQuery)]
    NodeTree {
        session: SessionId,
    },
    #[serde(rename = "node_get")]
    #[command(ReplicaQuery)]
    NodeInfo {
        session: SessionId,
        node: NodeId,
    },
    #[serde(rename = "mesh_get")]
    #[command(ReplicaQuery)]
    MeshGet {
        session: SessionId,
        node: NodeId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_rev: Option<u64>,
    },
    /// The model as the `.clm` structure's JSON. Without `detail` each
    /// mesh and each deform cell is summarized by its counts, which keeps a
    /// large model's reply small and which a structure import cannot read.
    #[serde(rename = "model_get")]
    #[command(ReplicaQuery)]
    ModelGet {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_rev: Option<u64>,
        /// Only this node and what lies under it, with the bindings that
        /// drive them and the welds between them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<NodeId>,
        /// Every mesh's vertices, UVs and triangles and every deform's
        /// offsets, as a structure import reads them.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        detail: bool,
    },
    #[serde(rename = "geometry_get")]
    #[command(ReplicaQuery)]
    GeometryGet {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_rev: Option<u64>,
        #[serde(default)]
        pose: Vec<ParamPose>,
        nodes: Vec<NodeId>,
        fields: Vec<GeometryField>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertices: Option<IndexRange>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        triangles: Option<IndexRange>,
    },
    #[serde(rename = "node_add")]
    #[command(Edit)]
    NodeAdd {
        session: SessionId,
        parent: NodeId,
        kind: NodeKindArg,
        #[serde(default)]
        name: Option<String>,
        /// Absent generates one; an existing Id is [`ErrorCode::DuplicateId`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<NodeId>,
    },
    #[serde(rename = "node_set")]
    #[command(Edit)]
    NodeSet {
        session: SessionId,
        node: NodeId,
        #[serde(flatten)]
        patch: NodePatch,
    },
    #[serde(rename = "node_reparent")]
    #[command(Edit)]
    NodeReparent {
        session: SessionId,
        #[serde(flatten)]
        edit: NodeReparentArgs,
    },
    /// Move a node within its parent's children (clamped to the end).
    #[serde(rename = "node_reorder")]
    #[command(Edit)]
    NodeReorder {
        session: SessionId,
        #[serde(flatten)]
        edit: NodeReorderArgs,
    },

    /// Deep-copy a node's subtree as its next sibling; copies get fresh Ids,
    /// the copy's root `copy` when given.
    #[serde(rename = "node_duplicate")]
    #[command(Edit)]
    NodeDuplicate {
        session: SessionId,
        node: NodeId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        copy: Option<NodeId>,
    },
    /// Change an Id and every reference this model holds to it. Breaks addons:
    /// nothing outside the model is rewritten and no alias remains.
    #[serde(rename = "id_rename")]
    #[command(Edit)]
    RenameId {
        session: SessionId,
        rename: Rename,
    },
    #[serde(rename = "mask_add")]
    #[command(Edit)]
    MaskAdd {
        session: SessionId,
        #[serde(flatten)]
        edit: MaskAddArgs,
    },

    #[serde(rename = "mask_delete")]
    #[command(Edit)]
    MaskDelete {
        session: SessionId,
        #[serde(flatten)]
        edit: MaskDeleteArgs,
    },
    #[serde(rename = "motion_response_set")]
    #[command(Edit)]
    MotionResponseSet {
        session: SessionId,
        node: NodeId,
        response: MotionResponse,
    },
    #[serde(rename = "node_delete")]
    #[command(Edit)]
    NodeDelete {
        session: SessionId,
        node: NodeId,
    },
    /// Add a texture from attachment `texture` and assign it to part `node` in
    /// one edit, dropping the old texture if nothing else draws it.
    #[serde(rename = "texture_add")]
    #[command(Edit, attach(Fixed("texture")))]
    TextureAdd {
        session: SessionId,
        node: NodeId,
        #[serde(default)]
        encoding: TextureEncoding,
        /// Absent generates one; an existing Id is [`ErrorCode::DuplicateId`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        texture: Option<TexId>,
    },
    #[serde(rename = "texture_list")]
    #[command(ReplicaQuery)]
    TextureList {
        session: SessionId,
    },
    /// A texture's bytes as the model stores them, PNG, TGA or WebP, as the
    /// reply's payload.
    #[serde(rename = "texture_get")]
    #[command(ServerQuery, payload)]
    TextureGet {
        session: SessionId,
        texture: TexId,
    },
    #[serde(rename = "param_add")]
    #[command(Edit)]
    ParamAdd {
        session: SessionId,
        name: String,
        #[serde(default)]
        min: f32,
        #[serde(default = "one")]
        max: f32,
        #[serde(default)]
        default: f32,
        /// Absent generates one; an existing Id is [`ErrorCode::DuplicateId`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        param: Option<ParamId>,
    },
    #[serde(rename = "param_list")]
    #[command(ReplicaQuery)]
    ParamList {
        session: SessionId,
    },
    /// Change param metadata; absent = unchanged. Key positions are
    /// normalized, so a range change doesn't move them.
    #[serde(rename = "param_set")]
    #[command(Edit)]
    ParamSet {
        session: SessionId,
        param: ParamId,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        min: Option<f32>,
        #[serde(default)]
        max: Option<f32>,
        #[serde(default)]
        default: Option<f32>,
    },
    #[serde(rename = "param_delete")]
    #[command(Edit)]
    ParamDelete {
        session: SessionId,
        param: ParamId,
    },
    /// Insert a distinct key position at normalized `value` in [0, 1].
    #[serde(rename = "binding_key_insert")]
    #[command(Edit)]
    BindingKeyInsert {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_rev: Option<u64>,
        #[serde(flatten)]
        params: BindingParams,
        #[serde(flatten)]
        edit: BindingKeyInsertArgs,
    },
    /// Remove a key position while retaining at least one position on the axis.
    #[serde(rename = "binding_key_delete")]
    #[command(Edit)]
    BindingKeyDelete {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_rev: Option<u64>,
        #[serde(flatten)]
        params: BindingParams,
        #[serde(flatten)]
        edit: BindingKeyDeleteArgs,
    },
    /// Move a key position to normalized `value` in [0, 1], preserving
    /// strict ordering with its neighbors.
    #[serde(rename = "binding_key_move")]
    #[command(Edit)]
    BindingKeyMove {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_rev: Option<u64>,
        #[serde(flatten)]
        params: BindingParams,
        #[serde(flatten)]
        edit: BindingKeyMoveArgs,
    },

    /// Atomically execute a bounded list against one revision of the model.
    #[serde(rename = "edit_apply")]
    #[command(Edit)]
    EditApply {
        session: SessionId,
        if_rev: u64,
        edits: Vec<EditOp>,
    },
    /// Evaluate the same list on a captured clone without publishing it;
    /// answered with [`ResponseBody::EditValidated`].
    #[serde(rename = "edit_validate")]
    #[command(ServerQuery)]
    EditValidate {
        session: SessionId,
        if_rev: u64,
        edits: Vec<EditOp>,
    },
    #[serde(rename = "binding_cells_get")]
    #[command(ReplicaQuery)]
    BindingCellsGet {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_rev: Option<u64>,
        #[serde(flatten)]
        params: BindingParams,
        node: NodeId,
        target: BindingTarget,
        cells: Vec<[u32; 2]>,
        #[serde(default)]
        include_derived: bool,
        /// Optional page of each deform array; scalar reads reject this field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertices: Option<IndexRange>,
    },
    #[serde(rename = "binding_cells_set")]
    #[command(Edit)]
    BindingCellsSet {
        session: SessionId,
        if_rev: u64,
        #[serde(flatten)]
        params: BindingParams,
        #[serde(flatten)]
        edit: BindingCellsSetArgs,
    },
    #[serde(rename = "binding_cells_unset")]
    #[command(Edit)]
    BindingCellsUnset {
        session: SessionId,
        if_rev: u64,
        #[serde(flatten)]
        params: BindingParams,
        #[serde(flatten)]
        edit: BindingCellsUnsetArgs,
    },
    #[serde(rename = "binding_add")]
    #[command(Edit)]
    BindingAdd {
        session: SessionId,
        #[serde(flatten)]
        params: BindingParams,
        #[serde(flatten)]
        edit: BindingAddArgs,
    },

    #[serde(rename = "binding_delete")]
    #[command(Edit)]
    BindingDelete {
        session: SessionId,
        #[serde(flatten)]
        params: BindingParams,
        #[serde(flatten)]
        edit: BindingDeleteArgs,
    },
    #[serde(rename = "binding_interpolation_set")]
    #[command(Edit)]
    BindingInterpolationSet {
        session: SessionId,
        #[serde(flatten)]
        params: BindingParams,
        #[serde(flatten)]
        edit: BindingInterpolationSetArgs,
    },

    #[serde(rename = "binding_list")]
    #[command(ReplicaQuery)]
    BindingList {
        session: SessionId,
        node: NodeId,
    },

    /// Replace a Part/MeshGroup mesh, re-fitting its deform bindings in the same
    /// step. Answers with the slots the new mesh emptied.
    #[serde(rename = "mesh_set")]
    #[command(Edit)]
    MeshSet {
        session: SessionId,
        /// Refuse a stale draft or gesture while holding the session lock.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_rev: Option<u64>,
        #[serde(flatten)]
        edit: MeshSetArgs,
    },
    /// Trace a part's mesh from its texture's alpha and apply it like
    /// [`Command::MeshSet`].
    #[serde(rename = "mesh_generate")]
    #[command(Edit)]
    MeshAuto {
        session: SessionId,
        node: NodeId,
        /// Absent is [`AutoMesh::Contour`] with every knob at its default.
        #[serde(default)]
        mode: AutoMesh,
    },

    #[serde(rename = "slot_add")]
    #[command(Edit)]
    SlotAdd {
        session: SessionId,
        node: NodeId,
        /// Absent generates one (`slot-<8 hex>`, re-drawn until it is free on
        /// the part). The reply names it either way.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slot: Option<SlotId>,
    },
    #[serde(rename = "slot_fill")]
    #[command(Edit)]
    SlotFill {
        session: SessionId,
        #[serde(flatten)]
        edit: SlotFillArgs,
    },
    /// Unfill a slot. The weld pairs that name it keep it and skip it until it
    /// is filled again.
    #[serde(rename = "slot_clear")]
    #[command(Edit)]
    SlotClear {
        session: SessionId,
        #[serde(flatten)]
        edit: SlotClearArgs,
    },
    /// Remove a slot from a part, and with it the weld pairs that named it.
    #[serde(rename = "slot_delete")]
    #[command(Edit)]
    SlotDelete {
        session: SessionId,
        #[serde(flatten)]
        edit: SlotDeleteArgs,
    },
    #[serde(rename = "slot_list")]
    #[command(ReplicaQuery)]
    Slots {
        session: SessionId,
        node: NodeId,
    },
    #[serde(rename = "weld_list")]
    #[command(ReplicaQuery)]
    Welds {
        session: SessionId,
    },

    /// Weld two parts together, replacing any weld already pairing them. Each
    /// pair names a slot on `a` and a slot on `b`; empty `pairs` records the
    /// two parts as welded and joins nothing yet.
    #[serde(rename = "weld_set")]
    #[command(Edit)]
    WeldSet {
        session: SessionId,
        #[serde(flatten)]
        edit: WeldSetArgs,
    },
    /// Unmake the weld pairing two parts, named in either order.
    #[serde(rename = "weld_delete")]
    #[command(Edit)]
    WeldDelete {
        session: SessionId,
        #[serde(flatten)]
        edit: WeldDeleteArgs,
    },
    #[serde(rename = "edit_undo")]
    #[command(Edit)]
    Undo {
        session: SessionId,
        if_rev: u64,
    },
    #[serde(rename = "edit_redo")]
    #[command(Edit)]
    Redo {
        session: SessionId,
        if_rev: u64,
    },
    #[serde(rename = "edit_goto")]
    #[command(Edit)]
    EditGoto {
        session: SessionId,
        if_rev: u64,
        revision: u64,
    },
    #[serde(rename = "edit_history_get")]
    #[command(ServerQuery)]
    EditHistoryGet {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_rev: Option<u64>,
    },
    /// Publish ephemeral view state (pose / camera / selection) — a separate
    /// path from the model: never bumps rev, never undone, never saved.
    #[serde(rename = "presence_set")]
    #[command(Presence)]
    PresenceSet {
        session: SessionId,
        #[serde(flatten)]
        presence: Presence,
    },
    /// Read the session's current shared presence (latest publisher wins).
    #[serde(rename = "presence_get")]
    #[command(ServerQuery)]
    PresenceGet {
        session: SessionId,
    },

    /// Render one frame as the reply's PNG payload. An absent camera is the
    /// default, never a tab's last view.
    #[serde(rename = "preview_render")]
    #[command(ServerQuery, payload)]
    Preview {
        session: SessionId,
        #[serde(flatten)]
        options: PreviewOptions,
    },

    /// Import a `.clm` structure as JSON under the required `parent`, as one
    /// undoable edit. Attachment `structure` is the JSON; each `textures` entry
    /// arrives as `texture:<texture>`. Byte-extension markers are refused.
    #[serde(rename = "structure_json_import")]
    #[command(Edit, attach(Fixed("structure"), Family("texture")))]
    ImportJson {
        session: SessionId,
        parent: NodeId,
        if_rev: u64,
        #[serde(default)]
        textures: Vec<ImportTexture>,
    },
    /// Set the extension under `key`. The `catchlight.` prefix is
    /// [`ErrorCode::ReservedExtension`].
    #[serde(rename = "extension_set")]
    #[command(Edit, attach(Optional("value")))]
    ExtensionSet {
        session: SessionId,
        key: ExtensionKey,
        value: ExtensionSet,
    },
    /// Drop the extension under `key`; a missing key is
    /// [`ErrorCode::NoExtension`].
    #[serde(rename = "extension_delete")]
    #[command(Edit)]
    ExtensionDelete {
        session: SessionId,
        key: ExtensionKey,
    },
    /// Every extension in key order; a byte value as its size and hash.
    #[serde(rename = "extension_list")]
    #[command(ReplicaQuery)]
    Extensions {
        session: SessionId,
    },
    /// One extension's value; bytes come back as the reply's payload.
    #[serde(rename = "extension_get")]
    #[command(ServerQuery, payload)]
    ExtensionGet {
        session: SessionId,
        key: ExtensionKey,
    },
    /// Every finding about the model's maintained extensions: references
    /// that no longer resolve, each extension's own check, and data this
    /// editor cannot read or check.
    #[serde(rename = "extension_warnings")]
    #[command(ReplicaQuery)]
    ExtensionWarnings {
        session: SessionId,
    },
    /// The tuning controls of the session's model, their selections and the
    /// manual edits that pause them, as `catchlight-cli project tuning`
    /// reports them, with the session's revision as `revision`. `definition`
    /// adds one control's targets and samples.
    #[serde(rename = "tuning_get")]
    #[command(ServerQuery)]
    TuningGet {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        definition: Option<String>,
    },
    /// Apply a tuning update as one undoable edit: `update` holds the
    /// `edits`, `detach`, `definitions`, `keep_offsets` and `selections` to
    /// apply, and a null selection resets its control. Answers as
    /// [`Command::TuningGet`] does after it.
    #[serde(rename = "tuning_update")]
    #[command(Edit)]
    TuningUpdate {
        session: SessionId,
        if_rev: u64,
        #[cfg_attr(feature = "ts", ts(type = "unknown"))]
        update: serde_json::Value,
    },
    /// What [`Command::TuningUpdate`] would leave, its conflicts included,
    /// changing nothing. With `render`, the reply's PNG payload is a preview
    /// of the model it would leave.
    #[serde(rename = "tuning_preview")]
    #[command(ServerQuery, payload)]
    TuningPreview {
        session: SessionId,
        if_rev: u64,
        #[cfg_attr(feature = "ts", ts(type = "unknown"))]
        update: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        render: Option<PreviewOptions>,
    },

    /// Controls for the current layout and Project casts.
    #[serde(rename = "scene_panel")]
    #[command(ServerQuery)]
    ScenePanel { session: SessionId, selection: Option<NodeId> },
    /// Apply one panel action against the snapshot it came from.
    #[serde(rename = "scene_apply")]
    #[command(Edit)]
    SceneApply {
        session: SessionId,
        if_rev: u64,
        #[cfg_attr(feature = "ts", ts(type = "unknown"))]
        change: serde_json::Value,
    },
    /// Fetch one model for a cast preview without writing a file.
    #[serde(rename = "scene_asset")]
    #[command(ServerQuery)]
    SceneAsset { session: SessionId, model: String, if_rev: u64 },
    /// Authored and effective scene layout with resolved layer membership.
    #[serde(rename = "scene_get")]
    #[command(ReplicaQuery)]
    SceneGet { session: SessionId },
    /// Replace a validated layout or remove the extension with null.
    #[serde(rename = "scene_set")]
    #[command(Edit)]
    SceneSet {
        session: SessionId,
        if_rev: u64,
        #[cfg_attr(feature = "ts", ts(type = "unknown"))]
        layout: serde_json::Value,
    },
    /// Current casts and the model revisions that resolve their references.
    #[serde(rename = "cast_get")]
    #[command(ServerQuery)]
    CastGet { session: SessionId },
    /// Set, delete, undo or redo one Project cast independently of model history.
    #[serde(rename = "cast_update")]
    #[command(Edit)]
    CastUpdate {
        session: SessionId,
        #[cfg_attr(feature = "ts", ts(type = "unknown"))]
        update: serde_json::Value,
    },

    /// Map a humanoid control onto a param, replacing its mapping. Without
    /// `stops`, a two-sided control spans the param's min, default and max,
    /// and a one-sided control rests at the default and reaches the end of
    /// the range farther from it. A control outside the standard list is
    /// [`ErrorCode::NonstandardControl`] unless `nonstandard`.
    #[serde(rename = "humanoid_map")]
    #[command(Edit)]
    HumanoidMap {
        session: SessionId,
        control: String,
        param: ParamId,
        /// The param values the control's -1, 0 and +1 land on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stops: Option<[f32; 3]>,
        /// How far the control's -1 and +1 move the model, in its
        /// [`TravelUnit`]. Without it, a control that is
        /// on `param` already keeps what it had, and any other takes what a
        /// character from the auto-rig usually has. A control without a unit
        /// takes none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        travel: Option<[f32; 2]>,
        #[serde(default)]
        nonstandard: bool,
    },
    /// Remove a control's mapping; removing the last removes the extension.
    #[serde(rename = "humanoid_unmap")]
    #[command(Edit)]
    HumanoidUnmap {
        session: SessionId,
        control: String,
    },
    /// Mark a zone as the parts at or under `nodes`, replacing what it was.
    /// Its key is a standard one or the author's own, lowercase words with
    /// a dot between them, such as `mystudio.tail`. One word outside the
    /// standard is [`ErrorCode::NonstandardKey`] unless `nonstandard`; any
    /// other key is [`ErrorCode::BadRequest`].
    #[serde(rename = "humanoid_mark_zone")]
    #[command(Edit)]
    HumanoidMarkZone {
        session: SessionId,
        zone: String,
        nodes: Vec<NodeId>,
        #[serde(default)]
        nonstandard: bool,
    },
    /// Remove a zone marking; removing the last mapping or mark
    /// removes the extension.
    #[serde(rename = "humanoid_unmark_zone")]
    #[command(Edit)]
    HumanoidUnmarkZone {
        session: SessionId,
        zone: String,
    },
    /// Pin a landmark to `vertex` of `part`, replacing what it was pinned
    /// to. The part's `landmark-<key>` slot is added if missing and filled
    /// with the vertex. Its key follows the rules of
    /// [`Command::HumanoidMarkZone`]. A node that is not a part, or a
    /// vertex the part lacks, is [`ErrorCode::BadRequest`].
    #[serde(rename = "humanoid_mark_landmark")]
    #[command(Edit)]
    HumanoidMarkLandmark {
        session: SessionId,
        landmark: String,
        part: NodeId,
        vertex: u32,
        #[serde(default)]
        nonstandard: bool,
    },
    /// Remove a landmark; its slot stays on the part. Removing the last
    /// mapping or mark removes the extension.
    #[serde(rename = "humanoid_unmark_landmark")]
    #[command(Edit)]
    HumanoidUnmarkLandmark {
        session: SessionId,
        landmark: String,
    },
    /// The control mappings, marked zones and landmarks, and the standard
    /// controls, zones and landmarks.
    #[serde(rename = "humanoid_get")]
    #[command(ReplicaQuery)]
    HumanoidGet {
        session: SessionId,
    },
    /// Create or replace an expression or viseme from its settings, kept in
    /// the order given. A control value must lie in its control's range.
    #[serde(rename = "expression_set")]
    #[command(Edit)]
    ExpressionSet {
        session: SessionId,
        group: ExpressionGroup,
        name: String,
        settings: Vec<ExpressionSetting>,
        /// Keep a control name outside the standard list.
        #[serde(default)]
        nonstandard: bool,
    },
    /// Remove an expression or viseme; removing the last of both groups
    /// removes the extension.
    #[serde(rename = "expression_delete")]
    #[command(Edit)]
    ExpressionDelete {
        session: SessionId,
        group: ExpressionGroup,
        name: String,
    },
    /// Both groups with their settings, and the standard names.
    #[serde(rename = "expression_list")]
    #[command(ReplicaQuery)]
    ExpressionList {
        session: SessionId,
    },
    /// Add the standard visemes with their default settings after the
    /// existing ones. An existing viseme of a standard name is skipped, or
    /// replaced in place when `replace`.
    #[serde(rename = "viseme_add_standard")]
    #[command(Edit)]
    VisemeAddStandard {
        session: SessionId,
        #[serde(default)]
        replace: bool,
    },
    /// The clips of `catchlight.animations`, with what each lane drives.
    #[serde(rename = "clip_list")]
    #[command(ReplicaQuery)]
    ClipList {
        session: SessionId,
    },
    /// Create a clip, or replace the one of the same name in place, as one
    /// undoable edit. A param lane needs a param the model has; a lane on a
    /// control, expression or viseme it lacks is kept, and
    /// [`Command::ExtensionWarnings`] tells of it.
    #[serde(rename = "clip_set")]
    #[command(Edit)]
    ClipSet {
        session: SessionId,
        clip: ClipData,
    },
    /// Remove a clip; removing the last removes the extension.
    #[serde(rename = "clip_remove")]
    #[command(Edit)]
    ClipRemove {
        session: SessionId,
        name: String,
    },

    /// The session's review: every thread, and the agents attending to it.
    #[serde(rename = "review_get")]
    #[command(ServerQuery)]
    ReviewGet {
        session: SessionId,
    },
    /// Open a thread on `target` with its first comment. `pose` is what the
    /// author was looking at.
    #[serde(rename = "review_thread_add")]
    #[command(Review)]
    ReviewThreadAdd {
        session: SessionId,
        target: ReviewTarget,
        author: ReviewAuthor,
        body: String,
        #[serde(default)]
        pose: Vec<ParamPose>,
        /// Images from [`Command::ReviewImageAdd`], each usable once.
        #[serde(default)]
        images: Vec<u64>,
        /// A retry key: the same author writing again under it gets the
        /// thread it opened back and opens nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        /// A saved version the comment points at, such as the one holding a
        /// fix; [`ErrorCode::NoVersion`] unless the session has it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u64>,
        /// Where in a review clip, and at what spot, the author was looking.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        place: Option<ReviewPlace>,
        /// Saved versions an agent offers to pick from; the person's own
        /// comments take none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<u64>,
    },
    #[serde(rename = "review_thread_set")]
    #[command(Review)]
    ReviewThreadSet {
        session: SessionId,
        thread: ThreadId,
        status: ThreadStatus,
    },
    #[serde(rename = "review_thread_delete")]
    #[command(Review)]
    ReviewThreadDelete {
        session: SessionId,
        thread: ThreadId,
    },
    /// Reply on a thread. An agent's reply releases its own claim on it.
    #[serde(rename = "review_comment_add")]
    #[command(Review)]
    ReviewCommentAdd {
        session: SessionId,
        thread: ThreadId,
        author: ReviewAuthor,
        body: String,
        /// Images from [`Command::ReviewImageAdd`], each usable once.
        #[serde(default)]
        images: Vec<u64>,
        /// As for [`Command::ReviewThreadAdd`]: a repeat answers with the
        /// thread and adds nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        /// As for [`Command::ReviewThreadAdd`]; a pick answering a question
        /// points at one of its options.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u64>,
        /// As for [`Command::ReviewThreadAdd`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        place: Option<ReviewPlace>,
        /// As for [`Command::ReviewThreadAdd`].
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<u64>,
    },
    /// Change the words of a person's comment that is not yet sent, and add
    /// images to it; an agent's comment, or one already sent, is refused.
    #[serde(rename = "review_comment_edit")]
    #[command(Review)]
    ReviewCommentEdit {
        session: SessionId,
        thread: ThreadId,
        comment: u64,
        body: String,
        /// Images from [`Command::ReviewImageAdd`], each usable once, added
        /// after those it has.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<u64>,
    },
    /// Removing a thread's only comment removes the thread.
    #[serde(rename = "review_comment_delete")]
    #[command(Review)]
    ReviewCommentDelete {
        session: SessionId,
        thread: ThreadId,
        comment: u64,
    },
    /// Hold attachment `image` (PNG, JPEG or WebP) for a comment about to be
    /// written. One no comment claims is dropped as newer ones arrive.
    #[serde(rename = "review_image_add")]
    #[command(Review, attach(Fixed("image")))]
    ReviewImageAdd {
        session: SessionId,
    },
    /// An image's bytes, as the reply's payload.
    #[serde(rename = "review_image_get")]
    #[command(ServerQuery, payload)]
    ReviewImageGet {
        session: SessionId,
        image: u64,
    },
    /// Hand every unsent human comment on an open thread to the agent.
    #[serde(rename = "review_submit")]
    #[command(Review)]
    ReviewSubmit {
        session: SessionId,
    },
    /// An agent's heartbeat while it waits for comments: keeps it shown as
    /// listening and answers how many threads wait for it.
    #[serde(rename = "review_poll")]
    #[command(Review)]
    ReviewPoll {
        session: SessionId,
        agent: ReviewIdentity,
    },
    /// Read the threads waiting for `agent`: handed over and claimed by no
    /// other agent. Changes nothing but presence, so a second fetch before
    /// [`Command::ReviewAck`] returns the same comments.
    #[serde(rename = "review_fetch")]
    #[command(Review)]
    ReviewFetch {
        session: SessionId,
        agent: ReviewIdentity,
    },
    /// Mark exactly the comments of a fetched `batch` delivered once the agent
    /// has them, and claim their threads for it where nobody else holds them.
    /// Refused with `batch_stale`, changing nothing, when any of them was
    /// deleted, resolved or delivered since.
    #[serde(rename = "review_ack")]
    #[command(Review)]
    ReviewAck {
        session: SessionId,
        agent: ReviewIdentity,
        batch: String,
    },
    /// Take or renew a lease on each thread for `agent`; all or none. A thread
    /// another agent holds is refused with `thread_claimed`.
    #[serde(rename = "review_claim")]
    #[command(Review)]
    ReviewClaim {
        session: SessionId,
        agent: ReviewIdentity,
        threads: Vec<ThreadId>,
    },
    /// Give up `agent`'s own claims on the threads; another's are left alone.
    #[serde(rename = "review_release")]
    #[command(Review)]
    ReviewRelease {
        session: SessionId,
        agent: ReviewIdentity,
        threads: Vec<ThreadId>,
    },
    /// Say in one line what `agent` is doing, shown with it until it stops
    /// listening; absent or blank clears it.
    #[serde(rename = "review_status")]
    #[command(Review)]
    ReviewStatus {
        session: SessionId,
        agent: ReviewIdentity,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activity: Option<String>,
    },
    /// Draw the nudge on comment `comment` of `thread`, or on the thread's
    /// first comment that holds one, as the reply's PNG payload: the frame
    /// it was made on, and that frame with it, side by side. Changes
    /// nothing. The frame is the comment's moment, played as
    /// [`Command::ClipRender`] plays it, or the thread's pose; of the
    /// comment's version, or of its revision while the history keeps it.
    #[serde(rename = "review_nudge_render")]
    #[command(ServerQuery, payload)]
    ReviewNudgeRender {
        session: SessionId,
        thread: ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        comment: Option<u64>,
        /// In place of the comment's camera.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        camera: Option<Camera>,
        /// Of each frame; 512 by 512 when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<[u32; 2]>,
    },
    /// Write a review clip, or replace clip `clip` whole, its sound included.
    /// Attachment `sound`, when sent, is a WAV file of 16-bit or float PCM in
    /// one or two channels. Answers with the clip's Id and revision.
    #[serde(rename = "review_clip_put")]
    #[command(Review, attach(Optional("sound")))]
    ReviewClipPut {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clip: Option<u64>,
        title: String,
        /// Seconds per frame.
        timestep: f32,
        /// In frames.
        length: u32,
        #[serde(default)]
        lanes: Vec<ClipLane>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        camera: Vec<CameraKey>,
        author: ReviewAuthor,
        /// The version it was written for; [`ErrorCode::NoVersion`] unless
        /// the session has it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        /// As for [`Command::ReviewThreadAdd`]: the same author putting again
        /// under it gets the clip back and changes nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        /// Replacing `clip` without the attachment `sound` keeps its sound
        /// unless this is set.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_sound: bool,
    },
    /// A review clip as it is now, or as an earlier put left it.
    #[serde(rename = "review_clip_get")]
    #[command(ServerQuery)]
    ReviewClipGet {
        session: SessionId,
        clip: u64,
        /// An earlier revision the review still keeps, such as the one a
        /// comment was made on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
    },
    /// Every review clip, oldest first.
    #[serde(rename = "review_clip_list")]
    #[command(ServerQuery)]
    ReviewClipList {
        session: SessionId,
    },
    /// Comments made at its moments keep naming it.
    #[serde(rename = "review_clip_remove")]
    #[command(Review)]
    ReviewClipRemove {
        session: SessionId,
        clip: u64,
    },
    /// A review clip's sound, its WAV file as the reply's payload.
    #[serde(rename = "review_clip_sound_get")]
    #[command(ServerQuery, payload)]
    ReviewClipSoundGet {
        session: SessionId,
        clip: u64,
    },
    /// Write review clips from the clip library, as `recipe` says, made from
    /// the version's model, or the live one when the session has no
    /// version. The same author making the same clip for the same version
    /// again gets it back and writes nothing. Attachment `sound` is a WAV
    /// file, as for [`Command::ReviewClipPut`], for a talk or use recipe.
    #[serde(rename = "review_clip_make")]
    #[command(Review, attach(Optional("sound")))]
    ReviewClipMake {
        session: SessionId,
        recipe: ClipRecipe,
        author: ReviewAuthor,
        /// The version the clips are for: the newest when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u64>,
        /// Write nothing; answer with what would be written.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        dry_run: bool,
    },
    /// Put each of `clips` again for `version`, in its place: its Id, name,
    /// sound and the clip it replays are kept, and its camera is framed
    /// again on what it framed, as `version`'s model has it. A standard
    /// clip as the clip library made it is made again from `version`'s
    /// model; any other keeps its lanes.
    #[serde(rename = "review_clip_move")]
    #[command(Review)]
    ReviewClipMove {
        session: SessionId,
        clips: Vec<u64>,
        version: u64,
    },
    /// The session's brief, if it has one: the art and the person's words.
    #[serde(rename = "brief_get")]
    #[command(ServerQuery)]
    BriefGet {
        session: SessionId,
    },
    /// Change the session's brief, kept with its review and never in the
    /// model; each absent field is left as it is. `art` names the character
    /// job's `drawing` or `layers/`, at `art_version`, else the current one.
    #[serde(rename = "brief_set")]
    #[command(Review)]
    BriefSet {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        art: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        art_version: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        words: Option<String>,
    },
    /// Draw review clip `clip`, or the model's own `animation`, as the
    /// reply's PNG payload: one frame, or a review sheet. The clip plays from
    /// its start on the fixed 60 Hz clock, with its sound's lip sync, so a
    /// time always draws the same frame.
    #[serde(rename = "clip_render")]
    #[command(ServerQuery, payload)]
    ClipRender {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clip: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        animation: Option<String>,
        frames: ClipFrames,
        /// Draw this saved version's model rather than the live one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u64>,
        /// Draw the model as it was at this revision, which the session's
        /// history still keeps, rather than the live one; not with
        /// `version`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
        /// In place of the clip's own camera. With neither, each frame is
        /// framed on what the clip's first frame draws.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        camera: Option<Camera>,
        /// Of each frame; 512 by 512 when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<[u32; 2]>,
        /// Frames per row of a review sheet; about square when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<u32>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        transparent: bool,
        /// Draw this earlier revision of the review clip, which the review
        /// still keeps, rather than its latest.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clip_revision: Option<u64>,
        /// Frame each frame on what this humanoid zone (`head`, `full_body`
        /// or an author's own key) draws at the clip's first frame, in
        /// place of the clip's camera; not with `camera`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        focus: Option<String>,
        /// Hold motion responses still, so a frame shows the pose the lanes
        /// set without the lag and sway that follow it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        still: bool,
        /// Write each cell's time in its top-left corner. The label covers
        /// the corner's pixels and nothing else.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        labels: bool,
        /// Draw the same moments on this saved version too, a row each,
        /// each row labelled with what it draws; not with `columns`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        beside: Option<u64>,
        /// Draw only these parts, as a preview's `keep` names them; masks
        /// still clip them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep: Option<Vec<NodeId>>,
    },

    /// Keep the session's model as it is now as the next numbered version.
    /// Moves no revision; it is kept in the session's project with the model.
    #[serde(rename = "version_save")]
    #[command(Version)]
    VersionSave {
        session: SessionId,
        /// One line each; blank is absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        author: ReviewAuthor,
        /// As for [`Command::ReviewThreadAdd`]: the same author saving again
        /// under it with the same label and summary gets the version it saved
        /// back and saves nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
    },
    /// The session's versions, oldest first.
    #[serde(rename = "version_list")]
    #[command(ServerQuery)]
    VersionList {
        session: SessionId,
    },
    /// One version's `.clm`, byte for byte as it was saved, as the reply's
    /// payload.
    #[serde(rename = "version_get")]
    #[command(ServerQuery, payload)]
    VersionGet {
        session: SessionId,
        version: u64,
    },
    /// Replace the session's model with a version's, as one undoable edit.
    #[serde(rename = "version_restore")]
    #[command(Edit)]
    VersionRestore {
        session: SessionId,
        version: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_rev: Option<u64>,
    },
    /// A read-only session holding a version's model, for looking at it
    /// beside the live one; every edit to it is [`ErrorCode::ReadOnly`]. One
    /// already open on the same version is answered again. It closes with
    /// the session it came from.
    #[serde(rename = "version_open")]
    #[command(Edit)]
    VersionOpen {
        session: SessionId,
        version: u64,
    },
    /// What changed from one of the session's models to another, item by
    /// item, as `catchlight-cli diff` compares two files, with the
    /// Project's tuning controls.
    #[serde(rename = "model_diff")]
    #[command(ServerQuery)]
    ModelDiff {
        session: SessionId,
        from: ModelAt,
        /// The live model when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<ModelAt>,
    },
    /// Mark `version` as the one the person accepts, or with none clear the
    /// mark. Accepting is the person's call: an agent runs it only when the
    /// person asks. Kept with the versions; moves no revision.
    #[serde(rename = "version_accept")]
    #[command(Version)]
    VersionAccept {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u64>,
    },
    /// Mark `version` automatic, as a round saved again before it was
    /// presented: kept, but no round. Refused for the accepted version and
    /// for one a comment points at or offers.
    #[serde(rename = "version_supersede")]
    #[command(Version)]
    VersionSupersede {
        session: SessionId,
        version: u64,
    },
    /// Draw the rest pose at the drawing's size and count the character's
    /// pixels that differ from it, grouped by the part that draws them.
    /// Against the character job's drawing, or with `image` against
    /// attachment `image`, a PNG laid over `rect` of the world. With
    /// `sheet`, the payload is a PNG of the drawing, the rest pose and where
    /// they differ, side by side.
    #[serde(rename = "check_rest")]
    #[command(ServerQuery, attach(Optional("image")), payload)]
    CheckRest {
        session: SessionId,
        /// Check this saved version's model rather than the live one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        image: bool,
        /// Where `image` lies: `[x, y, width, height]` of its bottom-left
        /// corner and size in world units. Without it, one pixel is one unit
        /// and its centre is the world's origin, as the auto-rig places a
        /// drawing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rect: Option<[f32; 4]>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        sheet: bool,
    },
    /// Find gaps, tears and detached pieces in every frame of review clip
    /// `clip` or the model's `animation`, played on the fixed 60 Hz clock,
    /// or with neither in each of the standard poses. With `sheet`, the
    /// payload is a review sheet of the problems, each boxed at its frame.
    #[serde(rename = "check_seams")]
    #[command(ServerQuery, payload)]
    CheckSeams {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clip: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        animation: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        sheet: bool,
    },
    /// Find parts that jitter, motion responses that never settle and parts
    /// that jump over review clip `clip` or the model's `animation`, played
    /// on the fixed clock and held at its end until it should be still.
    #[serde(rename = "check_motion")]
    #[command(ServerQuery, payload)]
    CheckMotion {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clip: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        animation: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        sheet: bool,
    },
    /// Every check: the rest pose, seams over the standard poses and each
    /// clip, and motion over each clip. With `version`, what it finds is
    /// kept beside that version, replacing what was kept, and the person's
    /// round card shows it. Without `clips`, the review clips written for
    /// `version`.
    #[serde(rename = "check_all")]
    #[command(Version, attach(Optional("image")), payload)]
    CheckAll {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        clips: Vec<u64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        animations: Vec<String>,
        /// As for [`Command::CheckRest`].
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        image: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rect: Option<[f32; 4]>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        sheet: bool,
    },
    /// What [`Command::CheckAll`] last kept beside `version`, if it ran.
    #[serde(rename = "check_get")]
    #[command(ServerQuery)]
    CheckGet {
        session: SessionId,
        version: u64,
    },
    /// The stages of the long command running on the session, such as a
    /// rig or [`Command::CheckAll`], so far, or of the last one; read from
    /// another connection while it runs.
    #[serde(rename = "progress_get")]
    #[command(ServerQuery)]
    ProgressGet {
        session: SessionId,
    },
}
}

/// What a check that draws no sheet carries: the image it may be sent.
const CHECK_IMAGE: CommandBytes = CommandBytes {
    attachments: &[Attachment::Optional("image")],
    payload: false,
};

/// What applying a [`Command`] does to the model it addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    /// Changes the model or which sessions exist; the only kind that moves `rev`.
    Edit,
    /// Publishes shared view state (pose, camera, selection); changes no model.
    Presence,
    /// Changes the session's review threads; changes no model.
    Review,
    /// Changes the session's saved versions; changes no model.
    Version,
    /// A pure function of the model, so a replica answers it locally.
    ReplicaQuery,
    /// Needs the editor's sessions, store or renderer. `manifest_export` is here
    /// because what it writes lands in the store, not the session.
    ServerQuery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attachment {
    Fixed(&'static str),
    /// `<family>:<suffix>`, any number; the command checks the suffixes.
    Family(&'static str),
    /// Exactly this name, needed or not as the command's own fields decide.
    Optional(&'static str),
}

impl Attachment {
    #[must_use]
    pub fn admits(&self, name: &str) -> bool {
        match self {
            Self::Fixed(fixed) | Self::Optional(fixed) => name == *fixed,
            Self::Family(family) => name
                .strip_prefix(family)
                .and_then(|rest| rest.strip_prefix(':'))
                .is_some_and(|suffix| !suffix.is_empty()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandBytes {
    pub attachments: &'static [Attachment],
    pub payload: bool,
}

impl Command {
    /// What bytes *this* command carries. Differs from [`Command::bytes`] only
    /// for an [`Attachment::Optional`], such as an `extension_set` of JSON,
    /// and a `tuning_preview` that asks for no render.
    #[must_use]
    pub fn carries_bytes(&self) -> Option<&'static CommandBytes> {
        let carrying = match self {
            Self::SessionNew { source, .. } => source.is_some(),
            Self::ExtensionSet { value, .. } => matches!(
                value,
                ExtensionSet::Bytes | ExtensionSet::Maintained { value: None, .. }
            ),
            Self::TuningPreview { render, .. } => render.is_some(),
            Self::CharacterJobRepaint { preview, .. } => *preview,
            Self::CheckRest { image, sheet, .. } | Self::CheckAll { image, sheet, .. }
                if !sheet =>
            {
                return image.then_some(&CHECK_IMAGE);
            }
            Self::CheckSeams { sheet, .. } | Self::CheckMotion { sheet, .. } => *sheet,
            _ => true,
        };
        self.bytes().filter(|_| carrying)
    }

    /// Whether the request's [`EditStamp`] is kept with what this command
    /// does: an edit's in history, and the author of a character job's
    /// settings.
    #[must_use]
    pub const fn takes_stamp(&self) -> bool {
        matches!(self.kind(), CommandKind::Edit)
            || matches!(self, Self::CharacterJobSettingsSet { .. })
    }

    /// The session this command addresses; `None` for editor-level commands.
    #[must_use]
    pub const fn session(&self) -> Option<SessionId> {
        match self {
            Self::SessionNew { .. }
            | Self::SessionOpen { .. }
            | Self::SessionList
            | Self::ExpressionArtDraw { .. }
            | Self::ImageModelGet { .. }
            | Self::ImageModelSet { .. }
            | Self::PreferencesGet
            | Self::PreferencesSet { .. }
            | Self::PreferencesAdd { .. } => None,
            Self::CharacterJobGet { session }
            | Self::CharacterJobCreate { session, .. }
            | Self::CharacterJobSettingsSet { session, .. }
            | Self::CharacterJobRun { session, .. }
            | Self::CharacterJobCancel { session }
            | Self::CharacterJobFileSelect { session, .. }
            | Self::CharacterJobFileGive { session, .. }
            | Self::CharacterJobFileGet { session, .. }
            | Self::CharacterJobRepaint { session, .. }
            | Self::CharacterJobRig { session, .. } => Some(*session),
            Self::SessionClose { session, .. }
            | Self::ExportClm { session, .. }
            | Self::EditApply { session, .. }
            | Self::EditValidate { session, .. }
            | Self::BindingCellsGet { session, .. }
            | Self::BindingCellsSet { session, .. }
            | Self::BindingCellsUnset { session, .. }
            | Self::MeshGet { session, .. }
            | Self::ModelGet { session, .. }
            | Self::GeometryGet { session, .. }
            | Self::SessionFork { session, .. }
            | Self::ModelExport { session, .. }
            | Self::Save { session, .. }
            | Self::ExportManifest { session, .. }
            | Self::Status { session }
            | Self::Check { session }
            | Self::NodeTree { session }
            | Self::NodeInfo { session, .. }
            | Self::NodeAdd { session, .. }
            | Self::NodeSet { session, .. }
            | Self::NodeReparent { session, .. }
            | Self::NodeReorder { session, .. }
            | Self::NodeDuplicate { session, .. }
            | Self::RenameId { session, .. }
            | Self::MaskAdd { session, .. }
            | Self::MaskDelete { session, .. }
            | Self::MotionResponseSet { session, .. }
            | Self::NodeDelete { session, .. }
            | Self::TextureAdd { session, .. }
            | Self::TextureList { session }
            | Self::TextureGet { session, .. }
            | Self::ParamAdd { session, .. }
            | Self::ParamList { session }
            | Self::ParamSet { session, .. }
            | Self::ParamDelete { session, .. }
            | Self::BindingKeyInsert { session, .. }
            | Self::BindingKeyDelete { session, .. }
            | Self::BindingKeyMove { session, .. }
            | Self::BindingAdd { session, .. }
            | Self::BindingDelete { session, .. }
            | Self::BindingInterpolationSet { session, .. }
            | Self::BindingList { session, .. }
            | Self::MeshSet { session, .. }
            | Self::MeshAuto { session, .. }
            | Self::SlotAdd { session, .. }
            | Self::SlotFill { session, .. }
            | Self::SlotClear { session, .. }
            | Self::SlotDelete { session, .. }
            | Self::Slots { session, .. }
            | Self::Welds { session }
            | Self::WeldSet { session, .. }
            | Self::WeldDelete { session, .. }
            | Self::Undo { session, .. }
            | Self::Redo { session, .. }
            | Self::EditGoto { session, .. }
            | Self::EditHistoryGet { session, .. }
            | Self::PresenceSet { session, .. }
            | Self::PresenceGet { session }
            | Self::Preview { session, .. }
            | Self::ImportJson { session, .. }
            | Self::ExtensionSet { session, .. }
            | Self::ExtensionDelete { session, .. }
            | Self::Extensions { session }
            | Self::ExtensionGet { session, .. }
            | Self::ExtensionWarnings { session }
            | Self::TuningGet { session, .. }
            | Self::TuningUpdate { session, .. }
            | Self::TuningPreview { session, .. }
            | Self::HumanoidMap { session, .. }
            | Self::HumanoidUnmap { session, .. }
            | Self::HumanoidMarkZone { session, .. }
            | Self::HumanoidUnmarkZone { session, .. }
            | Self::HumanoidMarkLandmark { session, .. }
            | Self::HumanoidUnmarkLandmark { session, .. }
            | Self::ScenePanel { session, .. }
            | Self::SceneApply { session, .. }
            | Self::SceneAsset { session, .. }
            | Self::SceneGet { session }
            | Self::SceneSet { session, .. }
            | Self::CastGet { session }
            | Self::CastUpdate { session, .. }
            | Self::HumanoidGet { session }
            | Self::ExpressionSet { session, .. }
            | Self::ExpressionDelete { session, .. }
            | Self::ExpressionList { session }
            | Self::VisemeAddStandard { session, .. }
            | Self::ClipList { session }
            | Self::ClipSet { session, .. }
            | Self::ClipRemove { session, .. }
            | Self::ReviewGet { session }
            | Self::ReviewThreadAdd { session, .. }
            | Self::ReviewThreadSet { session, .. }
            | Self::ReviewThreadDelete { session, .. }
            | Self::ReviewCommentAdd { session, .. }
            | Self::ReviewCommentEdit { session, .. }
            | Self::ReviewCommentDelete { session, .. }
            | Self::ReviewImageAdd { session }
            | Self::ReviewImageGet { session, .. }
            | Self::ReviewSubmit { session }
            | Self::ReviewPoll { session, .. }
            | Self::ReviewFetch { session, .. }
            | Self::ReviewAck { session, .. }
            | Self::ReviewClaim { session, .. }
            | Self::ReviewRelease { session, .. }
            | Self::ReviewStatus { session, .. }
            | Self::ReviewNudgeRender { session, .. }
            | Self::ReviewClipPut { session, .. }
            | Self::ReviewClipGet { session, .. }
            | Self::ReviewClipList { session }
            | Self::ReviewClipRemove { session, .. }
            | Self::ReviewClipSoundGet { session, .. }
            | Self::ReviewClipMake { session, .. }
            | Self::ReviewClipMove { session, .. }
            | Self::BriefGet { session }
            | Self::BriefSet { session, .. }
            | Self::ClipRender { session, .. }
            | Self::VersionSave { session, .. }
            | Self::VersionList { session }
            | Self::VersionGet { session, .. }
            | Self::VersionRestore { session, .. }
            | Self::VersionOpen { session, .. }
            | Self::ModelDiff { session, .. }
            | Self::VersionAccept { session, .. }
            | Self::VersionSupersede { session, .. }
            | Self::CheckRest { session, .. }
            | Self::CheckSeams { session, .. }
            | Self::CheckMotion { session, .. }
            | Self::CheckAll { session, .. }
            | Self::CheckGet { session, .. }
            | Self::ProgressGet { session } => Some(*session),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum GeometryField {
    Rest,
    Local,
    World,
    Uvs,
    Triangles,
}

/// How an export stores the model's textures. The model itself keeps its own.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ExportTextures {
    /// As the model holds them.
    #[default]
    Original,
    /// PNG and TGA textures as WebP: lossless for characters, and lossy at
    /// [`DEFAULT_WEBP_QUALITY`] for a scene's background and foreground. A
    /// model without a scene is all character.
    WebpAuto,
    /// PNG and TGA textures as lossless WebP.
    WebpLossless,
    /// PNG and TGA textures as lossy WebP at `quality`, 1 to 100. Alpha stays
    /// exact.
    Webp { quality: u8 },
}

/// The quality [`ExportTextures::WebpAuto`] stores a scene's background and
/// foreground at.
pub const DEFAULT_WEBP_QUALITY: u8 = 90;

impl ExportTextures {
    #[must_use]
    pub const fn is_original(&self) -> bool {
        matches!(self, Self::Original)
    }
}

const fn one() -> f32 {
    1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str) -> NodeId {
        NodeId::new(id).expect("valid id")
    }

    #[test]
    fn a_command_finds_its_own_bytes_in_the_table() {
        for (tag, _) in COMMAND_BYTES {
            assert!(
                COMMAND_KINDS.iter().any(|(known, _)| known == tag),
                "{tag} carries bytes but is not a command",
            );
        }
        let texture_add = Command::TextureAdd {
            session: SessionId(1),
            node: node("face"),
            encoding: TextureEncoding::Png,
            texture: None,
        };
        let bytes = texture_add.bytes().expect("texture_add carries bytes");
        assert_eq!(bytes.attachments, &[Attachment::Fixed("texture")]);
        assert!(!bytes.payload);
        assert!(Command::SessionList.bytes().is_none());
    }

    #[test]
    fn a_family_admits_its_own_suffixes_and_nothing_else() {
        let family = Attachment::Family("texture");
        assert!(family.admits("texture:images/face.png"));
        assert!(!family.admits("texture"), "a family needs a suffix");
        assert!(!family.admits("texture:"), "and not an empty one");
        assert!(!family.admits("textures:face"));
        assert!(Attachment::Fixed("model").admits("model"));
        assert!(!Attachment::Fixed("model").admits("model:one"));
    }

    #[test]
    fn an_export_that_asks_for_nothing_new_reads_and_writes_as_before() {
        for request in [
            r#"{"cmd":"clm_export","session":1,"path":"out.clm"}"#,
            r#"{"cmd":"model_export","session":1,"if_rev":2}"#,
        ] {
            let command: Command = serde_json::from_str(request).unwrap();
            assert!(matches!(
                command,
                Command::ExportClm {
                    textures: ExportTextures::Original,
                    version: None,
                    ..
                } | Command::ModelExport {
                    textures: ExportTextures::Original,
                    ..
                }
            ));
            assert_eq!(serde_json::to_string(&command).unwrap(), request);
        }
        for (sent, want) in [
            (r#"{"kind":"webp_auto"}"#, ExportTextures::WebpAuto),
            (
                r#"{"kind":"webp","quality":80}"#,
                ExportTextures::Webp { quality: 80 },
            ),
        ] {
            let request = format!(
                r#"{{"cmd":"clm_export","session":1,"path":"out.clm","textures":{sent},"version":3}}"#
            );
            let command: Command = serde_json::from_str(&request).unwrap();
            assert!(matches!(
                command,
                Command::ExportClm { textures, version: Some(3), .. } if textures == want
            ));
            assert_eq!(serde_json::to_string(&command).unwrap(), request);
        }
    }

    #[test]
    fn a_read_that_needs_the_editor_is_not_a_replica_query() {
        let session = SessionId(1);
        assert_eq!(
            Command::NodeTree { session }.kind(),
            CommandKind::ReplicaQuery
        );
        assert_eq!(Command::Status { session }.kind(), CommandKind::ServerQuery);
        assert_eq!(
            Command::PresenceGet { session }.kind(),
            CommandKind::ServerQuery
        );
        assert!(
            serde_json::from_str::<Command>(
                r#"{"cmd":"scratch_deform","session":1,"node":"hair","offsets":[]}"#
            )
            .is_err()
        );
    }

    #[test]
    fn a_command_names_the_session_it_addresses() {
        assert_eq!(
            Command::Undo {
                session: SessionId(5),
                if_rev: 0,
            }
            .session(),
            Some(SessionId(5))
        );
        assert_eq!(Command::SessionList.session(), None);
        assert_eq!(
            Command::SessionOpen {
                path: "m.clm".into(),
                unlocked: false,
            }
            .session(),
            None
        );
    }

    #[test]
    fn image_commands_without_a_service_are_openais() {
        let get: Command = serde_json::from_str(r#"{"cmd":"image_model_get"}"#).unwrap();
        assert!(matches!(get, Command::ImageModelGet { service: None }));
        let set: Command =
            serde_json::from_str(r#"{"cmd":"image_model_set","remove_key":false}"#).unwrap();
        assert!(matches!(set, Command::ImageModelSet { service: None, .. }));
        let draw = Command::ExpressionArtDraw {
            art: ExpressionArtKind::ClosedEyes,
            service: Some(ImageService::Gemini),
        };
        assert_eq!(
            serde_json::to_string(&draw).unwrap(),
            r#"{"cmd":"expression_art_draw","art":"closed_eyes","service":"gemini"}"#
        );
        assert_eq!(
            serde_json::to_string(&ImageService::OpenAi).unwrap(),
            r#""openai""#
        );
    }
}
