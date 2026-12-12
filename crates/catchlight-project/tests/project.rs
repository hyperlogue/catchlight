#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]
//! `tests/models/*.clm` are Git LFS objects.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use catchlight_core::formats::clm::{TextureAlpha, TextureEncoding};
use catchlight_core::id::TexId;
use catchlight_core::{Model, ModelNodeKind, ModelTexture, NodeId};
use catchlight_project::{
    Change, Contents, MemoryStore, ModelId, Project, ProjectError, ProjectStore, Query, Record,
    Revision, StoreError,
};

fn models() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/models")
}

fn model(name: &str) -> Model {
    Model::from_clm_bytes(&std::fs::read(models().join(name)).unwrap()).unwrap()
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

fn a_part(model: &Model) -> NodeId {
    model
        .nodes_in_order()
        .into_iter()
        .find(|id| matches!(model.node(id).unwrap().kind, ModelNodeKind::Part(_)))
        .unwrap()
}

fn png(shade: u8) -> ModelTexture {
    let mut data = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(2, 2, image::Rgba([shade, shade, shade, 255]))
        .write_to(&mut data, image::ImageFormat::Png)
        .unwrap();
    ModelTexture {
        encoding: TextureEncoding::Png,
        alpha: TextureAlpha::Straight,
        data: Arc::from(data.into_inner()),
    }
}

#[test]
fn every_model_comes_back_as_it_went_in() {
    let mut seen = 0;
    for entry in std::fs::read_dir(models()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "clm") {
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        let before = Model::from_clm_bytes(&bytes).unwrap();
        let store = MemoryStore::new();
        Project::create(&store, &one(&before)).unwrap();
        let (_, after) = open(&store);
        assert!(before.authored_eq(&after).unwrap(), "{}", path.display());
        assert_eq!(
            before.to_clm_bytes().unwrap(),
            after.to_clm_bytes().unwrap(),
            "{}",
            path.display()
        );
        seen += 1;
    }
    assert!(seen > 5, "only {seen} models under {}", models().display());
}

#[test]
fn saving_an_unchanged_model_writes_nothing() {
    let model = model("welded_seam.clm");
    let store = MemoryStore::new();
    let mut project = Project::create(&store, &one(&model)).unwrap();
    assert_eq!(project.revision(), Revision(1));

    let again = project.save(&store, &one(&model)).unwrap();
    assert_eq!(
        (again.revision, again.records, again.blobs),
        (Revision(1), 0, 0)
    );

    let (mut reopened, same) = open(&store);
    assert!(reopened.plan(&one(&same)).unwrap().is_none());
}

#[test]
fn an_edit_writes_only_the_records_it_touched() {
    let mut model = model("two_param_grid.clm");
    let store = MemoryStore::new();
    let mut project = Project::create(&store, &one(&model)).unwrap();

    let param = model.param_ids()[0].clone();
    let (min, max) = {
        let p = model.param(&param).unwrap();
        (p.min, p.max)
    };
    model
        .set_param_default(&param, (min + max) / 2.0 + (max - min) / 8.0)
        .unwrap();
    let plan = project.plan(&one(&model)).unwrap().unwrap();
    assert_eq!(plan.blobs.len(), 0);
    let [
        Change::Put(Record {
            collection, key, ..
        }),
    ] = plan.changes.as_slice()
    else {
        panic!("{:?}", plan.changes);
    };
    assert_eq!(
        (collection.as_str(), key.as_str()),
        ("model.param", format!("m1/{param}").as_str())
    );

    let saved = project.save(&store, &one(&model)).unwrap();
    assert_eq!((saved.revision, saved.records), (Revision(2), 1));
    assert!(saved.record_bytes < 200, "{saved:?}");
    let (_, reopened) = open(&store);
    assert!(model.authored_eq(&reopened).unwrap());
}

#[test]
fn a_new_texture_is_one_new_blob_and_equal_bytes_are_kept_once() {
    let mut model = model("welded_seam.clm");
    let store = MemoryStore::new();
    let mut project = Project::create(&store, &one(&model)).unwrap();
    let before = store.list_blobs().unwrap().len();

    let part = a_part(&model);
    model
        .add_texture_with_id(TexId::new("new-one").unwrap(), &part, png(10))
        .unwrap();
    let saved = project.save(&store, &one(&model)).unwrap();
    assert_eq!(saved.blobs, 1);
    let (_, reopened) = open(&store);
    assert!(model.authored_eq(&reopened).unwrap());

    // The same picture under another Id, held in another allocation.
    model
        .add_texture_with_id(TexId::new("new-two").unwrap(), &part, png(10))
        .unwrap();
    let saved = project.save(&store, &one(&model)).unwrap();
    assert_eq!(saved.blobs, 0);
    assert!(store.list_blobs().unwrap().len() <= before + 1);
    let (_, reopened) = open(&store);
    assert!(model.authored_eq(&reopened).unwrap());
}

#[test]
fn deleting_a_node_deletes_its_records() {
    let mut model = model("welded_seam.clm");
    let store = MemoryStore::new();
    let mut project = Project::create(&store, &one(&model)).unwrap();

    let part = a_part(&model);
    model.delete_node(&part).unwrap();
    let plan = project.plan(&one(&model)).unwrap().unwrap();
    let gone = Change::Delete {
        collection: "model.node".to_string(),
        key: format!("m1/{part}"),
    };
    assert!(plan.changes.contains(&gone), "{:?}", plan.changes);
    project.save(&store, &one(&model)).unwrap();

    let nodes = store.read(&[Query::all("model.node")]).unwrap().records;
    assert!(
        nodes
            .iter()
            .all(|record| record.key != format!("m1/{part}"))
    );
    let (_, reopened) = open(&store);
    assert!(model.authored_eq(&reopened).unwrap());
}

#[test]
fn create_wants_an_empty_store_and_open_a_project() {
    let model = model("welded_seam.clm");
    let store = MemoryStore::new();
    assert!(matches!(
        Project::open(&store),
        Err(ProjectError::NoProject)
    ));

    Project::create(&store, &one(&model)).unwrap();
    assert!(matches!(
        Project::create(&store, &one(&model)),
        Err(ProjectError::AlreadyAProject)
    ));
}

#[test]
fn a_project_in_a_newer_format_is_refused() {
    let store = MemoryStore::new();
    Project::create(&store, &one(&model("welded_seam.clm"))).unwrap();
    let mut newer = Vec::new();
    // CBOR `{"format": 2}`.
    newer.extend_from_slice(&[0xa1, 0x66]);
    newer.extend_from_slice(b"format");
    newer.push(0x02);
    let put = Change::Put(Record {
        collection: "meta".to_string(),
        key: "format".to_string(),
        value: newer,
    });
    store.commit(Revision(1), &[put]).unwrap();
    assert!(matches!(
        Project::open(&store),
        Err(ProjectError::NewerFormat { found: 2 })
    ));
}

#[test]
fn a_project_missing_a_blob_does_not_open() {
    let store = MemoryStore::new();
    Project::create(&store, &one(&model("welded_seam.clm"))).unwrap();
    let blobs = store.list_blobs().unwrap();
    store.delete_blobs(&[blobs[0].hash]).unwrap();
    let Err(ProjectError::Store(StoreError::MissingBlob(hash))) = Project::open(&store) else {
        panic!("opened without a blob");
    };
    assert_eq!(hash, blobs[0].hash);
}

#[test]
fn a_save_against_a_store_someone_else_moved_is_a_conflict() {
    let mut model = model("two_param_grid.clm");
    let store = MemoryStore::new();
    let mut project = Project::create(&store, &one(&model)).unwrap();
    store.commit(Revision(1), &[]).unwrap();

    let param = model.param_ids()[0].clone();
    let max = model.param(&param).unwrap().max;
    model.set_param_default(&param, max).unwrap();
    assert!(matches!(
        project.save(&store, &one(&model)),
        Err(ProjectError::Store(StoreError::Conflict { .. }))
    ));
    // Nothing was taken as saved: the change is still to write.
    assert!(project.plan(&one(&model)).unwrap().is_some());
}

#[test]
fn a_whole_project_checks_clean_and_a_broken_one_says_what_is_wrong() {
    let store = MemoryStore::new();
    Project::create(&store, &one(&model("welded_seam.clm"))).unwrap();
    let checked = catchlight_project::check(&store).unwrap();
    assert_eq!(checked.problems, Vec::<String>::new());
    assert!(checked.unnamed.is_empty());
    assert!(checked.records > 3 && checked.blobs > 0);

    let lost = store.list_blobs().unwrap()[0].hash;
    store.delete_blobs(&[lost]).unwrap();
    let checked = catchlight_project::check(&store).unwrap();
    assert_eq!(checked.problems, [format!("blob {lost} is missing")]);

    let empty = MemoryStore::new();
    let checked = catchlight_project::check(&empty).unwrap();
    assert_eq!(checked.problems, ["there is no project here"]);
}

#[test]
fn garbage_is_the_blobs_no_record_names() {
    let mut model = model("welded_seam.clm");
    let store = MemoryStore::new();
    let mut project = Project::create(&store, &one(&model)).unwrap();
    assert!(
        catchlight_project::collect_garbage(&store)
            .unwrap()
            .is_empty()
    );

    let part = a_part(&model);
    let id = TexId::new("passing").unwrap();
    let texture = png(77);
    let hash = catchlight_project::BlobHash::of(&texture.data);
    model
        .add_texture_with_id(id.clone(), &part, texture)
        .unwrap();
    project.save(&store, &one(&model)).unwrap();
    let with = store.list_blobs().unwrap().len();
    model.delete_texture(&id).unwrap();
    project.save(&store, &one(&model)).unwrap();

    let checked = catchlight_project::check(&store).unwrap();
    assert!(checked.unnamed.iter().any(|blob| blob.hash == hash));
    let collected = catchlight_project::collect_garbage(&store).unwrap();
    assert!(collected.iter().any(|blob| blob.hash == hash));
    assert!(store.list_blobs().unwrap().len() < with);
    assert!(
        catchlight_project::check(&store)
            .unwrap()
            .problems
            .is_empty()
    );
    let (_, reopened) = open(&store);
    assert!(model.authored_eq(&reopened).unwrap());
}

#[test]
fn a_copy_is_the_same_project_in_another_store() {
    let mut edited = model("welded_seam.clm");
    let from = MemoryStore::new();
    let mut project = Project::create(&from, &one(&edited)).unwrap();
    let param = edited.param_ids()[0].clone();
    let max = edited.param(&param).unwrap().max;
    edited.set_param_default(&param, max).unwrap();
    project.save(&from, &one(&edited)).unwrap();

    let to = MemoryStore::new();
    assert_eq!(catchlight_project::copy(&from, &to).unwrap(), Revision(1));
    let (_, copied) = open(&to);
    assert!(edited.authored_eq(&copied).unwrap());
    assert_eq!(from.list_blobs().unwrap(), to.list_blobs().unwrap());

    // Not over a Project that is already there.
    assert!(matches!(
        catchlight_project::copy(&from, &to),
        Err(StoreError::Conflict { .. })
    ));
}

#[test]
fn a_project_holds_several_models_and_saves_only_the_one_that_changed() {
    let store = MemoryStore::new();
    let mut contents = Contents::default();
    let seam = contents.add("seam", model("welded_seam.clm"));
    let grid = contents.add("grid", model("two_param_grid.clm"));
    assert_ne!(seam, grid);
    let mut project = Project::create(&store, &contents).unwrap();

    let (mut reopened, held) = Project::open(&store).unwrap();
    assert_eq!(held.models.len(), 2);
    assert_eq!(held.models[&seam].name, "seam");
    for id in [&seam, &grid] {
        assert!(
            contents.models[id]
                .model
                .authored_eq(&held.models[id].model)
                .unwrap()
        );
    }
    assert!(reopened.plan(&held).unwrap().is_none());

    let edited = &mut contents.models.get_mut(&grid).unwrap().model;
    let param = edited.param_ids()[0].clone();
    let max = edited.param(&param).unwrap().max;
    edited.set_param_default(&param, max).unwrap();
    let plan = project.plan(&contents).unwrap().unwrap();
    let [
        Change::Put(Record {
            collection, key, ..
        }),
    ] = plan.changes.as_slice()
    else {
        panic!("{:?}", plan.changes);
    };
    assert_eq!(
        (collection.as_str(), key.as_str()),
        ("model.param", format!("{grid}/{param}").as_str())
    );
    project.save(&store, &contents).unwrap();

    // A name is the Project's to keep, and changing it is one record.
    contents.models.get_mut(&seam).unwrap().name = "renamed".to_string();
    let saved = project.save(&store, &contents).unwrap();
    assert_eq!(saved.records, 1);

    contents.models.remove(&grid);
    project.save(&store, &contents).unwrap();
    let (_, held) = Project::open(&store).unwrap();
    assert_eq!(held.models.keys().collect::<Vec<_>>(), [&seam]);
    assert_eq!(held.models[&seam].name, "renamed");
    let left = store
        .read(&[Query::all("model.node"), Query::all("model.param")])
        .unwrap();
    assert!(
        left.records
            .iter()
            .all(|record| record.key.starts_with("m1/"))
    );
    assert!(
        catchlight_project::check(&store)
            .unwrap()
            .problems
            .is_empty()
    );
}

#[test]
fn a_model_id_is_letters_digits_dashes_and_underscores() {
    assert!(ModelId::new("Hero_2-b").is_ok());
    for bad in ["", "a/b", "a b", "é"] {
        assert!(
            matches!(ModelId::new(bad), Err(ProjectError::BadModelId(_))),
            "{bad:?}"
        );
    }
}

#[test]
fn an_unchanged_model_is_not_encoded_again() {
    let model = model("welded_seam.clm");
    let contents = one(&model);
    let store = MemoryStore::new();
    let mut project = Project::create(&store, &contents).unwrap();
    // A model that cannot be written would fail a plan that encoded it.
    assert!(project.plan(&contents).unwrap().is_none());
    assert!(project.plan(&one(&model)).unwrap().is_none());
}
