//! `catchlight-cli` — argument parsing, printing and exit statuses over [`catchlight_cli`].

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use catchlight_cli::render::execute::Cancellation;
use catchlight_cli::{
    EXIT_DIFFERS, EXIT_ERROR, Error, clip, diff, expression, extension, fragment, humanoid,
    migrate, poses, print_json, project, render, storage,
};
use catchlight_extension_animations::Animations;
use catchlight_extension_expressions::{Expressions, Group};
use catchlight_extension_humanoid::Humanoid;
use clap::{Parser, Subcommand};

const AFTER_HELP: &str = "\
Ids:
  A node, param or texture id is a non-empty string of [A-Za-z0-9_./-] that
  starts with none of `.`, `/` or `-` — so an id is always safe to pass as a
  bare argument.

  Ids are case-sensitive, and the `/` a generated id carries (`head/part-3f9a`)
  is a reading aid, not a path.

Exit status:
  0    the command succeeded; for `diff`, the two files are identical
  1    `diff` only: the two files differ
  2    the command failed
  141  a reader closed the output pipe before the command finished writing";

#[derive(Parser)]
#[command(
    name = "catchlight-cli",
    about = "Inspect, render and convert .clm model and .clp project files",
    long_about = "Inspect, render and convert .clm model and .clp project files.\n\nChanges \
                  to a character go through the Editor, with `catchlight-editor-cli`.\n\nNo \
                  command but `render` decodes an image: texture bytes are carried through as \
                  they are, so the others are cheap on a model of any size. `render` is the one \
                  command that needs a GPU: it draws the model and prints the render list it \
                  drew.",
    after_help = AFTER_HELP,
    after_long_help = AFTER_HELP
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Rewrite a model saved in an older format at the current one.
    ///
    /// Prints as warnings what the older format held that this one does not.
    /// A file already at the current format is left as it is.
    Migrate {
        /// The .clm to migrate.
        file: PathBuf,
        /// Write here instead of over the input.
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Cut subtrees out as an addon.
    Extract {
        /// The .clm to cut from.
        file: PathBuf,
        /// The node ids to cut, with their subtrees.
        #[arg(required = true)]
        ids: Vec<String>,
        /// Where to write the addon.
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Install an addon into a base model.
    Merge {
        /// The base model.
        base: PathBuf,
        /// The addon, which must be a fragment.
        addon: PathBuf,
        /// Where to write the merged model.
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Print what an addon needs from a base model, one requirement per line
    /// as kind, id, slot, field, owner, separated by tabs.
    Requirements {
        /// The addon .clm.
        addon: PathBuf,
        /// Print a JSON array instead.
        #[arg(long)]
        json: bool,
    },
    /// Compare two model files by id.
    Diff { a: PathBuf, b: PathBuf },
    /// Report encoded storage by section, texture, node and binding as JSON.
    /// No images are decoded. Element sizes use canonical serialization;
    /// `canonical_matches_input` says whether those bytes match the input exactly.
    /// Sizes within the structure are its CBOR before packing, and
    /// `canonical_structure` gives its size both ways.
    Storage { file: PathBuf },
    /// Read the vendor annotations a file carries.
    #[command(subcommand)]
    Extension(ExtensionCmd),
    /// Dump every key pose of the rig to a CBOR file: the rest pose in full
    /// and every other as a sparse diff against it.
    Poses {
        /// The .clm to read.
        file: PathBuf,
        /// Where to write the CBOR.
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Inspect a scene layout without decoding textures.
    #[command(subcommand)]
    Scene(SceneCmd),
    /// Read how the model maps the standard humanoid controls onto its
    /// params, and the zones and landmarks it marks.
    #[command(subcommand)]
    Humanoid(HumanoidCmd),
    /// Read the model's expressions, such as emotions, by the controls and
    /// params they set.
    #[command(subcommand)]
    Expression(ExpressionCmd),
    /// Read the model's visemes, the mouth shapes of speech, by the controls
    /// and params they set. Visemes play over expressions.
    #[command(subcommand)]
    Viseme(VisemeCmd),
    /// Read clips: named, timed keyframes on params, humanoid controls,
    /// expressions and visemes.
    #[command(subcommand)]
    Clip(ClipCmd),
    /// Make, read, export and clean a .clp Project file, the workspace the
    /// Editor authors a model in.
    #[command(subcommand)]
    Project(ProjectCmd),
    /// Render to a PNG, inspect a render plan, or discover its JSON schema.
    Render(render::args::RenderArgs),
    /// Inspect overall and per-Part evaluated world bounds without a GPU.
    Bounds(render::args::BoundsArgs),
}

#[derive(Subcommand)]
enum ProjectCmd {
    /// List cast IDs, revisions and their current placements.
    Casts { project: PathBuf },
    /// Write a scene recipe and the CLMs it needs into a new directory.
    CastExport {
        project: PathBuf,
        id: String,
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Inspect tuning controls, selections and manual edits. They are
    /// changed with `catchlight-editor-cli tuning`.
    Tuning {
        /// The .clp to inspect.
        project: PathBuf,
        /// Model ID. Required for a multi-model project.
        #[arg(long)]
        model: Option<String>,
        /// Include the targets and all samples of one control.
        #[arg(long)]
        definition: Option<String>,
    },
    /// Make a new Project holding one or more models.
    Create {
        /// The .clm files to start from, each named after its file.
        #[arg(required = true)]
        models: Vec<PathBuf>,
        /// The .clp to make. Refused if it exists.
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Write one of the Project's models as a .clm, without anything else
    /// the Project holds.
    Export {
        /// The .clp to read.
        project: PathBuf,
        /// The model to write, by its id or name. Needed only when the
        /// Project holds more than one.
        #[arg(long)]
        model: Option<String>,
        /// The .clm to write.
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Read all of a Project and say what it holds and what is wrong
    /// with it. Exits 2 when anything is.
    Check {
        /// The .clp to check.
        project: PathBuf,
    },
    /// Delete the blobs nothing in the Project names any more, and shrink
    /// the file. Refused while the Project is open in an editor.
    Gc {
        /// The .clp to clean.
        project: PathBuf,
    },
}

/// A key is `vendor.name`: the id charset with a required dot.
#[derive(Subcommand)]
enum ExtensionCmd {
    /// List every extension as key, kind, and size for a byte value.
    List {
        /// The .clm to read.
        file: PathBuf,
    },
    /// Print one extension's JSON, or write a byte value to --out.
    Get {
        /// The .clm to read.
        file: PathBuf,
        /// The extension key.
        key: String,
        /// Write the value here instead of printing it. Required for bytes.
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum SceneCmd {
    /// Print the authored scene layout, or the implicit layout for a plain model.
    Get { file: PathBuf },
    /// Validate the complete layout and report any reference warnings.
    Check { file: PathBuf },
}

/// The control mappings, zones and landmarks of `catchlight.humanoid`.
#[derive(Subcommand)]
enum HumanoidCmd {
    /// Print the standard controls as JSON: name, and whether one-sided
    /// (0..1 rather than -1..1).
    Controls,
    /// Print the model's mappings, zones and landmarks, the standard
    /// controls it leaves unmapped, and the extension's warnings for the model, as JSON.
    List {
        /// The .clm to read.
        file: PathBuf,
    },
}

/// The named expressions of `catchlight.expressions`.
#[derive(Subcommand)]
enum ExpressionCmd {
    /// Print the standard expression names, the emotions, as JSON.
    Names,
    /// Print every expression with its settings, and the warnings about
    /// expressions, as JSON.
    List {
        /// The .clm to read.
        file: PathBuf,
    },
}

/// The clips of `catchlight.animations`.
#[derive(Subcommand)]
enum ClipCmd {
    /// Print every clip with its lanes, and the warnings about clips, as
    /// JSON.
    List {
        /// The .clm to read.
        file: PathBuf,
    },
}

/// The visemes of `catchlight.expressions`, kept beside its expressions under
/// their own names.
#[derive(Subcommand)]
enum VisemeCmd {
    /// Print the standard viseme names as JSON.
    Names,
    /// Print every viseme with its settings, and the warnings about visemes,
    /// as JSON.
    List {
        /// The .clm to read.
        file: PathBuf,
    },
}

/// What a process killed by SIGPIPE reports, so a closed pipe never reads
/// as success, or for `diff` as "identical".
const EXIT_BROKEN_PIPE: u8 = 141;

/// `writeln!` onto the command's output, failing rather than panicking on a
/// closed pipe.
macro_rules! say {
    ($out:expr, $($arg:tt)*) => {
        writeln!($out, $($arg)*).map_err(Error::Stdout)?
    };
}

fn main() -> ExitCode {
    let mut out = std::io::stdout().lock();
    let result = run(&mut out).and_then(|code| out.flush().map(|()| code).map_err(Error::Stdout));
    match result {
        Ok(code) => ExitCode::from(code),
        Err(Error::Stdout(e)) if e.kind() == std::io::ErrorKind::BrokenPipe => {
            ExitCode::from(EXIT_BROKEN_PIPE)
        }
        Err(error) => {
            eprintln!("catchlight-cli: {error}");
            ExitCode::from(EXIT_ERROR)
        }
    }
}

fn run_extension(cmd: ExtensionCmd, stdout: &mut dyn Write) -> Result<u8, Error> {
    match cmd {
        ExtensionCmd::List { file } => {
            for listed in extension::list(&file)? {
                say!(stdout, "{listed}");
            }
        }
        ExtensionCmd::Get { file, key, out } => {
            match extension::get(&file, &key, out.as_deref())? {
                extension::Got::Json(text) if !text.is_empty() => say!(stdout, "{text}"),
                extension::Got::Json(_) | extension::Got::Bytes(_) => {}
            }
        }
    }
    Ok(0)
}

fn run_humanoid(cmd: HumanoidCmd, stdout: &mut dyn Write) -> Result<(), Error> {
    match cmd {
        HumanoidCmd::Controls => print_json(stdout, &humanoid::controls()),
        HumanoidCmd::List { file } => print_json(stdout, &humanoid::list(&file)?),
    }
}

fn run_expression(cmd: ExpressionCmd, stdout: &mut dyn Write) -> Result<(), Error> {
    let group = Group::Expression;
    match cmd {
        ExpressionCmd::Names => print_json(stdout, &expression::names(group)),
        ExpressionCmd::List { file } => print_json(stdout, &expression::list(&file, group)?),
    }
}

fn run_clip(cmd: ClipCmd, stdout: &mut dyn Write) -> Result<(), Error> {
    match cmd {
        ClipCmd::List { file } => print_json(stdout, &clip::list(&file)?),
    }
}

fn run_viseme(cmd: VisemeCmd, stdout: &mut dyn Write) -> Result<(), Error> {
    let group = Group::Viseme;
    match cmd {
        VisemeCmd::Names => print_json(stdout, &expression::names(group)),
        VisemeCmd::List { file } => print_json(stdout, &expression::list(&file, group)?),
    }
}

/// Only the long-running commands take Ctrl-C as a request to stop cleanly;
/// the rest keep the default of exiting at once.
fn interruptible() -> Result<Cancellation, Error> {
    let cancel = Cancellation::default();
    cancel.install()?;
    Ok(cancel)
}

fn run(stdout: &mut dyn Write) -> Result<u8, Error> {
    catchlight_core::extension::register_official::<Animations>()?;
    catchlight_core::extension::register_official::<Humanoid>()?;
    catchlight_core::extension::register_official::<Expressions>()?;
    catchlight_core::extension::register_official::<catchlight_extension_scene::Scene>()?;
    match Cli::parse().cmd {
        Cmd::Migrate { file, out } => {
            let migrated = migrate::run(&file, out.as_deref())?;
            say!(stdout, "{}: {migrated}", file.display());
        }
        Cmd::Extract { file, ids, out } => {
            let extracted = fragment::extract(&file, &ids, &out)?;
            say!(stdout, "{extracted}");
        }
        Cmd::Merge { base, addon, out } => {
            let merged = fragment::merge(&base, &addon, &out)?;
            say!(stdout, "{merged}");
        }
        Cmd::Requirements { addon, json } => {
            let requirements = fragment::requirements(&addon)?;
            if json {
                say!(stdout, "{}", fragment::render_json(&requirements));
            } else {
                for requirement in &requirements {
                    say!(stdout, "{}", fragment::render_line(requirement));
                }
            }
        }
        Cmd::Poses { file, out } => {
            let written = poses::run(&file, &out)?;
            say!(stdout, "{written}");
        }
        Cmd::Render(args) => args.run(stdout, &interruptible()?)?,
        Cmd::Bounds(args) => args.run(stdout, &interruptible()?)?,
        Cmd::Extension(cmd) => return run_extension(cmd, stdout),
        Cmd::Scene(cmd) => {
            let (file, check) = match cmd {
                SceneCmd::Get { file } => (file, false),
                SceneCmd::Check { file } => (file, true),
            };
            print_json(stdout, &project::scene(&file, check)?)?;
        }
        Cmd::Project(ProjectCmd::Casts { project: path }) => {
            print_json(stdout, &project::casts(&path)?)?;
        }
        Cmd::Project(ProjectCmd::CastExport {
            project: path,
            id,
            out,
        }) => print_json(stdout, &project::export_cast(&path, &id, &out)?)?,
        Cmd::Humanoid(cmd) => run_humanoid(cmd, stdout)?,
        Cmd::Clip(cmd) => run_clip(cmd, stdout)?,
        Cmd::Expression(cmd) => run_expression(cmd, stdout)?,
        Cmd::Viseme(cmd) => run_viseme(cmd, stdout)?,
        Cmd::Diff { a, b } => {
            let lines = diff::run(&a, &b)?;
            for line in &lines {
                say!(stdout, "{line}");
            }
            if !lines.is_empty() {
                return Ok(EXIT_DIFFERS);
            }
        }
        Cmd::Storage { file } => {
            let report = storage::run(&file)?;
            print_json(stdout, &report)?;
        }
        Cmd::Project(ProjectCmd::Create { models, out }) => {
            let made = project::create(&models, &out)?;
            say!(
                stdout,
                "{}: {} models, {} records, {} blobs",
                out.display(),
                made.models.len(),
                made.records,
                made.blobs
            );
        }
        Cmd::Project(ProjectCmd::Export {
            project,
            model,
            out,
        }) => {
            project::export(&project, model.as_deref(), &out)?;
            say!(stdout, "{}", out.display());
        }
        Cmd::Project(ProjectCmd::Tuning {
            project,
            model,
            definition,
        }) => {
            let report = project::tuning(&project, model.as_deref(), definition.as_deref())?;
            print_json(stdout, &report)?;
        }
        Cmd::Project(ProjectCmd::Check { project }) => {
            let report = project::check(&project)?;
            say!(stdout, "{report}");
            if !report.sound() {
                return Ok(EXIT_ERROR);
            }
        }
        Cmd::Project(ProjectCmd::Gc { project }) => {
            let collected = project::gc(&project)?;
            say!(stdout, "{collected}");
        }
    }
    Ok(0)
}
