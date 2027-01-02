//! Builds the generated, uncommitted `@catchlight/wasm` package.
//!
//! The `wasm-bindgen` CLI must match the crate version exactly; a mismatch
//! otherwise surfaces only in the browser as an unresolved import.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

const OUT_DIR: &str = "packages/wasm";
const EDITOR: &str = "catchlight-editor-wasm";
const PLAYER: &str = "catchlight-player-wasm";
/// Loaded only to read or write a `.clp`, so SQLite stays out of the others.
const CLP: &str = "catchlight-project-wasm";
const MESH: &str = "catchlight-mesh-wasm";
const TARGET: &str = "wasm32-unknown-unknown";
/// `wasm-release` under its own name, so cargo keeps the crates of both: it
/// recompiles all of them whenever a profile's rustflags change.
const SIMD_PROFILE: &str = "wasm-release-simd";
/// The bytes of a module whose one function uses SIMD and then a tail call, for
/// a browser to accept or refuse.
///
/// Safari has SIMD since 16.4, but iPhones computed wrong floats with it in 16.4
/// and 16.5. Asking for tail calls too, which it has since 18.2, keeps those out.
const SIMD_PROBE: &str = "0, 97, 115, 109, 1, 0, 0, 0, 1, 5, 1, 96, 0, 1, 123, 3, 2, 1, 0, 10, \
                          13, 1, 11, 0, 65, 0, 253, 15, 253, 98, 26, 18, 0, 11";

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
    let target_dir = target_directory(&cargo, &root)?.join(TARGET);
    let out = root.join(OUT_DIR);
    std::fs::create_dir_all(&out)?;
    // Build separately so editor-only dependency features stay out of the player.
    for (crate_name, name) in [
        (EDITOR, "catchlight"),
        (PLAYER, "player"),
        (CLP, "clp"),
        (MESH, "mesh"),
    ] {
        let wasm = compile(&cargo, &root, &target_dir, profile, crate_name)?;
        // `--target bundler` is what Vite consumes: ESM with a `.wasm` import the
        // bundler resolves, rather than a fetch the page has to sequence itself.
        // Game plugins load the module themselves, including in desktop WebViews,
        // and the player's loader chooses between two files.
        let target = if matches!(crate_name, PLAYER | MESH) {
            "web"
        } else {
            "bundler"
        };
        bindgen(&root, &wasm, profile, target, name, &out)?;
        report(&out, name, profile)?;
    }
    if profile != "debug" {
        let wasm = compile(&cargo, &root, &target_dir, SIMD_PROFILE, PLAYER)?;
        add_simd_player(&root, &wasm, &out)?;
    }
    share_player_module(&out)?;
    std::fs::write(out.join("package.json"), PACKAGE_JSON)?;
    Ok(())
}

/// Builds `crate_name` and answers where its WASM is.
fn compile(
    cargo: &OsString,
    root: &Path,
    target_dir: &Path,
    profile: &str,
    crate_name: &str,
) -> Result<PathBuf> {
    let mut build = Command::new(cargo);
    build
        .current_dir(root)
        .args(["build", "--locked", "-p", crate_name, "--target", TARGET]);
    if profile != "debug" {
        build.args(["--profile", profile]);
    }
    let mut ours = Vec::new();
    if let Some(home) = std::env::home_dir().as_deref().and_then(Path::to_str) {
        // A panic message keeps its source path in the binary, release builds
        // included, and a dependency's is absolute under the home directory,
        // which names the user who built it.
        ours.push(format!("--remap-path-prefix={home}=~"));
    }
    if profile == SIMD_PROFILE {
        ours.push("-Ctarget-feature=+simd128".to_owned());
    }
    let given = |name| std::env::var(name).ok();
    build.env(
        "CARGO_ENCODED_RUSTFLAGS",
        rustflags(
            given("CARGO_ENCODED_RUSTFLAGS").as_deref(),
            given("RUSTFLAGS").as_deref(),
            &ours,
        ),
    );
    run_to_completion(&mut build, "cargo build")?;
    Ok(target_dir
        .join(profile)
        .join(crate_name.replace('-', "_"))
        .with_extension("wasm"))
}

/// Writes the JavaScript of `wasm`, its types and the module itself to `out`.
fn bindgen(
    root: &Path,
    wasm: &Path,
    profile: &str,
    target: &str,
    name: &str,
    out: &Path,
) -> Result<()> {
    let mut bindgen = Command::new("wasm-bindgen");
    bindgen
        .current_dir(root)
        .args(["--target", target, "--out-name", name, "--out-dir"])
        .arg(out)
        .arg(wasm);
    if profile != "debug" {
        // A quarter of the file, and only used to name functions in a trap.
        bindgen.arg("--remove-name-section");
    }
    run_to_completion(&mut bindgen, "wasm-bindgen")
}

