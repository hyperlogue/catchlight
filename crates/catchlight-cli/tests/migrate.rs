#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

//! `migrate` and the warnings every command prints for a file in an older
//! format.

mod common;
#[path = "../../../tests/support/v5_spine.rs"]
mod v5;

use std::process::Command;

use catchlight_core::Model;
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

fn warned(path: &std::path::Path, warnings: &[&str]) -> String {
    warnings
        .iter()
        .map(|w| format!("warning: {}: {w}\n", path.display()))
        .collect()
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
        format!("{}: format 5 -> 7, 2 warnings\n", old.display())
    );
    assert_eq!(stderr, warned(&old, &v5::WARNINGS));
    assert_eq!(read(&old), v5::file(), "the input is left alone");
    let written = read(&new);
    assert_eq!(version(&written), clm::FORMAT_VERSION);
    let model = Model::from_clm_bytes(&written).unwrap();
    assert!(model.migration_warnings().is_empty());
    assert_eq!(model.node_count(), 2);

    let (code, stdout, stderr) = run(&["migrate".as_ref(), new.as_ref()]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stdout, format!("{}: already format 7\n", new.display()));
    assert!(stderr.is_empty(), "{stderr}");
    assert_eq!(read(&new), written, "a current file is left as it is");
}

#[test]
fn a_format_6_file_migrates_silently_to_what_the_writer_writes() {
    let dir = tmp("migrate-v6");
    let old = models_dir().join("legacy/format6_two_param_grid.clm");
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
    assert_eq!(read(&new), read(&models_dir().join("two_param_grid.clm")));
}

#[test]
fn migrating_in_place_replaces_the_file() {
    let dir = tmp("migrate-in-place");
    let path = dir.join("model.clm");
    std::fs::write(&path, v5::file()).unwrap();
    let migrated = catchlight_cli::migrate::run(&path, None).unwrap();
    assert_eq!((migrated.from, migrated.warnings), (5, 2));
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
    assert_eq!(stderr, warned(&old, &v5::WARNINGS));
    assert_eq!(read(&old), v5::file(), "reading wrote nothing");
}

#[test]
fn a_hundred_spines_print_a_few_lines() {
    let dir = tmp("migrate-hundred");
    let old = dir.join("old.clm");
    std::fs::write(&old, v5::hundred()).unwrap();

    let (code, stdout, stderr) = run(&["storage".as_ref(), old.as_ref()]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stdout.is_empty());
    assert_eq!(stderr.lines().count(), v5::MOST_WARNINGS, "{stderr}");
    assert_eq!(stderr, warned(&old, &v5::HUNDRED));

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
        format!("{}: format 5 -> 7, 5 warnings\n", old.display())
    );
    assert_eq!(stderr, warned(&old, &v5::HUNDRED));
}

/// The committed format-5 model, through the real binary.
#[test]
fn the_committed_format_5_model_migrates_reads_and_diffs_clean() {
    let dir = tmp("migrate-legacy");
    let old = dir.join("format5_spines.clm");
    std::fs::copy(models_dir().join("legacy/format5_spines.clm"), &old).unwrap();
    let committed = read(&old);
    let expected = [
        "Removed 4 spines, \"Body\" (body), \"Arm\" (arm), \"Tail\" (tail) and 1 more: this \
         version of Catchlight has no spine nodes.",
        "The art beneath 3 spines, \"Body\" (body), \"Arm\" (arm) and \"Head\" (head), no longer \
         bends. The 3 nodes directly beneath them moved up, each to its nearest ancestor that \
         remains.",
        "Dropped 1 binding on spine \"Body\" (body); its params stay in the model.",
    ];

    let new = dir.join("migrated.clm");
    let (code, stdout, stderr) = run(&[
        "migrate".as_ref(),
        old.as_ref(),
        "-o".as_ref(),
        new.as_ref(),
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        stdout,
        format!("{}: format 5 -> 7, 3 warnings\n", old.display())
    );
    assert_eq!(stderr, warned(&old, &expected));
    assert_eq!(read(&old), committed, "the input is left alone");
    let written = read(&new);
    assert_eq!(version(&written), clm::FORMAT_VERSION);
    let model = Model::from_clm_bytes(&written).unwrap();
    assert!(model.migration_warnings().is_empty());
    assert_eq!(model.node_count(), 4);

    let (code, stdout, stderr) = run(&["bounds".as_ref(), old.as_ref()]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("\"torso\""), "{stdout}");
    assert_eq!(stderr, warned(&old, &expected));

    let again = dir.join("again.clm");
    let (code, _, stderr) = run(&[
        "migrate".as_ref(),
        old.as_ref(),
        "-o".as_ref(),
        again.as_ref(),
    ]);
    assert_eq!(code, 0, "{stderr}");
    let (code, stdout, stderr) = run(&["diff".as_ref(), new.as_ref(), again.as_ref()]);
    assert_eq!((code, stdout.as_str(), stderr.as_str()), (0, "", ""));
}
