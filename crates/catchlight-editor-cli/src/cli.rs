//! The command line: global flags, the top-level commands and their help.

use std::path::PathBuf;

use anyhow::{Result, anyhow};
use catchlight_editor_protocol::{ModelAt, SessionId};
use clap::{Parser, Subcommand};

use crate::args::WebpArg;
use crate::commands::model::{GeometryArgs, StructureCmd};
use crate::commands::{
    binding::BindingCmd, deform::DeformCmd, mask::MaskCmd, mesh::MeshCmd, model::RenderArgs,
    node::NodeCmd, param::ParamCmd, presence::PresenceCmd, rename::RenameCmd, session::SessionCmd,
    slot::SlotCmd, texture::TextureCmd, tuning::TuningCmd, weld::WeldCmd,
};
use crate::{brief, character_job, extension, official, review, round, version};

#[derive(Subcommand)]
pub enum SceneCmd {
    Get,
    /// Inspect the editor controls for a selected subtree.
    Panel {
        #[arg(long)]
        selection: Option<catchlight_editor_protocol::NodeId>,
    },
    /// Apply a scene panel change from JSON.
    Apply {
        file: String,
        #[arg(long)]
        if_rev: u64,
    },
    /// Export a cast model at the revision from scene panel.
    Asset {
        model: String,
        #[arg(long)]
        if_rev: u64,
        #[arg(long)]
        out: String,
    },
    /// A layout JSON file or - for stdin. Use null to remove the layout.
    Set {
        file: String,
        #[arg(long)]
        if_rev: u64,
    },
}
#[derive(Subcommand)]
pub enum CastCmd {
    Get,
    /// A JSON object with id, action, `if_revision`, models and optional cast.
    Update {
        file: String,
    },
}

const ID_HELP: &str = "\
Nodes, params, textures and slots are named by their Id: one or more of
the characters [A-Za-z0-9_./-], starting with none of '.', '/' or '-'. An Id is
what the .clm file stores, so it means the same thing in every session that
opened that file, and `node tree` / `param list` / `texture list` print the ones
a model carries.";

const AGENT_HELP: &str = "\
Working with a running editor (a person may be watching the same session):
  1. `session list` shows what is open, including the person's models;
     `session use <id>` picks the one later commands target.
  2. Read before writing: `node tree`, `node info <id>`, `param list`, `check`.
  3. Add --json for machine-readable replies. A reply that changes the model
     carries the session's new `rev`; `--if-rev <rev>` refuses an edit if the
     model changed since that read, including edits the person made.
  4. `edit <file.json>` applies a JSON array of edits as one undo step;
     `request -` sends any protocol command from stdin. Say why with each
     edit: `--note \"<one line>\"` is kept in history beside your name.
  5. `preview --out view.png` renders the model as it is now, posed by
     `--param`, `--control`, `--expression` or `--viseme`, framed by
     `--camera`; `undo` reverts. `presence set --camera … --param …` shows
     the person a view, if they follow you.
  6. `review listen` returns at once; after it, each time the person sends
     comments from the editor, a notice arrives in your Claude Code, Codex
     or Antigravity session with the `review fetch` command to run. Do not
     wait or poll meanwhile. Exit 5: this harness cannot receive notices;
     run `review watch` in the background instead, which waits for them.
     A subagent waits with `watch` too: notices reach only the parent.
     `fetch` and `watch` print the comments, then acknowledge them and claim
     their threads for you. Exit 0: delivered, act on them; 3: `--timeout`
     passed; 4: they changed before the acknowledgment, fetch again; 1: they
     could not be saved, printed or acknowledged and stay pending. Change the
     model, answer each thread with `review reply <thread> -m <text>` (which
     ends your claim), then, unless you listen, watch again. Never resolve a
     thread: that is the person's call. `review worker status` shows who
     listens and any notice that failed.
  7. You are your harness session (`CATCHLIGHT_AGENT_SESSION` overrides it);
     `--name` is only what the person sees. `review claim <thread>...` holds
     threads for 60 minutes, renewed by claiming again, and refuses one
     another agent holds; `review release` lets go. After a failure, repeat a
     `reply` or `open` with the same `--key <k>`: it writes nothing twice.
  8. A comment may carry images. Pass `--attachments-dir <dir>` to `review
     watch`, `fetch` or `list`, and open every file it prints with a tool
     that shows you the image before you answer. Show your own evidence the
     same way: `preview --out after.png`, then
     `review reply <thread> -m <text> --attach after.png`.
  9. When a batch of review work is done, save a version and point the
     replies at it: `review reply <thread> -m <text> --save-version <label>`
     saves one and references it; `--version <n>` references one already
     saved. `version save -l <label>`, `version list`, `version export <n>
     --out <file>`, `version open <n>` (read-only) and `version restore <n>`
     (one undoable edit) do the rest. A version is not a revision: it is
     numbered per model and kept with it. `diff --from v3 [--to v4|r12]`
     says what changed since, against the live model by default.
 10. Show motion as a review clip: `review clip put <clip.json> --sound
     <voice.wav>` writes one the person plays on the character, and `clip
     render --clip <id> --frames 6 --out sheet.png` draws a review sheet of
     it to look at first. A comment names a moment (`--clip <id> --at <t>`)
     or a span (`--from <t> --to <t>`) of one, and a spot (`--spot x,y` or
     `--box x0,y0,x1,y1`). `review status <line>` says what you are on.
 11. Reviewing for the person, write as them with `--human`: `review open
     --human --pose <file>` keeps the pose with the thread; `send`,
     `resolve` and `reopen` are theirs.
