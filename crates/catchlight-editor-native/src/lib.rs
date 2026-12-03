//! The native Editor: one window holding the workbench, a viewport drawn
//! by its own render thread, and the panels around them.
//!
//! Files handed to it go where a drop of them would: a model opens,
//! See-through layers open the import.
//!
//! From start-up it serves local agents through the HTTP door
//! `catchlight-editor serve` opens, with no web page, recorded in the same
//! connection file.

mod bench;
mod chrome;
mod controls;
mod export;
mod files;
mod frames;
mod import;
mod input;
mod menus;
mod no_model;
mod palette;
mod panels;
mod prompts;
mod render;
mod schedule;
mod shell;
mod timings;
mod versions;
mod view;
mod wake;
mod watch;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use catchlight_editor_server::connection::{Connection, default_connection_path};
use catchlight_editor_server::launch::{Found, find};
use catchlight_editor_workbench::{Door, DoorOptions, hand_over_to, native_host};

use crate::bench::{Bench, Unshown};
use crate::shell::Shell;

const NAME: &str = "catchlight-editor-native";

/// What the Editor is started with.
#[derive(Debug, Default)]
pub struct Options {
    /// Handed over as a drop of them would be.
    pub files: Vec<PathBuf>,
}

/// Runs the Editor until it quits: zero, or non-zero with the reason on
/// stderr when it could not start. With an editor already running, opens
/// the model there instead and exits.
#[must_use]
pub fn run(options: Options) -> ExitCode {
    log();
    match Started::new(&options.files) {
        Ok(Some(started)) => {
            started.show(options.files);
            ExitCode::SUCCESS
        }
        Ok(None) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{NAME}: {reason}");
            ExitCode::FAILURE
        }
    }
}

/// Warnings to stderr; `RUST_LOG=catchlight_editor_native=debug` adds the
/// render thread's timings.
fn log() {
    use tracing_subscriber::Layer as _;
    use tracing_subscriber::layer::SubscriberExt as _;
    use tracing_subscriber::util::SubscriberInitExt as _;
    let filter = tracing_subscriber::EnvFilter::builder()
        .with_default_directive(tracing::Level::WARN.into())
        .from_env_lossy();
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_filter(filter),
        )
        .with(frames::GpuiSpans::layer())
        .init();
}

/// A host with the agents' door open on it, recorded where clients look.
struct Started {
    door: Door,
    unshown: Unshown,
}

/// The model a launch hands to the editor already running: layers go to
/// the import, which only the window takes.
fn handed_model<'a>(
    files: &'a [PathBuf],
    running: &Connection,
) -> Result<Option<&'a Path>, String> {
    match files {
        [] => Ok(None),
        [model]
            if model
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("clm")) =>
        {
            Ok(Some(model))
        }
        _ => Err(format!(
            "an editor is already running at {}; drop these files on its window",
            running.url
        )),
    }
}

impl Started {
    /// `None` when an editor was already running and took the launch over.
    fn new(files: &[PathBuf]) -> Result<Option<Self>, String> {
        let connection = default_connection_path()
            .ok_or("no per-user directory for the connection file; set HOME")?;
        let lock = match find(&connection).map_err(|e| e.to_string())? {
            Found::Nothing(lock) => lock,
            Found::Running(running) => {
                let model = handed_model(files, &running)?;
                eprintln!("{NAME}: {}", hand_over_to(&running, model)?);
                return Ok(None);
            }
        };
        let (host, grants) = native_host(None).map_err(|e| e.to_string())?;
        let unshown = Unshown::new(host.clone(), grants);
        let door = Door::open(
            host,
            &DoorOptions {
                connection,
                port: None,
            },
            Some(unshown.workbench.on_launch()),
        )
        .map_err(|e| format!("listening on 127.0.0.1: {e}"))?;
        drop(lock);
        door.remove_on_termination()
            .map_err(|e| format!("installing the signal handler: {e}"))?;
        eprintln!("{NAME}: agents' door at {}", door.url());
        eprintln!(
            "{NAME}: connection recorded in {}",
            door.connection().display()
        );
        Ok(Some(Self { door, unshown }))
    }

    fn show(self, files: Vec<PathBuf>) {
        let Self { door, unshown } = self;
        catchlight_ui::run(move |cx| {
            menus::bind_keys(cx);
            // The process can exit as soon as quit handlers return, skipping
            // destructors.
            let mut door = Some(door);
            cx.on_app_quit(move |_| {
                door.take();
                async {}
            })
            .detach();
            let bench = Bench::over(unshown, cx);
            let opened = catchlight_ui::open_window("Catchlight Editor", cx, |window, cx| {
                Shell::new(bench, files, window, cx)
            });
            if let Err(error) = opened {
                tracing::error!("{error}");
                cx.quit();
            }
        });
    }
}
