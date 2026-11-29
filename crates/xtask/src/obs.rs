//! Builds the Catchlight OBS plugin and lays it out the way OBS loads it,
//! optionally into the user's OBS plugin directory.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

const NAME: &str = "catchlight-obs";

pub fn run(args: &[String]) -> Result<()> {
    let mut install = false;
    for arg in args {
        match arg.as_str() {
            "--install" => install = true,
            other => bail!("unexpected argument: {other}"),
        }
    }
    let root = crate::workspace_root()?;
    let mut build = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    build
        .current_dir(&root)
        .args(["build", "--release", "-p", NAME]);
    crate::wasm::run_to_completion(&mut build, "cargo build")?;

    let out = root.join("target").join("obs-plugin");
    let plugin = layout(&root.join("target/release"), &out)?;
    eprintln!("wrote {}", plugin.display());
    if install {
        let plugins = plugin_dir()?;
        let target = plugins.join(plugin.file_name().context("a plugin has a name")?);
        if target.exists() {
            std::fs::remove_dir_all(&target)
                .with_context(|| format!("removing the old {}", target.display()))?;
        }
        copy_tree(&plugin, &target)?;
        eprintln!("installed {}; restart OBS to load it", target.display());
    }
    Ok(())
}

/// Where OBS looks for the user's plugins.
fn plugin_dir() -> Result<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    Ok(if cfg!(target_os = "macos") {
        home.join("Library/Application Support/obs-studio/plugins")
    } else {
        home.join(".config/obs-studio/plugins")
    })
}

/// OBS 28 and later on macOS load `.plugin` bundles.
#[cfg(target_os = "macos")]
fn layout(release: &Path, out: &Path) -> Result<PathBuf> {
    let bundle = out.join(format!("{NAME}.plugin"));
    if bundle.exists() {
        std::fs::remove_dir_all(&bundle)?;
    }
    let contents = bundle.join("Contents");
    std::fs::create_dir_all(contents.join("MacOS"))?;
    let binary = contents.join("MacOS").join(NAME);
    std::fs::copy(release.join("libcatchlight_obs.dylib"), &binary)
        .context("copying the plugin library")?;
    std::fs::write(contents.join("Info.plist"), info_plist())?;
    relink_system_libraries(&binary)?;
    let mut sign = Command::new("codesign");
    sign.args(["--force", "--sign", "-"]).arg(&bundle);
    crate::wasm::run_to_completion(&mut sign, "codesign")?;
    Ok(bundle)
}

#[cfg(not(target_os = "macos"))]
fn layout(release: &Path, out: &Path) -> Result<PathBuf> {
    let plugin = out.join(NAME);
    let bin = plugin.join("bin/64bit");
    std::fs::create_dir_all(&bin)?;
    std::fs::copy(
        release.join("libcatchlight_obs.so"),
        bin.join(format!("{NAME}.so")),
    )
    .context("copying the plugin library")?;
    Ok(plugin)
}

#[cfg(target_os = "macos")]
fn info_plist() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleExecutable</key>
	<string>{NAME}</string>
	<key>CFBundleIdentifier</key>
	<string>dev.catchlight.obs</string>
	<key>CFBundleName</key>
	<string>{NAME}</string>
	<key>CFBundlePackageType</key>
	<string>BNDL</string>
	<key>CFBundleShortVersionString</key>
	<string>{version}</string>
	<key>CFBundleVersion</key>
	<string>{version}</string>
	<key>LSMinimumSystemVersion</key>
	<string>12.0</string>
</dict>
</plist>
"#,
        version = env!("CARGO_PKG_VERSION"),
    )
}

/// A Nix toolchain links libraries such as libiconv from the store, which
/// another Mac does not have; every one of them also ships with macOS.
#[cfg(target_os = "macos")]
fn relink_system_libraries(binary: &Path) -> Result<()> {
    // The build path would otherwise be the library's own name.
    let mut id = Command::new("install_name_tool");
    id.args(["-id", &format!("@rpath/{NAME}")]).arg(binary);
    crate::wasm::run_to_completion(&mut id, "install_name_tool")?;
    let output = Command::new("otool")
        .arg("-L")
        .arg(binary)
        .output()
        .context("running otool")?;
    let listing = String::from_utf8_lossy(&output.stdout);
    for line in listing.lines().skip(1) {
        let Some(path) = line.split_whitespace().next() else {
            continue;
        };
        if !path.starts_with("/nix/store/") {
            continue;
        }
        let Some(file) = Path::new(path).file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let system = format!("/usr/lib/{file}");
        let mut change = Command::new("install_name_tool");
        change.args(["-change", path, &system]).arg(binary);
        crate::wasm::run_to_completion(&mut change, "install_name_tool")?;
    }
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)
                .with_context(|| format!("copying {}", entry.path().display()))?;
        }
    }
    Ok(())
}
