#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test aborts on a broken fixture"
)]

//! Workspace build-automation tasks. Invoked as `cargo xtask <cmd>`.
//!
//! ```text
//! cargo xtask gen-fixture <name>
//! cargo xtask build-wasm [--debug]
//! cargo xtask bundle-ui [--debug]
//! cargo xtask generate [typescript|python]
//! cargo xtask obs-plugin [--install]
//! ```

mod fixtures;
mod generate;
mod obs;
mod ui;
mod wasm;

use anyhow::{Context, Result, bail};
use std::path::PathBuf;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("gen-fixture") => gen_fixture(&args[1..]),
        Some("build-wasm") => wasm::run(&args[1..]),
        Some("bundle-ui") => ui::run(&args[1..]),
        Some("generate") => generate::run(&args[1..]),
        Some("obs-plugin") => obs::run(&args[1..]),
        _ => {
            print_usage();
            bail!("unknown command");
        }
    }
}

fn print_usage() {
    eprintln!("usage: cargo xtask <command>");
    eprintln!();
    eprintln!("commands:");
    eprintln!("  gen-fixture <name>");
    eprintln!("      Rebuild a hand-authored test model into tests/models/<name>.clm.");
    eprintln!(
        "      names: {}",
        fixtures::names().collect::<Vec<_>>().join(", ")
    );
    eprintln!("  build-wasm [--debug]");
    eprintln!("      Build @catchlight/wasm into packages/wasm/ (generated, not committed).");
    eprintln!("  bundle-ui [--debug]");
    eprintln!("      Build the wasm, then apps/local-editor, into crates/catchlight-editor/ui/");
    eprintln!("      (generated, not committed) for catchlight-editor to embed.");
    eprintln!("  generate [typescript|python]");
    eprintln!("      Write the editor protocol out in the languages that speak it:");
    eprintln!("      packages/editor-core/src/protocol.gen.ts and");
    eprintln!("      python/catchlight/protocol_gen.py. Both are committed, and");
    eprintln!("      `cargo test -p xtask` fails if either is stale. No target");
    eprintln!("      writes both.");
    eprintln!("  obs-plugin [--install]");
    eprintln!("      Build the Catchlight OBS plugin into target/obs-plugin/, laid out as");
    eprintln!("      OBS loads it, and with --install copy it into the user's OBS plugins.");
}

fn workspace_root() -> Result<PathBuf> {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest
        .ancestors()
        .nth(2)
        .map(std::path::Path::to_path_buf)
        .context("locating the workspace root from the xtask manifest")
}

fn gen_fixture(args: &[String]) -> Result<()> {
    let [name] = args else {
        bail!("usage: cargo xtask gen-fixture <name>");
    };
    let written = fixtures::generate(name)?;
    eprintln!("wrote {}", written.display());
    Ok(())
}
