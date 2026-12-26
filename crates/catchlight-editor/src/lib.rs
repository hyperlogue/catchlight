//! The native Editor: one window holding the workbench, a viewport drawn
//! by its own render thread, and the panels around them.
//!
//! Files handed to it go where a drop of them would: a model opens,
//! a drawing or See-through layers open the character jobs panel.
//!
//! From start-up it serves local agents through an HTTP door on loopback,
//! recorded in the connection file `catchlight-editor-cli` and the Python
//! client read.

mod bench;
mod brief;
mod characters;
mod check;
mod chrome;
mod compare;
mod controls;
mod corners;
mod export;
mod files;
mod frames;
mod input;
mod menus;
mod no_model;
mod palette;
mod panels;
mod prompts;
mod render;
mod room;
mod room_left;
mod schedule;
mod shell;
mod sound;
mod timings;
mod versions;
mod view;
mod wake;
mod watch;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};

use catchlight_editor_protocol::CONNECTION_ENV;
use catchlight_editor_server::connection::{Connection, default_connection_path};
use catchlight_editor_server::launch::{Found, find};
use catchlight_editor_workbench::room::{DoorAddress, UsageFile, WindowMemory};
use catchlight_editor_workbench::{Door, DoorOptions, hand_over_to, native_host};
use catchlight_ui::gpui::{Pixels, Size, px, size};

use crate::bench::{Bench, Unshown};
use crate::shell::Shell;

const NAME: &str = "catchlight-editor";

/// The smallest window the layout holds in. Narrower, the web turns to a
/// drawer, which this Editor does not have; shorter, mesh mode's canvas
/// tools run into each other.
const MIN_SIZE: Size<Pixels> = size(px(1000.0), px(600.0));

/// What the Editor is started with.
#[derive(Debug, Default)]
pub struct Options {
    /// Handed over as a drop of them would be.
    pub files: Vec<PathBuf>,
    /// Open the one model in `files`, present a frame of it and quit: zero
    /// if it did, non-zero with the reason if not. The check keeps its door's
    /// record in a directory of its own and never joins a running editor.
    pub check: bool,
}

/// Runs the Editor until it quits: zero, or non-zero with the reason on
/// stderr when it could not start. With an editor already running, opens
/// the model there instead and exits.
pub fn run(options: Options) -> ExitCode {
    log();
    if options.check {
        return match Started::for_check(&options.files) {
            Ok((started, model)) => {
                check::deadline(&model, started.scratch.clone());
                started.show(options.files, Some(model))
            }
            Err(reason) => {
                eprintln!("{NAME}: {reason}");
                ExitCode::FAILURE
            }
        };
    }
    match Started::new(&options.files) {
        Ok(Some(started)) => started.show(options.files, None),
        Ok(None) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{NAME}: {reason}");
            ExitCode::FAILURE
        }
    }
}

/// Warnings to stderr; `RUST_LOG=catchlight_editor=debug` adds the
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
    /// The check's own directory, removed when it ends.
    scratch: Option<PathBuf>,
}

/// The model a launch hands to the editor already running: layers and
/// drawings go to the character jobs panel, which only the window takes.
fn handed_model<'a>(
    files: &'a [PathBuf],
    running: &Connection,
) -> Result<Option<&'a Path>, String> {
    match files {
        [] => Ok(None),
        [model]
            if model.extension().is_some_and(|e| {
                e.eq_ignore_ascii_case("clp") || e.eq_ignore_ascii_case("clm")
            }) =>
        {
            Ok(Some(model))
        }
        _ => Err(format!(
            "an editor is already running at {}; drop these files on its window",
            running.url
        )),
    }
}