Edits appear in the person's editor as they land. A running Editor is found
through the connection file it writes; --server/--token name one explicitly.";

#[derive(Parser)]
#[command(
    name = "catchlight-editor-cli",
    version,
    about = "Drive a running Catchlight editor's session",
    after_long_help = format!("{ID_HELP}\n\n{AGENT_HELP}")
)]
pub struct Cli {
    /// Print the raw reply JSON instead of a friendly summary: the result
    /// is under `body`.
    #[arg(long, global = true)]
    pub(crate) json: bool,
    /// Print only this field of the `--json` reply, such as `body.node`.
    #[arg(long, global = true, value_name = "PATH")]
    pub(crate) get: Option<String>,
    /// Target session id (defaults to the remembered current session).
    #[arg(long, global = true)]
    pub(crate) session: Option<u64>,
    /// Expected revision for guarded edits and composed read/write operations.
    #[arg(long, global = true)]
    pub(crate) if_rev: Option<u64>,
    /// One line on why, kept with each edit this command makes and shown
    /// to the person beside your name, e.g. `--note "calmer hair sway"`.
    #[arg(long, global = true, value_name = "WHY")]
    pub(crate) note: Option<String>,
    /// The editor's HTTP door, e.g. <http://127.0.0.1:7323>.
    #[arg(long, global = true, env = "CATCHLIGHT_EDITOR_URL")]
    pub(crate) server: Option<String>,
    /// Bearer token for --server; read from the connection file when omitted.
    #[arg(
        long,
        global = true,
        env = "CATCHLIGHT_EDITOR_TOKEN",
        hide_env_values = true
    )]
    pub(crate) token: Option<String>,
    /// A Unix socket to use instead of the default one.
    #[arg(long, global = true)]
    pub(crate) socket: Option<PathBuf>,
    /// Why no session is targeted when `session use` remembered one that
    /// has been closed since.
    #[arg(skip)]
    pub(crate) closed: Option<String>,
    #[command(subcommand)]
    pub(crate) cmd: Cmd,
}

