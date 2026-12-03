//! The native Editor: one window holding the workbench, a viewport drawn
//! by its own render thread, and the panels around them.
//!
//! ```text
//! catchlight-editor-native [model.clm | layers…]
//! ```
//!
//! Files named on the command line go where a drop of them would: a model
//! opens, See-through layers open the import.
//!
//! Logs warnings to stderr; `RUST_LOG=catchlight_editor_native=debug` adds
//! the render thread's timings.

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

use crate::bench::Bench;
use crate::shell::Shell;

fn main() {
    {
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
    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    catchlight_ui::run(move |cx| {
        menus::bind_keys(cx);
        let bench = match Bench::open(cx) {
            Ok(bench) => bench,
            Err(error) => {
                tracing::error!("{error}");
                cx.quit();
                return;
            }
        };
        let opened = catchlight_ui::open_window("Catchlight Editor", cx, |window, cx| {
            Shell::new(bench, files, window, cx)
        });
        if let Err(error) = opened {
            tracing::error!("{error}");
            cx.quit();
        }
    });
}