/// Where the connect card says agents reach this editor. Agents find a
/// connection file in its default place without being told.
fn address(door: &Door, found_by_default: bool) -> DoorAddress {
    DoorAddress {
        url: door.url().to_owned(),
        connection: door.connection().to_path_buf(),
        found_by_default,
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
        let (host, grants) = native_host();
        let mut unshown = Unshown::new(host.clone(), grants);
        unshown
            .workbench
            .set_recent_projects(catchlight_editor_server::recent::RecentProjects::for_user());
        unshown
            .workbench
            .set_window_memory(WindowMemory::for_user());
        unshown.workbench.set_usage_file(UsageFile::for_user());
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
        let found_by_default = std::env::var_os(CONNECTION_ENV).is_none();
        unshown
            .workbench
            .set_door(Some(address(&door, found_by_default)));
        eprintln!("{NAME}: agents' door at {}", door.url());
        eprintln!(
            "{NAME}: connection recorded in {}",
            door.connection().display()
        );
        Ok(Some(Self {
            door,
            unshown,
            scratch: None,
        }))
    }

    /// The check's editor: its record in a directory of its own, on any
    /// free port.
    fn for_check(files: &[PathBuf]) -> Result<(Self, PathBuf), String> {
        let [model] = files else {
            return Err("--check takes one model".to_owned());
        };
        let scratch = std::env::temp_dir().join(format!("{NAME}-check-{}", std::process::id()));
        std::fs::create_dir_all(&scratch)
            .map_err(|e| format!("creating {}: {e}", scratch.display()))?;
        let (host, grants) = native_host();
        let mut unshown = Unshown::new(host.clone(), grants);
        let door = Door::open(
            host,
            &DoorOptions {
                connection: scratch.join("connection.json"),
                port: Some(0),
            },
            Some(unshown.workbench.on_launch()),
        )
        .map_err(|e| format!("listening on 127.0.0.1: {e}"))?;
        unshown.workbench.set_door(Some(address(&door, false)));
        Ok((
            Self {
                door,
                unshown,
                scratch: Some(scratch),
            },
            model.clone(),
        ))
    }

    /// Runs the window until it quits. Under a check, the process ends
    /// there with the check's code.
    fn show(self, files: Vec<PathBuf>, check: Option<PathBuf>) -> ExitCode {
        let Self {
            door,
            unshown,
            scratch,
        } = self;
        let door = Arc::new(Mutex::new(Some(door)));
        // A signal takes the record first: the quit that follows may not
        // finish.
        let on_signal = {
            let door = Arc::clone(&door);
            move || close(&door)
        };
        catchlight_ui::run_with_signal_hook(on_signal, move |cx| {
            menus::bind_keys(cx);
            // The process can exit as soon as quit handlers return, skipping
            // destructors.
            cx.on_app_quit(move |_| {
                close(&door);
                async {}
            })
            .detach();
            // Names the app on its notifications; Windows shows none without it.
            cx.set_app_identity(APP_ID, "Catchlight Editor");
            let bench = Bench::over(unshown, cx);
            notifications(&bench, cx);
            catchlight_ui::open_window(
                "Catchlight Editor",
                Some(MIN_SIZE),
                cx,
                |window, cx| Shell::new(bench, files, window, cx),
                move |opened, cx| {
                    let outcome = check::Outcome::default();
                    let checked = check.clone();
                    match (opened, check) {
                        (Ok(shell), Some(model)) => {
                            let check = check::Check::new(model, scratch.clone(), outcome.clone());
                            shell.update(cx, |shell, cx| shell.begin_check(check, cx));
                        }
                        (Ok(shell), None) => {
                            let shell = shell.downgrade();
                            catchlight_ui::on_quit_asked(cx, move |cx| {
                                if shell.update(cx, |shell, cx| shell.quit_asked(cx)).is_err() {
                                    cx.quit();
                                }
                            });
                            return;
                        }
                        (Err(error), None) => {
                            eprintln!("{NAME}: the window did not open: {error}");
                            cx.quit();
                            return;
                        }
                        // Quitting from here never reaches the quit handlers.
                        (Err(error), Some(model)) => {
                            eprintln!(
                                "{NAME}: check failed on {}: the window did not open: {error}",
                                model.display()
                            );
                            check::finish(scratch.as_deref(), 1);
                        }
                    }
                    // Registered after the window's own, so the render thread has
                    // let go of the GPU first.
                    cx.on_app_quit(move |_| {
                        if outcome.get().is_none()
                            && let Some(model) = &checked
                        {
                            eprintln!(
                                "{NAME}: check failed on {}: stopped before it finished",
                                model.display()
                            );
                        }
                        check::finish(scratch.as_deref(), outcome.get().unwrap_or(1));
                        #[expect(unreachable_code, reason = "the type a quit handler returns")]
                        async {}
                    })
                    .detach();
                },
            );
        });
        ExitCode::SUCCESS
    }
}

/// The bundle identifier the macOS app is signed with, and the Windows
/// `AppUserModelID`.
const APP_ID: &str = "tech.hyperlogue.catchlight.editor";

/// A click on a notification shows what it told of; quitting keeps the
/// manual mode use counted so far.
fn notifications(bench: &catchlight_ui::gpui::Entity<Bench>, cx: &mut catchlight_ui::gpui::App) {
    let clicked = bench.downgrade();
    cx.on_system_notification_response(move |response, cx| {
        clicked
            .update(cx, |bench, cx| {
                bench.act(cx, |workbench| workbench.open_notified(&response.tag));
            })
            .ok();
    });
    let quitting = bench.downgrade();
    cx.on_app_quit(move |cx| {
        quitting
            .update(cx, |bench, _| bench.workbench_mut().flush_usage())
            .ok();
        async {}
    })
    .detach();
}

/// Closes the agents' door, removing its record.
fn close(door: &Mutex<Option<Door>>) {
    door.lock().unwrap_or_else(PoisonError::into_inner).take();
}
