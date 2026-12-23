#![cfg(feature = "cli")]
#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

use std::path::PathBuf;
use std::process::{Command, Output};

struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "catchlight-importer-cli-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_catchlight-importer"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn succeeded(result: &Output) {
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn inx_binary_writes_a_loadable_model_and_preserves_existing_outputs() {
    let dir = Workspace::new();
    let json = br#"{"nodes":{"name":"Root","type":"Node","children":[]},"param":[]}"#;
    let mut bytes = b"TRNSRTS\0".to_vec();
    bytes.extend((json.len() as u32).to_be_bytes());
    bytes.extend(json);
    bytes.extend(b"TEX_SECT");
    bytes.extend(0u32.to_be_bytes());
    std::fs::write(dir.0.join("input.inx"), bytes).unwrap();
    succeeded(&dir.run(&["input.inx", "-o", "input.clm"]));
    let saved = std::fs::read(dir.0.join("input.clm")).unwrap();
    let model = catchlight_core::Model::from_clm_bytes(&saved).unwrap();
    assert_eq!(model.node_count(), 1);
    assert!(!dir.run(&["input.inx"]).status.success());
    assert_eq!(std::fs::read(dir.0.join("input.clm")).unwrap(), saved);
    assert!(!dir.run(&["input.inx", "--invalid"]).status.success());
}

#[test]
fn help_does_not_require_input_and_missing_arguments_fail() {
    let dir = Workspace::new();
    let result = dir.run(&["--help"]);
    succeeded(&result);
    let help = String::from_utf8(result.stdout).unwrap();
    assert!(help.contains("INX"));
    for args in [&[][..], &["-o"][..]] {
        assert!(!dir.run(args).status.success());
    }
}

#[test]
fn magic_overrides_extensions_and_recognizes_extensionless_inx() {
    let dir = Workspace::new();
    let payload = b"{}";
    let mut inx = b"TRNSRTS\0".to_vec();
    inx.extend((payload.len() as u32).to_be_bytes());
    inx.extend(payload);
    inx.extend(b"TEX_SECT");
    inx.extend(0u32.to_be_bytes());
    for (i, name) in ["model", "wrong.zip", "model.INP", "inx", "-model.inx"]
        .into_iter()
        .enumerate()
    {
        std::fs::write(dir.0.join(name), &inx).unwrap();
        let out = format!("output-{i}.clm");
        succeeded(&dir.run(&["-o", &out, "--", name]));
        let bytes = std::fs::read(dir.0.join(&out)).unwrap();
        catchlight_core::Model::from_clm_bytes(&bytes).unwrap();
    }
    // Recognized CLM magic must not be sent back through the INX adapter.
    std::fs::copy(dir.0.join("output-0.clm"), dir.0.join("already.inx")).unwrap();
    let result = dir.run(&["already.inx"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("already a Catchlight"));
}

#[test]
fn unknown_content_fails_and_extension_hints_still_validate_the_format() {
    let dir = Workspace::new();
    std::fs::write(dir.0.join("unknown.bin"), b"not a model").unwrap();
    let result = dir.run(&["unknown.bin"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("cannot detect the format"));
    std::fs::write(dir.0.join("broken.INP"), b"not a model").unwrap();
    let result = dir.run(&["broken.INP"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Invalid magic bytes"));
}

#[cfg(unix)]
#[test]
fn non_utf8_input_paths_are_detected_by_content() {
    use std::os::unix::ffi::OsStringExt;
    let dir = Workspace::new();
    let name = std::ffi::OsString::from_vec(vec![b'm', 0xff]);
    let mut bytes = b"TRNSRTS\0".to_vec();
    bytes.extend(2u32.to_be_bytes());
    bytes.extend(b"{}");
    bytes.extend(b"TEX_SECT");
    bytes.extend(0u32.to_be_bytes());
    std::fs::write(dir.0.join(&name), bytes).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_catchlight-importer"))
        .arg(name)
        .args(["-o", "result.clm"])
        .current_dir(&dir.0)
        .output()
        .unwrap();
    succeeded(&result);
    catchlight_core::Model::from_clm_bytes(&std::fs::read(dir.0.join("result.clm")).unwrap())
        .unwrap();
}

#[cfg(unix)]
#[test]
fn outputs_take_the_umask_mode_and_a_refused_one_leaves_no_temporary_behind() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Workspace::new();
    let json = br#"{"nodes":{"name":"Root","type":"Node","children":[]},"param":[]}"#;
    let mut bytes = b"TRNSRTS\0".to_vec();
    bytes.extend((json.len() as u32).to_be_bytes());
    bytes.extend(json);
    bytes.extend(b"TEX_SECT");
    bytes.extend(0u32.to_be_bytes());
    std::fs::write(dir.0.join("input.inx"), bytes).unwrap();
    succeeded(&dir.run(&["input.inx", "-o", "out.clm"]));
    let mode = |name: &str| {
        std::fs::metadata(dir.0.join(name))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode("out.clm"), mode("input.inx"));

    assert!(!dir.run(&["input.inx", "-o", "out.clm"]).status.success());
    let mut names: Vec<_> = std::fs::read_dir(&dir.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["input.inx", "out.clm"]);
}
