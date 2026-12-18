use catchlight_project::{
    BlobHash, Change, FORMAT, Opening, Project, ProjectError, ProjectStore, Record, Revision,
    StoreError, check, collect_garbage,
};
use catchlight_project_file::ClpFile;

// The single-model writer at 1136bca, with an unknown section in a blob.
fn fixture() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/single-model-v1.clp")
}

#[test]
fn opening_is_read_only_and_a_failed_upgrade_can_be_retried() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("early.clp");
    std::fs::copy(fixture(), &path).unwrap();

    let reader = ClpFile::open_read_only(&path).unwrap();
    let before = reader.read(&Opening::queries()).unwrap();
    let opening = Opening::new(before.clone()).unwrap();
    assert_eq!(opening.format(), 1);
    assert!(opening.needs_migration());
    assert_eq!(opening.blobs(), &[BlobHash::of(b"abc")]);
    assert!(check(&reader).unwrap().unnamed.is_empty());
    assert!(matches!(
        collect_garbage(&reader),
        Err(ProjectError::OlderFormat { found: 1 })
    ));

    let (mut project, contents) = Project::open(&reader).unwrap();
    assert!(project.needs_migration());
    let (id, held) = contents.models.first_key_value().unwrap();
    assert_eq!(id.as_str(), "m1");
    assert_eq!(held.name, "model");
    assert_eq!(held.model.root().unwrap().as_str(), "root");
    assert_eq!(&*held.model.unknown_sections()[0].data, b"abc");
    assert!(matches!(
        project.save(&reader, &contents),
        Err(ProjectError::Store(StoreError::ReadOnly))
    ));
    assert_eq!(reader.read(&Opening::queries()).unwrap(), before);
    drop(reader);

    let writer = ClpFile::open(&path).unwrap();
    let saved = project.save(&writer, &contents).unwrap();
    assert_eq!(saved.revision, Revision(2));
    assert_eq!(saved.blobs, 0);
    assert!(!project.needs_migration());
    assert!(project.plan(&contents).unwrap().is_none());
    drop(writer);

    let file = ClpFile::open(&path).unwrap();
    let opening = Opening::new(file.read(&Opening::queries()).unwrap()).unwrap();
    assert_eq!(opening.format(), FORMAT);
    assert!(!opening.needs_migration());
    assert!(collect_garbage(&file).unwrap().is_empty());
    let (mut reopened, after) = Project::open(&file).unwrap();
    assert!(reopened.plan(&after).unwrap().is_none());
    assert!(held.model.authored_eq(&after.models[id].model).unwrap());
}

#[test]
fn the_first_edit_and_migration_share_a_commit() {
    let file = ClpFile::from_bytes(&std::fs::read(fixture()).unwrap()).unwrap();
    let (mut project, mut contents) = Project::open(&file).unwrap();
    contents.models.values_mut().next().unwrap().name = "Edited".into();
    let plan = project.plan(&contents).unwrap().unwrap();
    assert_eq!(plan.expected, Revision(1));
    let names = plan
        .changes
        .iter()
        .filter(|change| matches!(change, Change::Put(record) if record.collection == "models"));
    assert_eq!(names.count(), 1);
    let revision = file.commit(plan.expected, &plan.changes).unwrap();
    project.saved(plan, revision);
    assert_eq!(revision, Revision(2));
    assert!(project.plan(&contents).unwrap().is_none());
    let (_, after) = Project::open(&file).unwrap();
    assert_eq!(after.models.values().next().unwrap().name, "Edited");
}

#[test]
fn mixed_layouts_fail_without_touching_the_store() {
    let file = ClpFile::from_bytes(&std::fs::read(fixture()).unwrap()).unwrap();
    let extra = Change::Put(Record {
        collection: "models".into(),
        key: "m1".into(),
        value: b"\xa1dnameeother".to_vec(),
    });
    file.commit(Revision(1), &[extra]).unwrap();
    let before = file.read(&Opening::queries()).unwrap();
    assert!(matches!(
        Project::open(&file),
        Err(ProjectError::BadRecord { .. })
    ));
    assert_eq!(file.read(&Opening::queries()).unwrap(), before);
}
