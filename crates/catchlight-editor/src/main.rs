//! ```text
//! catchlight-editor [<project.clp> | <model.clm> | <layers>...]
//! catchlight-editor --check <project.clp | model.clm>
//! catchlight-editor split <drawing> -o <folder> [options]
//! catchlight-editor rig <source> -o <model.clm> [options]
//! catchlight-editor config [set-key | remove-key | set-model <model>]
//! ```
//!
//! `--check` opens the model, presents one viewport frame of it and exits:
//! zero, or non-zero with the reason.

mod headless;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

const NAME: &str = "catchlight-editor";

const USAGE: &str = "\
catchlight-editor: the Catchlight Editor, which local agents drive with catchlight-editor-cli

usage:
  catchlight-editor [<project.clp> | <model.clm> | <layers>...]
  catchlight-editor --check <project.clp | model.clm>
  catchlight-editor split <drawing> -o <folder> [options]
  catchlight-editor rig <source> -o <model.clm> [options]
  catchlight-editor config [set-key | remove-key | set-model <model>]

With no subcommand it opens the Editor's window, with the project to edit,
the model to look at, or a drawing or See-through layers to make a
character from, if given, and records where agents reach it.
With an Editor already running, it opens the model there instead.

  --check <file>       open the model, present one frame of it and exit:
                       zero if it did, non-zero with the reason

split takes a character drawing apart into See-through's layers with a
Gemini image model; see `catchlight-editor split --help`.

rig builds a rigged model from See-through's layers; see
`catchlight-editor rig --help`.

config saves the OpenAI or Gemini API key and model that draw a rig's mouth
shapes, closed eyes and head graph; see `catchlight-editor config --help`.

split, rig and config open no window. Agents drive a running Editor with
`catchlight-editor-cli`; run `catchlight-editor-cli guide` first.";

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let rest = args.get(1..).unwrap_or_default();
    let finish = |done: anyhow::Result<()>| match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{NAME}: {error:#}");
            ExitCode::FAILURE
        }
    };
    match args.first().and_then(|arg| arg.to_str()) {
        Some("-h" | "--help") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some("-V" | "--version") => {
            println!("{NAME} {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("split") => finish(headless::split::command(rest)),
        Some("rig") => finish(headless::rig::command(rest)),
        Some("config") => finish(headless::config::command(rest)),
        Some("--check") => catchlight_editor::run(catchlight_editor::Options {
            files: rest.iter().map(PathBuf::from).collect(),
            check: true,
        }),
        Some(flag) if flag.starts_with('-') => {
            eprintln!("{NAME}: unknown flag {flag}\n\n{USAGE}");
            ExitCode::from(2)
        }
        _ => catchlight_editor::run(catchlight_editor::Options {
            files: args.iter().map(PathBuf::from).collect(),
            check: false,
        }),
    }
}