// Building the whole tree eagerly overflows the Windows main stack in debug
// builds. With deferred commands, doc comments on flattened Args structs
// override the variant's help, so keep the descriptions on the variants.
#[derive(Subcommand)]
#[command(defer = true)]
pub enum Cmd {
    /// Print how to author a character in the Editor: an index, or one of
    /// its topics. Agents: start here.
    Guide {
        /// A topic the index names, such as `author`; the index without one.
        topic: Option<String>,
        /// With `scripts`: write the scripts into this folder, replacing
        /// files of the same name.
        #[arg(long, value_name = "DIR")]
        write: Option<PathBuf>,
    },
    /// Send any typed protocol command from JSON; use `-` for stdin.
    Request {
        file: String,
        /// Attach local bytes as NAME=PATH (repeatable).
        #[arg(long = "attachment")]
        attachments: Vec<String>,
        /// File for a binary reply, such as `model_export` or `preview_render`.
        #[arg(long)]
        out: Option<String>,
    },
    /// Apply an atomic JSON array of `EditOp` values, or validate it only.
    Edit {
        file: String,
        #[arg(long)]
        validate: bool,
    },
    /// Inspect retained branches and activation revisions.
    History,
    /// Navigate to a retained creation or activation revision.
    Goto { revision: u64 },
    /// What changed between two of the session's models, in a few plain
    /// lines; `--json` gives every item with its fields before and after.
    Diff {
        /// `v3` a saved version, `r12` a revision `history` lists, or `live`.
        #[arg(long, value_parser = crate::args::parse_model_at, value_name = "vN|rN|live")]
        from: ModelAt,
        /// As `--from`; the live model when absent.
        #[arg(long, value_parser = crate::args::parse_model_at, value_name = "vN|rN|live")]
        to: Option<ModelAt>,
    },
    /// Write the model as a `.clm`, the file a player loads. The session
    /// stays where it is kept.
    Export {
        out: String,
        #[command(flatten)]
        webp: WebpArg,
    },
    /// Have the editor write the model as a `.clm` at PATH itself, where its
    /// store reaches, as the Editor's Export does; `export` sends the bytes
    /// here instead.
    ExportClm {
        path: String,
        #[command(flatten)]
        webp: WebpArg,
        /// Write this saved version instead of the live model.
        #[arg(long, value_name = "N")]
        version: Option<u64>,
    },
    /// The model's structure: what a `.clm` holds but the texture bytes.
    Structure {
        #[command(subcommand)]
        action: StructureCmd,
    },
    /// Read nodes' geometry at a pose: rest, local and world vertices, UVs
    /// and triangles.
    Geometry(GeometryArgs),
    /// Session lifecycle.
    Session {
        #[command(subcommand)]
        action: SessionCmd,
    },
    /// Keep the session in a `.clp` project at PATH, saved from then on as
    /// it is edited. With no path, wait until every edit is in its project.
    Save { path: Option<String> },
    /// Export the editable JSON manifest + textures next to `path`.
    ExportManifest { path: String },
    /// Print a one-line summary of the session.
    Status,
    /// List model problems (untextured parts, bad meshes, unfilled vertex
    /// slots, …). `check rest|seams|motion|all` instead check how the model
    /// looks and moves, as a person reviewing it would.
    Check {
        #[command(subcommand)]
        what: Option<crate::checks::CheckCmd>,
    },
    /// Node tree operations.
    Node {
        #[command(subcommand)]
        action: NodeCmd,
    },
    /// Change a node's, param's or texture's Id. Breaking for addons.
    Rename {
        #[command(subcommand)]
        action: RenameCmd,
    },
    /// Texture operations.
    Texture {
        #[command(subcommand)]
        action: TextureCmd,
    },
    /// Param operations.
    Param {
        #[command(subcommand)]
        action: ParamCmd,
    },
    /// Scalar binding operations (param drives a node's transform/opacity/…).
    Binding {
        #[command(subcommand)]
        action: BindingCmd,
    },
    /// Mask-source list operations on a Part/Composite.
    Mask {
        #[command(subcommand)]
        action: MaskCmd,
    },
    /// Mesh operations on a Part/MeshGroup.
    Mesh {
        #[command(subcommand)]
        action: MeshCmd,
    },
    /// Vertex slots: handles on a part's vertices, for welds and motion responses.
    Slot {
        #[command(subcommand)]
        action: SlotCmd,
    },
    /// Welds: pair two parts, vertex slot by vertex slot.
    Weld {
        #[command(subcommand)]
        action: WeldCmd,
    },
    /// Author exact deform offsets; affine input is evaluated around the rest
    /// mesh origin, independent of the posed model.
    Deform {
        #[command(subcommand)]
        action: DeformCmd,
    },
    /// Undo the last edit on the session.
    Undo,
    /// Redo the last undone edit.
    Redo,
    /// Shared view state (pose, camera, selection) — a separate path from
    /// the model.
    Presence {
        #[command(subcommand)]
        action: PresenceCmd,
    },
    /// Review threads: comments the person leaves on the model for an agent,
    /// and the review clips an agent shows its work in.
    Review(review::ReviewArgs),
    /// Saved versions: numbered snapshots of the model to compare, restore or
    /// point a reply at.
    Version(version::VersionArgs),
    /// A round in two commands: `prepare` saves the version, writes its
    /// clips, checks them and draws their sheets; `present` posts the
    /// round's comment and the replies, and sets the status line.
    Round {
        #[command(subcommand)]
        action: round::RoundCmd,
    },
    /// The session's brief: the art the person handed over and their words.
    /// Read it at the start of work on a character.
    Brief(brief::BriefArgs),
    /// How much the person used the Editor's manual mode, as it counted on
    /// this computer. Read it only when asked.
    Usage {
        #[command(subcommand)]
        action: crate::usage::UsageCmd,
    },
    /// The person's design preferences, kept in their configuration folder
    /// and in no project. Read them at the start of every character.
    Preferences {
        #[command(subcommand)]
        action: brief::PreferencesCmd,
    },
    /// The session's character job: a new character made from a drawing or
    /// layers by paid image models, then rigged into its model.
    #[command(alias = "job")]
    CharacterJob {
        #[command(subcommand)]
        action: character_job::JobCmd,
    },
    /// Vendor data the model carries under its own key, and every
    /// extension's warnings.
    Extension {
        #[command(subcommand)]
        action: extension::ExtensionCmd,
    },
    /// Inspect or replace the model scene layout.
    Scene {
        #[command(subcommand)]
        action: SceneCmd,
    },
    /// Inspect or edit casts in the current Project.
    Cast {
        #[command(subcommand)]
        action: CastCmd,
    },
    /// The control mappings of `catchlight.humanoid`.
    Humanoid {
        #[command(subcommand)]
        action: official::HumanoidCmd,
    },
    /// The named expressions of `catchlight.expressions`.
    Expression {
        #[command(subcommand)]
        action: official::ExpressionCmd,
    },
    /// The visemes of `catchlight.expressions`, kept beside its expressions.
    Viseme {
        #[command(subcommand)]
        action: official::VisemeCmd,
    },
    /// The clips of `catchlight.animations`, and drawing clips to PNGs.
    Clip {
        #[command(subcommand)]
        action: official::ClipCmd,
    },
    /// The model's tuning controls, read as `catchlight-cli project tuning`
    /// reads them in a closed Project, and updated.
    Tuning {
        #[command(subcommand)]
        action: TuningCmd,
    },
    /// Render a preview to a PNG, as `catchlight-cli render` would; or the
    /// model beside the drawing or another version, whole or in close-up
    /// tiles; or a labelled sheet of poses.
    Preview {
        /// Where the PNG is written; tiles are written beside it.
        #[arg(long)]
        out: String,
        /// Draw this saved version's model rather than the live one.
        #[arg(long, value_name = "N")]
        version: Option<u64>,
        #[command(flatten)]
        render: RenderArgs,
        #[command(flatten)]
        sheet: crate::preview::SheetArgs,
    },
}

