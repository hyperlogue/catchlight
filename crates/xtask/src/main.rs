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
//! cargo xtask tyrano-model
//! cargo xtask generate [typescript|python|skill|shaders]
//! cargo xtask obs-plugin [--install]
//! ```

mod fixtures;
mod generate;
mod obs;
#[cfg(test)]
mod parity;
mod tyrano;
mod wasm;

use anyhow::{Context, Result, bail};
use std::path::PathBuf;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("gen-fixture") => gen_fixture(&args[1..]),
        Some("build-wasm") => wasm::run(&args[1..]),
        Some("tyrano-model") if args.len() == 1 => tyrano::run(),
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
    eprintln!("  tyrano-model");
    eprintln!("      Build a smaller Lan for the Tyrano demo in packages/tyrano/dist/.");
    eprintln!("  generate [typescript|python|skill|shaders]");
    eprintln!("      Write the editor protocol out in the languages that speak it:");
    eprintln!("      packages/editor-core/src/protocol.gen.ts and");
    eprintln!("      python/catchlight/protocol_gen.py. Both are committed, and");
    eprintln!("      `cargo test -p xtask` fails if either is stale. `skill` copies");
    eprintln!("      skills/author-catchlight-character into");
    eprintln!("      crates/catchlight-editor-cli/skill/, which its guide prints.");
    eprintln!("      `shaders` translates the renderer's WGSL to the GLSL the browser");
    eprintln!("      player gives WebGL2. No target writes everything.");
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
