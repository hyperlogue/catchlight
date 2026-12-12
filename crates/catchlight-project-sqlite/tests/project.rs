#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]
//! `tests/models/*.clm` and `assets/characters/*.clm` are Git LFS objects.

use std::path::Path;
use std::time::Instant;

use catchlight_core::Model;
use catchlight_project::{Contents, Project, ProjectStore, Query, Revision};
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
