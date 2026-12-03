//! ```text
//! catchlight-editor-native [model.clm | layers…]
//! ```

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    catchlight_editor_native::run(catchlight_editor_native::Options { files })
}
