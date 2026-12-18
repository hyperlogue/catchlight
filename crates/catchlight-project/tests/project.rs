#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]
//! `tests/models/*.clm` are Git LFS objects.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use catchlight_core::formats::clm::{TextureAlpha, TextureEncoding};
use catchlight_core::id::TexId;
use catchlight_core::{Model, ModelNodeKind, ModelTexture, NodeId};
use catchlight_project::{
    BlobHash, Change, Contents, FORMAT, File, Files, MemoryStore, ModelId, Opening, Project,
    ProjectError, ProjectStore, Query, Record, Revision, StoreError,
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
fn invalid_and_future_project_formats_are_refused() {
    let store = MemoryStore::new();
    let put = |format: u32| {
        let mut value = Vec::new();
        ciborium::into_writer(&serde_json::json!({ "format": format }), &mut value).unwrap();
        Change::Put(Record {
            collection: "meta".to_string(),
            key: "format".to_string(),
            value,
        })
    };
    store.commit(Revision(0), &[put(0)]).unwrap();
    assert!(matches!(
        Project::open(&store),
        Err(ProjectError::BadRecord { .. })
    ));
    store.commit(Revision(1), &[put(FORMAT + 1)]).unwrap();
    assert!(matches!(
        Project::open(&store),
        Err(ProjectError::NewerFormat { found }) if found == FORMAT + 1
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
    let hash = BlobHash::of(&texture.data);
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

/// Bytes no smaller file shares, `len` long.
fn bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31) ^ seed)
        .collect()
}

fn with_files(model: &Model, files: &[(&str, Vec<u8>)]) -> (Contents, ModelId) {
    let mut contents = one(model);
    let id = contents.models.keys().next().unwrap().clone();
    let held = &mut contents.models.get_mut(&id).unwrap().files;
    for (name, bytes) in files {
        held.put(*name, bytes.as_slice()).unwrap();
    }
    (contents, id)
}

fn files_of(contents: &Contents, id: &ModelId) -> Files {
    contents.models[id].files.clone()
}

fn read(file: &File, store: &dyn ProjectStore) -> Vec<u8> {
    file.bytes(store).unwrap().to_vec()
}

#[test]
fn files_go_with_their_model_small_ones_inline_and_large_ones_as_blobs() {
    let model = model("welded_seam.clm");
    let small = bytes(100, 1);
    let large = bytes(64 * 1024, 2);
    let (contents, id) = with_files(
        &model,
        &[
            ("review.json", small.clone()),
            ("versions/chunks/ab", large.clone()),
        ],
    );
    let store = MemoryStore::new();
    let before = {
        let plain = MemoryStore::new();
        Project::create(&plain, &one(&model)).unwrap();
        plain.list_blobs().unwrap().len()
    };
    Project::create(&store, &contents).unwrap();
    assert_eq!(
        store.list_blobs().unwrap().len(),
        before + 1,
        "one blob, the large file"
    );
    let keys: Vec<String> = store
        .read(&[Query::all("model.file")])
        .unwrap()
        .records
        .into_iter()
        .map(|record| record.key)
        .collect();
    assert_eq!(
        keys,
        [
            format!("{id}/review.json"),
            format!("{id}/versions/chunks/ab")
        ]
    );

    // Opening needs no file's blob: the large one stays in the store.
    let opening = Opening::new(store.read(&Opening::queries()).unwrap()).unwrap();
    assert_eq!(opening.file_blobs(), [BlobHash::of(&large)]);
    assert!(!opening.blobs().contains(&BlobHash::of(&large)));
    let (mut project, opened) = Project::open(&store).unwrap();
    let files = files_of(&opened, &id);
    assert_eq!(
        files.names().collect::<Vec<_>>(),
        ["review.json", "versions/chunks/ab"]
    );
    assert_eq!(files.get("review.json"), Some(&File::Held(small.into())));
    assert_eq!(
        files.get("versions/chunks/ab"),
        Some(&File::Stored {
            hash: BlobHash::of(&large),
            len: large.len() as u64
        })
    );
    assert_eq!(
        read(files.get("versions/chunks/ab").unwrap(), &store),
        large
    );
    assert!(project.plan(&opened).unwrap().is_none());

    // Given its blob, a file opens held.
    let opening = Opening::new(store.read(&Opening::queries()).unwrap()).unwrap();
    let mut blobs = std::collections::HashMap::new();
    for hash in opening.blobs().iter().chain(opening.file_blobs()) {
        blobs.insert(*hash, store.get_blob(*hash, None).unwrap());
    }
    let (_, eager) = opening.finish(&blobs).unwrap();
    assert_eq!(
        files_of(&eager, &id).get("versions/chunks/ab"),
        Some(&File::Held(large.into()))
    );
}

#[test]
fn a_change_to_files_alone_writes_only_their_records() {
    let model = model("welded_seam.clm");
    let (mut contents, id) = with_files(&model, &[("review.json", bytes(10, 1))]);
    let store = MemoryStore::new();
    let mut project = Project::create(&store, &contents).unwrap();

    let files = &mut contents.models.get_mut(&id).unwrap().files;
    files.put("review.json", bytes(12, 3)).unwrap();
    files.put("1.png", bytes(20 * 1024, 4)).unwrap();
    let plan = project.plan(&contents).unwrap().unwrap();
    assert_eq!(plan.blobs.len(), 1);
    let mut put: Vec<(String, String)> = plan
        .changes
        .iter()
        .map(|change| match change {
            Change::Put(record) => (record.collection.clone(), record.key.clone()),
            Change::Delete { .. } => panic!("{change:?}"),
        })
        .collect();
    put.sort();
    assert_eq!(
        put,
        [
            ("model.file".to_string(), format!("{id}/1.png")),
            ("model.file".to_string(), format!("{id}/review.json")),
        ]
    );
    project.save(&store, &contents).unwrap();

    contents.models.get_mut(&id).unwrap().files.remove("1.png");
    let plan = project.plan(&contents).unwrap().unwrap();
    assert_eq!(
        plan.changes,
        [Change::Delete {
            collection: "model.file".to_string(),
            key: format!("{id}/1.png"),
        }]
    );
    project.save(&store, &contents).unwrap();
    assert!(project.plan(&contents).unwrap().is_none());

    let (_, opened) = Project::open(&store).unwrap();
    let files = files_of(&opened, &id);
    assert_eq!(files.names().collect::<Vec<_>>(), ["review.json"]);
    assert_eq!(
        read(files.get("review.json").unwrap(), &store),
        bytes(12, 3)
    );
}

#[test]
fn each_model_keeps_its_own_files() {
    let store = MemoryStore::new();
    let mut contents = Contents::default();
    let seam = contents.add("seam", model("welded_seam.clm"));
    let grid = contents.add("grid", model("two_param_grid.clm"));
    for (id, seed) in [(&seam, 1), (&grid, 2)] {
        let files = &mut contents.models.get_mut(id).unwrap().files;
        files.put("review.json", bytes(10, seed)).unwrap();
        files.put("big", bytes(40 * 1024, seed)).unwrap();
    }
    let mut project = Project::create(&store, &contents).unwrap();

    contents
        .models
        .get_mut(&grid)
        .unwrap()
        .files
        .remove("review.json");
    project.save(&store, &contents).unwrap();
    let (_, opened) = Project::open(&store).unwrap();
    let (seam_files, grid_files) = (files_of(&opened, &seam), files_of(&opened, &grid));
    assert_eq!(
        seam_files.names().collect::<Vec<_>>(),
        ["big", "review.json"]
    );
    assert_eq!(grid_files.names().collect::<Vec<_>>(), ["big"]);
    assert_eq!(
        read(seam_files.get("big").unwrap(), &store),
        bytes(40 * 1024, 1)
    );
    assert_eq!(
        read(grid_files.get("big").unwrap(), &store),
        bytes(40 * 1024, 2)
    );

    // A model that leaves takes its files with it.
    contents.models.remove(&grid);
    project.save(&store, &contents).unwrap();
    let left = store.read(&[Query::all("model.file")]).unwrap().records;
    assert!(
        left.iter()
            .all(|record| record.key.starts_with(&format!("{seam}/")))
    );
    assert_eq!(left.len(), 2);
}

#[test]
fn a_file_blob_is_garbage_only_once_no_file_names_it() {
    let model = model("welded_seam.clm");
    let large = bytes(64 * 1024, 9);
    let (mut contents, id) = with_files(&model, &[("versions/chunks/x", large.clone())]);
    let store = MemoryStore::new();
    let mut project = Project::create(&store, &contents).unwrap();
    let hash = BlobHash::of(&large);

    let checked = catchlight_project::check(&store).unwrap();
    assert!(checked.problems.is_empty(), "{:?}", checked.problems);
    assert!(checked.unnamed.is_empty());
    assert!(
        catchlight_project::collect_garbage(&store)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.stat_blobs(&[hash]).unwrap(),
        [Some(large.len() as u64)]
    );

    contents
        .models
        .get_mut(&id)
        .unwrap()
        .files
        .remove("versions/chunks/x");
    project.save(&store, &contents).unwrap();
    let collected = catchlight_project::collect_garbage(&store).unwrap();
    assert_eq!(
        collected.iter().map(|blob| blob.hash).collect::<Vec<_>>(),
        [hash]
    );
    assert_eq!(store.stat_blobs(&[hash]).unwrap(), [None]);
}

#[test]
fn a_copy_carries_the_files() {
    let model = model("welded_seam.clm");
    let large = bytes(64 * 1024, 5);
    let (contents, id) = with_files(&model, &[("a", bytes(3, 1)), ("b/c", large.clone())]);
    let from = MemoryStore::new();
    Project::create(&from, &contents).unwrap();
    let to = MemoryStore::new();
    catchlight_project::copy(&from, &to).unwrap();
    drop(from);
    let (_, opened) = Project::open(&to).unwrap();
    let files = files_of(&opened, &id);
    assert_eq!(read(files.get("a").unwrap(), &to), bytes(3, 1));
    assert_eq!(read(files.get("b/c").unwrap(), &to), large);
}

#[test]
fn a_file_name_is_parts_separated_by_slashes() {
    let mut files = Files::default();
    for good in ["review.json", "versions/chunks/ab12", "1.png"] {
        files.put(good, b"x".as_slice()).unwrap();
    }
    for bad in ["", "/a", "a/", "a//b", "./a", "a/../b"] {
        assert!(
            matches!(
                files.put(bad, b"x".as_slice()),
                Err(ProjectError::BadFileName(_))
            ),
            "{bad:?}"
        );
    }
    let stamp = files.stamp();
    assert!(files.remove("missing").is_none());
    assert_eq!(files.stamp(), stamp, "removing nothing changes nothing");
    assert!(files.remove("1.png").is_some());
    assert_ne!(files.stamp(), stamp);
}
