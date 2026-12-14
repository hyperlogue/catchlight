//! Builds the generated, uncommitted `@catchlight/wasm` package.
//!
//! The `wasm-bindgen` CLI must match the crate version exactly; a mismatch
//! otherwise surfaces only in the browser as an unresolved import.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

const OUT_DIR: &str = "packages/wasm";
const EDITOR: &str = "catchlight-editor-wasm";
const PLAYER: &str = "catchlight-player-wasm";
/// Loaded only to read or write a `.clp`, so SQLite stays out of the others.
const CLP: &str = "catchlight-project-wasm";
const MESH: &str = "catchlight-mesh-wasm";
const TARGET: &str = "wasm32-unknown-unknown";

pub fn run(args: &[String]) -> Result<()> {
    let mut profile = "wasm-release";
    for arg in args {
        match arg.as_str() {
            "--debug" => profile = "debug",
            "--release" => profile = "wasm-release",
            other => bail!("unexpected argument: {other}"),
        }
    }

    let root = crate::workspace_root()?;
    check_versions(&root)?;

    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let target_dir = target_directory(&cargo, &root)?.join(TARGET).join(profile);
    let out = root.join(OUT_DIR);
    std::fs::create_dir_all(&out)?;
    // Build separately so editor-only dependency features stay out of the player.
    for (crate_name, name) in [
        (EDITOR, "catchlight"),
        (PLAYER, "player"),
        (CLP, "clp"),
        (MESH, "mesh"),
    ] {
        build_module(&cargo, &root, &target_dir, profile, crate_name, name)?;
    }
    std::fs::write(out.join("package.json"), PACKAGE_JSON)?;
    Ok(())
}

fn build_module(
    cargo: &OsString,
    root: &Path,
    target_dir: &Path,
    profile: &str,
    crate_name: &str,
    name: &str,
) -> Result<()> {
    let mut build = Command::new(cargo);
    build
        .current_dir(root)
        .args(["build", "--locked", "-p", crate_name, "--target", TARGET]);
    if profile != "debug" {
        build.args(["--profile", profile]);
    }
    if let Some(home) = std::env::home_dir().as_deref().and_then(Path::to_str) {
        let given = |name| std::env::var(name).ok();
        build.env(
            "CARGO_ENCODED_RUSTFLAGS",
            rustflags_hiding_home(
                home,
                given("CARGO_ENCODED_RUSTFLAGS").as_deref(),
                given("RUSTFLAGS").as_deref(),
            ),
        );
    }
    run_to_completion(&mut build, "cargo build")?;

    let wasm = target_dir
        .join(crate_name.replace('-', "_"))
        .with_extension("wasm");
    let out = root.join(OUT_DIR);
    // `--target bundler` is what Vite consumes: ESM with a `.wasm` import the
    // bundler resolves, rather than a fetch the page has to sequence itself.
    // Game plugins load the module themselves, including in desktop WebViews.
    let target = if crate_name == MESH { "web" } else { "bundler" };
    let mut bindgen = Command::new("wasm-bindgen");
    bindgen
        .current_dir(root)
        .args(["--target", target, "--out-name", name, "--out-dir"])
        .arg(&out)
        .arg(&wasm);
    if profile != "debug" {
        // A quarter of the file, and only used to name functions in a trap.
        bindgen.arg("--remove-name-section");
    }
    run_to_completion(&mut bindgen, "wasm-bindgen")?;

    let bytes = std::fs::metadata(out.join(format!("{name}_bg.wasm")))?.len();
    eprintln!(
        "wrote {OUT_DIR}/{name} ({profile}, {:.1} MiB wasm)",
        bytes as f64 / (1024.0 * 1024.0)
    );
    Ok(())
}

/// The rustflags a WASM build takes, in cargo's encoded form: those the
/// environment gave, then `~` in place of `home` in every source path.
///
/// A panic message keeps its source path in the binary, release builds
/// included, and a dependency's is absolute under the home directory, which
/// names the user who built it.
fn rustflags_hiding_home(home: &str, encoded: Option<&str>, plain: Option<&str>) -> String {
    let mut flags: Vec<&str> = match (encoded, plain) {
        (Some(encoded), _) => encoded.split('\x1f').collect(),
        (None, Some(plain)) => plain.split_whitespace().collect(),
        (None, None) => Vec::new(),
    };
    flags.retain(|flag| !flag.is_empty());
    let remap = format!("--remap-path-prefix={home}=~");
    flags.push(&remap);
    flags.join("\x1f")
}

