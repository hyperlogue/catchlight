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

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use catchlight_editor_server::connection::default_connection_path;
use catchlight_editor_server::launch::LaunchLock;
use catchlight_editor_server::{Editor, GrantedStorage};
use catchlight_editor_workbench::{Door, DoorOptions, native_host};

use crate::bench::Bench;
use crate::shell::Shell;

const NAME: &str = "catchlight-editor-native";

/// What the Editor is started with.
#[derive(Debug, Default)]
pub struct Options {
    /// Handed over as a drop of them would be.
    pub files: Vec<PathBuf>,
}

/// Runs the Editor until it quits: zero, or non-zero with the reason on
/// stderr when it could not start.
#[must_use]
pub fn run(options: Options) -> ExitCode {
    log();
    match Started::new() {
        Ok(started) => {
            started.show(options.files);
            ExitCode::SUCCESS
        }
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
    host: Arc<Editor>,
    grants: Arc<GrantedStorage>,
}

impl Started {
    fn new() -> Result<Self, String> {
        let connection = default_connection_path()
            .ok_or("no per-user directory for the connection file; set HOME")?;
        let lock = LaunchLock::take(&connection).map_err(|e| e.to_string())?;
        let (host, grants) = native_host(None).map_err(|e| e.to_string())?;
        let door = Door::open(
            host.clone(),
            &DoorOptions {
                connection,
                port: None,
            },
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
        Ok(Self { door, host, grants })
    }

    fn show(self, files: Vec<PathBuf>) {
        let Self { door, host, grants } = self;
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
            let bench = Bench::over(host, grants, cx);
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