fn report(out: &Path, name: &str, profile: &str) -> Result<()> {
    let bytes = std::fs::metadata(out.join(format!("{name}_bg.wasm")))?.len();
    eprintln!(
        "wrote {OUT_DIR}/{name} ({profile}, {:.1} MiB wasm)",
        bytes as f64 / (1024.0 * 1024.0)
    );
    Ok(())
}

/// Puts the player's SIMD build, `wasm`, beside the plain one in `out`, for
/// the loader there to choose between. One file cannot serve every browser,
/// since a browser refuses a whole module over one instruction it does not know.
fn add_simd_player(root: &Path, wasm: &Path, out: &Path) -> Result<()> {
    let own = wasm.with_file_name("bindgen");
    bindgen(root, wasm, SIMD_PROFILE, "web", "player", &own)?;
    let loader = std::fs::read_to_string(out.join("player.js"))?;
    ensure!(
        std::fs::read_to_string(own.join("player.js"))? == loader,
        "wasm-bindgen wrote a different player.js for the SIMD build, so the two \
         builds cannot share one"
    );
    std::fs::copy(own.join("player_bg.wasm"), out.join("player_simd_bg.wasm"))?;
    std::fs::write(out.join("player.js"), choosing_simd(&loader)?)?;
    report(out, "player_simd", SIMD_PROFILE)
}

/// The player's `loader`, fetching the SIMD build by default wherever the
/// browser accepts [`SIMD_PROBE`].
fn choosing_simd(loader: &str) -> Result<String> {
    const PLAIN: &str = "new URL('player_bg.wasm', import.meta.url)";
    let (before, after) = loader
        .split_once(PLAIN)
        .filter(|(_, after)| !after.contains(PLAIN))
        .context("player.js does not name its default file once, as wasm-bindgen used to")?;
    // Whole `new URL` calls, because bundlers find the files by them.
    Ok(format!(
        "{before}WebAssembly.validate(new Uint8Array([{SIMD_PROBE}]))
            ? new URL('player_simd_bg.wasm', import.meta.url)
            : {PLAIN}{after}"
    ))
}

/// Has the player's loader give out the module it compiled, for the player to
/// decode textures with in workers.
fn share_player_module(out: &Path) -> Result<()> {
    let loader = std::fs::read_to_string(out.join("player.js"))?;
    ensure!(
        loader.contains("\n    wasmModule = module;\n"),
        "player.js does not keep its module in `wasmModule`, as wasm-bindgen used to"
    );
    let loader = format!("{loader}\nexport const compiledModule = () => wasmModule;\n");
    std::fs::write(out.join("player.js"), loader)?;
    let types = std::fs::read_to_string(out.join("player.d.ts"))?;
    let types =
        format!("{types}\nexport function compiledModule(): WebAssembly.Module | undefined;\n");
    std::fs::write(out.join("player.d.ts"), types)?;
    Ok(())
}

/// The rustflags a WASM build takes, in cargo's encoded form: those the
/// environment gave, then `ours`.
fn rustflags(encoded: Option<&str>, plain: Option<&str>, ours: &[String]) -> String {
    let mut flags: Vec<&str> = match (encoded, plain) {
        (Some(encoded), _) => encoded.split('\x1f').collect(),
        (None, Some(plain)) => plain.split_whitespace().collect(),
        (None, None) => Vec::new(),
    };
    flags.retain(|flag| !flag.is_empty());
    flags.extend(ours.iter().map(String::as_str));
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
    fn our_rustflags_follow_those_the_environment_gave() {
        let ours = ["--remap-path-prefix=/home/user=~".to_owned()];
        assert_eq!(rustflags(None, None, &ours), ours[0]);
        assert_eq!(
            rustflags(None, Some("-C debuginfo=1 "), &ours),
            format!("-C\x1fdebuginfo=1\x1f{}", ours[0])
        );
        // The encoded form wins over the plain one, as it does in cargo.
        assert_eq!(
            rustflags(Some("--cfg\x1fa b"), Some("-g"), &ours),
            format!("--cfg\x1fa b\x1f{}", ours[0])
        );
    }

    #[test]
    fn the_player_loader_chooses_only_its_default_file() {
        let default = "module_or_path = new URL('player_bg.wasm', import.meta.url);";
        let loader = format!("if (module_or_path === undefined) {{ {default} }}");
        let chosen = choosing_simd(&loader).unwrap();
        assert!(chosen.contains("? new URL('player_simd_bg.wasm', import.meta.url)"));
        assert!(chosen.ends_with(": new URL('player_bg.wasm', import.meta.url); }"));
        assert!(choosing_simd("").is_err());
        assert!(choosing_simd(&loader.repeat(2)).is_err());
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