/// Where cargo puts build output, honouring `CARGO_TARGET_DIR` and
/// `build.target-dir`.
fn target_directory(cargo: &OsString, root: &Path) -> Result<PathBuf> {
    let out = Command::new(cargo)
        .current_dir(root)
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()
        .context("running `cargo metadata`")?;
    if !out.status.success() {
        bail!(
            "`cargo metadata` failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    target_directory_of(&out.stdout)
}

fn target_directory_of(metadata: &[u8]) -> Result<PathBuf> {
    let metadata: serde_json::Value =
        serde_json::from_slice(metadata).context("parsing `cargo metadata` output")?;
    metadata["target_directory"]
        .as_str()
        .map(PathBuf::from)
        .context("`cargo metadata` names no target_directory")
}

fn check_versions(root: &Path) -> Result<()> {
    let lock = std::fs::read_to_string(root.join("Cargo.lock"))
        .context("reading Cargo.lock to check the wasm-bindgen version")?;
    let Some(locked) = locked_version(&lock, "wasm-bindgen") else {
        bail!("Cargo.lock names no wasm-bindgen; is {EDITOR} still in the workspace?");
    };

    let out = Command::new("wasm-bindgen")
        .arg("--version")
        .output()
        .context("running `wasm-bindgen --version` — is it on PATH? (nix develop)")?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let cli = stdout.split_whitespace().nth(1).unwrap_or("").trim();

    if cli != locked {
        bail!(
            "wasm-bindgen CLI is {cli}, but Cargo.lock pins the crate at {locked}.\n\
             The generated glue only loads against its own runtime. Move the \
             `wasm-bindgen` pin in Cargo.toml to {cli}, or update the dev \
             shell's nixpkgs so the CLI is {locked}."
        );
    }
    Ok(())
}

fn locked_version(lock: &str, name: &str) -> Option<String> {
    let mut in_block = false;
    for line in lock.lines() {
        let line = line.trim();
        if line == "[[package]]" {
            in_block = false;
        } else if line == format!("name = \"{name}\"") {
            in_block = true;
        } else if in_block && let Some(rest) = line.strip_prefix("version = ") {
            return Some(rest.trim_matches('"').to_string());
        }
    }
    None
}

const PACKAGE_JSON: &str = r#"{
  "name": "@catchlight/wasm",
  "version": "0.1.0",
  "private": true,
  "type": "module",
  "main": "catchlight.js",
  "types": "catchlight.d.ts",
  "sideEffects": [
    "./catchlight.js",
    "./player.js",
    "./clp.js",
    "./snippets/*"
  ]
}
"#;

pub fn run_to_completion(cmd: &mut Command, what: &str) -> Result<()> {
    let status = cmd.status().with_context(|| format!("spawning {what}"))?;
    if !status.success() {
        bail!("{what} failed with {status}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_version_reads_the_block_it_names() {
        let lock = r#"
[[package]]
name = "serde"
version = "1.0.228"

[[package]]
name = "wasm-bindgen"
version = "0.2.121"
dependencies = []
"#;
        assert_eq!(
            locked_version(lock, "wasm-bindgen").as_deref(),
            Some("0.2.121")
        );
        assert_eq!(locked_version(lock, "serde").as_deref(), Some("1.0.228"));
        assert_eq!(locked_version(lock, "nope"), None);
    }

    #[test]
    fn the_home_directory_is_hidden_after_the_flags_the_environment_gave() {
        let remap = "--remap-path-prefix=/home/user=~";
        assert_eq!(rustflags_hiding_home("/home/user", None, None), remap);
        assert_eq!(
            rustflags_hiding_home("/home/user", None, Some("-C debuginfo=1 ")),
            format!("-C\x1fdebuginfo=1\x1f{remap}")
        );
        // The encoded form wins over the plain one, as it does in cargo.
        assert_eq!(
            rustflags_hiding_home("/home/user", Some("--cfg\x1fa b"), Some("-g")),
            format!("--cfg\x1fa b\x1f{remap}")
        );
    }

    #[test]
    fn the_target_directory_comes_from_cargo_metadata() {
        let metadata = br#"{"packages":[],"target_directory":"/elsewhere/target","version":1}"#;
        assert_eq!(
            target_directory_of(metadata).unwrap(),
            Path::new("/elsewhere/target")
        );
        assert!(target_directory_of(b"{}").is_err());
    }

    #[test]
    fn locked_version_does_not_leak_across_blocks() {
        // A dependency list mentioning the name must not be read as its block.
        let lock = r#"
[[package]]
name = "wasm-bindgen-macro"
version = "9.9.9"

[[package]]
name = "wasm-bindgen"
version = "0.2.121"
"#;
        assert_eq!(
            locked_version(lock, "wasm-bindgen").as_deref(),
            Some("0.2.121")
        );
    }
}
