#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]
//! `tests/models/*.clm` and `assets/characters/*.clm` are Git LFS objects.

use std::path::Path;
use std::time::Instant;

use catchlight_core::Model;
use catchlight_project::{Contents, File, Project, ProjectStore, Query, Revision};
use catchlight_project_sqlite::ClpFile;

fn model(path: &str) -> Model {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Model::from_clm_bytes(&std::fs::read(path).unwrap()).unwrap()
}

fn one(model: &Model) -> Contents {
    Contents::of("model", model.clone())
}

fn open(store: &dyn ProjectStore) -> (Project, Model) {
    let (project, contents) = Project::open(store).unwrap();
    assert_eq!(contents.models.len(), 1);
    let held = contents.models.into_values().next().unwrap();
    (project, held.model)
}

#[test]
fn a_project_saved_to_a_clp_file_reopens_with_its_edits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let mut model = model("tests/models/two_param_grid.clm");

    let file = ClpFile::create(&path).unwrap();
    let mut project = Project::create(&file, &one(&model)).unwrap();
    let param = model.param_ids()[0].clone();
    let max = model.param(&param).unwrap().max;
    model.set_param_default(&param, max).unwrap();
    assert_eq!(
        project.save(&file, &one(&model)).unwrap().revision,
        Revision(2)
    );
    drop(file);

    let file = ClpFile::open(&path).unwrap();
    let (mut project, reopened) = open(&file);
    assert_eq!(project.revision(), Revision(2));
    assert!(model.authored_eq(&reopened).unwrap());
    assert!(project.plan(&one(&reopened)).unwrap().is_none());
}

#[test]
fn a_models_files_reopen_from_a_clp_file_the_large_ones_when_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let small = b"{}".to_vec();
    let large: Vec<u8> = (0..100_000u32).map(|i| (i * 7) as u8).collect();
    let mut contents = one(&model("tests/models/two_param_grid.clm"));
    let id = contents.models.keys().next().unwrap().clone();
    let files = &mut contents.models.get_mut(&id).unwrap().files;
    files.put("review.json", small.clone()).unwrap();
    files.put("versions/chunks/big", large.clone()).unwrap();
    Project::create(&ClpFile::create(&path).unwrap(), &contents).unwrap();

    let file = ClpFile::open(&path).unwrap();
    let (mut project, opened) = Project::open(&file).unwrap();
    let files = &opened.models[&id].files;
    assert_eq!(files.get("review.json"), Some(&File::Held(small.into())));
    let big = files.get("versions/chunks/big").unwrap();
    assert!(matches!(big, File::Stored { len: 100_000, .. }), "{big:?}");
    assert_eq!(*big.bytes(&file).unwrap(), *large);
    assert!(project.plan(&opened).unwrap().is_none());
}

#[test]
#[ignore = "timing measurement; prints what saving a real character costs"]
fn what_saving_a_character_costs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lan.clp");
    let clm = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan.clm");
    let mut model = model("assets/characters/lan.clm");
    println!(".clm: {} bytes", std::fs::metadata(clm).unwrap().len());

    let file = ClpFile::create(&path).unwrap();
    let started = Instant::now();
    let mut project = Project::create(&file, &one(&model)).unwrap();
    println!("create: {:?}", started.elapsed());

    for collection in [
        "model",
        "model.node",
        "model.param",
        "model.binding",
        "model.texture",
    ] {
        let records = file.read(&[Query::all(collection)]).unwrap().records;
        let sizes: Vec<usize> = records.iter().map(|record| record.value.len()).collect();
        println!(
            "{collection}: {} records, {} bytes, largest {}",
            sizes.len(),
            sizes.iter().sum::<usize>(),
            sizes.iter().max().unwrap_or(&0)
        );
    }

    let started = Instant::now();
    assert!(project.plan(&one(&model)).unwrap().is_none());
    println!("plan, nothing changed: {:?}", started.elapsed());

    let param = model.param_ids()[0].clone();
    let max = model.param(&param).unwrap().max;
    model.set_param_default(&param, max).unwrap();
    let started = Instant::now();
    let saved = project.save(&file, &one(&model)).unwrap();
    println!("save, one parameter: {:?}, {saved:?}", started.elapsed());

    let binding = model
        .bindings()
        .max_by_key(|binding| {
            binding
                .key_positions()
                .iter()
                .map(Vec::len)
                .product::<usize>()
        })
        .unwrap()
        .key()
        .clone();
    model.invert_binding(&binding).unwrap();
    let started = Instant::now();
    let saved = project.save(&file, &one(&model)).unwrap();
    println!(
        "save, one binding inverted: {:?}, {saved:?}",
        started.elapsed()
    );

    drop(file);
    println!(".clp: {} bytes", std::fs::metadata(&path).unwrap().len());
    let started = Instant::now();
    let file = ClpFile::open(&path).unwrap();
    let (_, reopened) = open(&file);
    println!("open: {:?}", started.elapsed());
    assert!(model.authored_eq(&reopened).unwrap());
}
