#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

//! `migrate` and the warnings every command prints for a file in an older
//! format.

mod common;
#[path = "../../../tests/support/v5_spine.rs"]
mod v5;

use std::process::Command;

use catchlight_core::Model;
use catchlight_core::formats::{clm, container};

use common::{bin, copy_fixture, read, tmp};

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

#[test]
fn migrate_writes_the_current_format_and_prints_what_it_changed() {
    let dir = tmp("migrate-v5");
    let old = dir.join("old.clm");
    std::fs::write(&old, v5::file()).unwrap();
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
        format!("{}: format 5 -> 6, 1 warning\n", old.display())
    );
    assert_eq!(
        stderr,
        format!("warning: {}: {}\n", old.display(), v5::WARNING)
    );
    assert_eq!(read(&old), v5::file(), "the input is left alone");
    let written = read(&new);
    assert_eq!(version(&written), clm::FORMAT_VERSION);
    let model = Model::from_clm_bytes(&written).unwrap();
    assert!(model.migration_warnings().is_empty());
    assert_eq!(model.node_count(), 2);

    let (code, stdout, stderr) = run(&["migrate".as_ref(), new.as_ref()]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stdout, format!("{}: already format 6\n", new.display()));
    assert!(stderr.is_empty(), "{stderr}");
    assert_eq!(read(&new), written, "a current file is left as it is");
}

#[test]
fn migrating_in_place_replaces_the_file() {
    let dir = tmp("migrate-in-place");
    let path = dir.join("model.clm");
    std::fs::write(&path, v5::file()).unwrap();
    let migrated = catchlight_cli::migrate::run(&path, None).unwrap();
    assert_eq!((migrated.from, migrated.warnings), (5, 1));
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
fn a_reading_command_on_an_older_file_warns_and_still_succeeds() {
    let dir = tmp("migrate-read");
    let old = dir.join("old.clm");
    std::fs::write(&old, v5::file()).unwrap();
    let (code, stdout, stderr) = run(&["storage".as_ref(), old.as_ref()]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("\"format_version\": 5"), "{stdout}");
    assert_eq!(
        stderr,
        format!("warning: {}: {}\n", old.display(), v5::WARNING)
    );
    assert_eq!(read(&old), v5::file(), "reading wrote nothing");
}