/// `--session`, else the remembered session of the editor this reached.
pub fn resolve_session(cli: &Cli) -> Result<SessionId> {
    cli.session.map(SessionId).ok_or_else(|| match &cli.closed {
        Some(closed) => anyhow!("{closed}"),
        None => anyhow!(
            "no session selected; pass --session <id> or run `session use <id>` / `session new`"
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn the_cli_definition_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn a_leading_dash_is_not_an_id() {
        assert!(ID_HELP.contains("[A-Za-z0-9_./-]"));
        assert!(ID_HELP.contains("starting with none of '.', '/' or '-'"));

        let Err(err) =
            Cli::try_parse_from(["cli", "--session", "1", "node", "delete", "--", "-hat"])
        else {
            panic!("a leading dash is not an id");
        };
        assert!(err.to_string().contains("'-'"), "{err}");
    }

    #[test]
    fn a_diff_names_each_side_as_a_version_a_revision_or_live() {
        let sides = |args: &[&str]| match Cli::try_parse_from(args).map(|cli| cli.cmd) {
            Ok(Cmd::Diff { from, to }) => Ok((from, to)),
            Ok(_) => panic!("not a diff"),
            Err(err) => Err(err.to_string()),
        };
        assert_eq!(
            sides(&["cli", "diff", "--from", "v3"]),
            Ok((ModelAt::Version { version: 3 }, None))
        );
        assert_eq!(
            sides(&["cli", "diff", "--from", "r12", "--to", "v4"]),
            Ok((
                ModelAt::Revision { revision: 12 },
                Some(ModelAt::Version { version: 4 })
            ))
        );
        assert_eq!(
            sides(&["cli", "diff", "--from", "live", "--to", "r0"]),
            Ok((ModelAt::Live, Some(ModelAt::Revision { revision: 0 })))
        );
        for bad in ["3", "v", "x3", "v-1", "rr2", "Live"] {
            let err = sides(&["cli", "diff", "--from", bad]).unwrap_err();
            assert!(err.contains("vN (a version)"), "{bad}: {err}");
        }
        assert!(sides(&["cli", "diff"]).is_err(), "--from is required");
    }

    #[test]
    fn a_note_goes_before_or_after_any_command() {
        for args in [
            &["cli", "--note", "calmer hair", "param", "delete", "sway"][..],
            &["cli", "param", "delete", "sway", "--note", "calmer hair"],
            &["cli", "edit", "batch.json", "--note", "calmer hair"],
            &["cli", "param", "add", "Smile", "--note", "calmer hair"],
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert_eq!(cli.note.as_deref(), Some("calmer hair"), "{args:?}");
        }
    }

    #[test]
    fn an_id_outside_the_charset_is_refused_before_the_socket() {
        let Err(err) = Cli::try_parse_from(["cli", "--session", "1", "node", "delete", "a b"])
        else {
            panic!("a space is not an id");
        };
        assert!(err.to_string().contains("invalid byte"), "{err}");
    }
}
