//! ```text
//! catchlight-editor-native [model.clm | layers…]
//! catchlight-editor-native --check <model.clm>
//! ```
//!
//! `--check` opens the model, presents one viewport frame of it and exits:
//! zero, or non-zero with the reason.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).peekable();
    let check = args.next_if(|arg| arg == "--check").is_some();
    let files: Vec<PathBuf> = args.map(PathBuf::from).collect();
    catchlight_editor_native::run(catchlight_editor_native::Options { files, check })
}
