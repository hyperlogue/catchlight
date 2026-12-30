#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

//! `migrate`, and what every command says of a file in an older format.

mod common;

use std::process::Command;

use catchlight_core::formats::{clm, container};

use common::{bin, copy_fixture, models_dir, read, tmp};

fn run(args: &[&std::ffi::OsStr]) -> (i32, String, String) {
    let out = Command::new(bin()).args(args).output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

fn version(bytes: &[u8]) -> u16 {
    container::read(bytes, &clm::MAGIC).unwrap().version
}

/// `two_param_grid.clm` as format 6 wrote it, copied into `dir`.
fn format_6(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("old.clm");
    std::fs::copy(
        models_dir().join("legacy/format6_two_param_grid.clm"),
        &path,
    )
    .unwrap();
    path
}

#[test]
fn migrate_writes_what_the_current_writer_writes() {
    let dir = tmp("migrate-v6");
    let old = format_6(&dir);
    let before = read(&old);
    let new = dir.join("new.clm");
    let (code, stdout, stderr) = run(&[
        "migrate".as_ref(),
        old.as_ref(),
        "-o".as_ref(),
        new.as_ref(),
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        stdout,
        format!("{}: format 6 -> 7, 0 warnings\n", old.display())
    );
    assert!(stderr.is_empty(), "{stderr}");
    assert_eq!(read(&old), before, "the input is left alone");
    let written = read(&new);
    assert_eq!(written, read(&models_dir().join("two_param_grid.clm")));

    let (code, stdout, stderr) = run(&["migrate".as_ref(), new.as_ref()]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stdout, format!("{}: already format 7\n", new.display()));
    assert!(stderr.is_empty(), "{stderr}");
    assert_eq!(read(&new), written, "a current file is left as it is");
}

#[test]
fn migrating_in_place_replaces_the_file() {
    let dir = tmp("migrate-in-place");
    let path = format_6(&dir);
    let migrated = catchlight_cli::migrate::run(&path, None).unwrap();
    assert_eq!((migrated.from, migrated.warnings), (6, 0));
    assert_eq!(version(&read(&path)), clm::FORMAT_VERSION);
}

#[test]
fn a_current_file_is_copied_unchanged_to_the_output() {
    let dir = tmp("migrate-current");
    let path = copy_fixture("welded_seam", &dir);
    let out = dir.join("copy.clm");
    let migrated = catchlight_cli::migrate::run(&path, Some(&out)).unwrap();
    assert_eq!((migrated.from, migrated.warnings), (clm::FORMAT_VERSION, 0));
    assert_eq!(read(&out), read(&path));
}

#[test]
fn a_reading_command_takes_an_older_file_and_leaves_it() {
    let dir = tmp("migrate-read");
    let old = format_6(&dir);
    let before = read(&old);
    let (code, stdout, stderr) = run(&["storage".as_ref(), old.as_ref()]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("\"format_version\": 6"), "{stdout}");
    assert_eq!(read(&old), before, "reading wrote nothing");
}

#[test]
fn a_format_5_file_is_refused_with_the_release_that_reads_it() {
    let dir = tmp("migrate-v5");
    let old = format_6(&dir);
    let mut bytes = read(&old);
    bytes[8..10].copy_from_slice(&5u16.to_le_bytes());
    std::fs::write(&old, &bytes).unwrap();
    for command in ["migrate", "storage", "bounds"] {
        let (code, stdout, stderr) = run(&[command.as_ref(), old.as_ref()]);
        assert_eq!((code, stdout.as_str()), (2, ""), "{stderr}");
        assert!(stderr.contains("catchlight-cli 0.16"), "{stderr}");
    }
    assert_eq!(read(&old), bytes);
}
