//! The native Editor: one window holding the workbench, a viewport drawn
//! by its own render thread, and the panels around them.
//!
//! ```text
//! catchlight-editor-native [model.clm]
//! ```

mod bench;
mod chrome;
mod controls;
mod input;
mod menus;
mod panels;
mod prompts;
mod render;
mod schedule;
mod shell;
mod timings;
mod view;
mod wake;

use std::path::PathBuf;

use crate::bench::Bench;
use crate::shell::Shell;

fn main() {
    let model = std::env::args_os().nth(1).map(PathBuf::from);
    catchlight_ui::run(move |cx| {
        menus::bind_keys(cx);
        let bench = match Bench::open(cx) {
            Ok(bench) => bench,
            Err(error) => {
                eprintln!("catchlight-editor-native: {error}");
                cx.quit();
                return;
            }
        };
        let opened = catchlight_ui::open_window("Catchlight Editor", cx, |window, cx| {
            Shell::new(bench, model, window, cx)
        });
        if let Err(error) = opened {
            eprintln!("catchlight-editor-native: {error}");
            cx.quit();
        }
    });
}
