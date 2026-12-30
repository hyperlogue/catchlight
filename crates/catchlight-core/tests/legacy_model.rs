#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]
//! The committed model in an older format.

use std::path::Path;

use catchlight_core::formats::clm::{self, MigrationWarning};
use catchlight_core::formats::container;
use catchlight_core::{Model, NodeId};

fn committed(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/models")
        .join(name);
    let bytes = std::fs::read(&path).unwrap();
    assert!(
        !bytes.starts_with(b"version https://git-lfs"),
        "{} is a Git LFS pointer; fetch it with `git lfs pull`",
        path.display()
    );
    bytes
}

/// `format6_two_param_grid.clm` is `two_param_grid.clm` as format 6 wrote it.
#[test]
fn the_format_6_model_reads_and_writes_as_the_current_one() {
    let old = committed("legacy/format6_two_param_grid.clm");
    let current = committed("two_param_grid.clm");
    let version = |bytes| container::read(bytes, &clm::MAGIC).unwrap().version;
    assert_eq!((version(&old), version(&current)), (6, clm::FORMAT_VERSION));

    let read = clm::decode(&old).unwrap();
    assert!(read.migration_warnings.is_empty());
    assert_eq!(read, clm::decode(&current).unwrap());
    let model = Model::from_clm_bytes(&old).unwrap();
    assert_eq!(model.to_clm_bytes().unwrap(), current);
}

#[test]
fn a_model_tells_what_a_migration_changed_until_it_is_saved() {
    let mut file = clm::decode(&committed("legacy/format6_two_param_grid.clm")).unwrap();
    let warning = MigrationWarning {
        nodes: vec![NodeId::new("root").unwrap()],
        message: "Moved the root.".into(),
    };
    file.migration_warnings.push(warning.clone());
    let model = Model::from_clm_file(&file).unwrap();
    assert_eq!(model.migration_warnings(), [warning]);
    let saved = Model::from_clm_bytes(&model.to_clm_bytes().unwrap()).unwrap();
    assert!(saved.migration_warnings().is_empty());
}
