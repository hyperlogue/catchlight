//! The native Editor: one window holding the workbench, a viewport drawn
//! by its own render thread, and the panels around them.
//!
//! ```text
//! catchlight-editor-native [model.clm]
//! ```
//!
//! Logs warnings to stderr; `RUST_LOG=catchlight_editor_native=debug` adds
//! the render thread's timings.

mod bench;
mod chrome;
mod composed;
mod controls;
mod export;
mod input;
mod menus;
mod panels;
mod prompts;
mod render;
mod schedule;
mod shell;
mod timings;
mod versions;
mod view;
mod wake;

use std::path::PathBuf;

use crate::bench::Bench;
use crate::shell::Shell;

fn main() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::builder()
                .with_default_directive(tracing::Level::WARN.into())
                .from_env_lossy(),
        )
        .init();
    let model = std::env::args_os().nth(1).map(PathBuf::from);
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
            Shell::new(bench, model, window, cx)
        });
        if let Err(error) = opened {
            tracing::error!("{error}");
            cx.quit();
        }
    });
}
