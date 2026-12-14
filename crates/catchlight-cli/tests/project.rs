#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

//! `project`: a `.clp` file made from a model, exported, checked and cleaned.

mod common;

use std::path::Path;
use std::process::Command;

use catchlight_project::{BlobHash, Project, ProjectStore};
use catchlight_project_sqlite::ClpFile;

use common::{bin, fixture, tmp};

fn run(args: &[&std::ffi::OsStr]) -> (i32, String, String) {
    let out = Command::new(bin()).args(args).output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

/// `create` and `export` take their last path as `--out`.
fn project(command: &str, paths: &[&Path]) -> (i32, String, String) {
    let mut args = vec!["project".as_ref(), command.as_ref()];
    let (last, first) = paths.split_last().unwrap();
    args.extend(first.iter().map(|path| path.as_os_str()));
    if matches!(command, "create" | "export") {
        args.push("--out".as_ref());
    }
    args.push(last.as_os_str());
    run(&args)
}

#[test]
fn a_model_goes_into_a_project_and_comes_out_the_same_bytes() {
    let dir = tmp("project-1");
    let model = fixture("welded_seam");
    let clp = dir.join("p.clp");
    let out = dir.join("out.clm");

    let (code, stdout, stderr) = project("create", &[&model, &clp]);
    assert_eq!((code, stderr.as_str()), (0, ""), "{stdout}");
    assert!(stdout.contains("records"), "{stdout}");

    // Files kept with the model are named, and are no part of it.
    {
        let file = ClpFile::open(&clp).unwrap();
        let (mut held, mut contents) = Project::open(&file).unwrap();
        let files = &mut contents.models.values_mut().next().unwrap().files;
        files.put("review.json", b"{}".as_slice()).unwrap();
        files.put("versions/chunks/a", vec![7u8; 100_000]).unwrap();
        held.save(&file, &contents).unwrap();
    }
    let (code, stdout, _) = project("check", &[&clp]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("0 blobs nothing names"), "{stdout}");

    let (code, _, stderr) = project("export", &[&clp, &out]);
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert_eq!(std::fs::read(&model).unwrap(), std::fs::read(&out).unwrap());

    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn export_cannot_replace_the_project_with_its_model() {
    let dir = tmp("project-output");
    let clp = dir.join("p.clp");
    assert_eq!(project("create", &[&fixture("welded_seam"), &clp]).0, 0);
    let before = std::fs::read(&clp).unwrap();
    let (code, _, stderr) = project("export", &[&clp, &dir.join("./p.clp")]);
    assert_ne!(code, 0, "{stderr}");
    assert_eq!(std::fs::read(&clp).unwrap(), before);
}

#[test]
fn create_refuses_a_path_that_is_taken_and_leaves_it() {
    let dir = tmp("project-2");
    let clp = dir.join("p.clp");
    std::fs::write(&clp, b"someone's file").unwrap();
    let (code, _, stderr) = project("create", &[&fixture("welded_seam"), &clp]);
    assert_eq!(code, 2, "{stderr}");
    assert_eq!(std::fs::read(&clp).unwrap(), b"someone's file");
}

#[test]
fn create_from_what_is_not_a_model_leaves_no_file() {
    let dir = tmp("project-3");
    let not_a_model = dir.join("x.clm");
    std::fs::write(&not_a_model, b"nothing").unwrap();
    let clp = dir.join("p.clp");
    let (code, _, _) = project("create", &[&not_a_model, &clp]);
    assert_eq!(code, 2);
    assert!(!clp.exists());
}

#[test]
fn check_reports_a_sound_project_and_fails_a_broken_one() {
    let dir = tmp("project-4");
    let clp = dir.join("p.clp");
    project("create", &[&fixture("welded_seam"), &clp]);

    let (code, stdout, _) = project("check", &[&clp]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("0 blobs nothing names"), "{stdout}");
    assert!(!stdout.contains("problem"), "{stdout}");

    let file = ClpFile::open(&clp).unwrap();
    let lost = file.list_blobs().unwrap()[0].hash;
    file.delete_blobs(&[lost]).unwrap();
    drop(file);
    let (code, stdout, _) = project("check", &[&clp]);
    assert_eq!(code, 2);
    assert!(
        stdout.contains(&format!("problem: blob {lost} is missing")),
        "{stdout}"
    );
    let (code, _, stderr) = project("export", &[&clp, &dir.join("out.clm")]);
    assert_eq!(code, 2);
    assert!(stderr.contains(&lost.to_string()), "{stderr}");
}

#[test]
fn gc_deletes_what_nothing_names_and_shrinks_the_file() {
    let dir = tmp("project-5");
    let clp = dir.join("p.clp");
    project("create", &[&fixture("welded_seam"), &clp]);
    let stray = vec![3u8; 2 << 20];
    let file = ClpFile::open(&clp).unwrap();
    file.put_blob(BlobHash::of(&stray), &stray).unwrap();
    drop(file);
    let before = std::fs::metadata(&clp).unwrap().len();

    let (code, stdout, stderr) = project("gc", &[&clp]);
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert!(
        stdout.starts_with("deleted 1 blobs, 2097152 bytes"),
        "{stdout}"
    );
    assert!(std::fs::metadata(&clp).unwrap().len() < before - (1 << 20));

    let (code, stdout, _) = project("check", &[&clp]);
    assert_eq!(code, 0, "{stdout}");
    let out = dir.join("out.clm");
    project("export", &[&clp, &out]);
    assert_eq!(
        std::fs::read(fixture("welded_seam")).unwrap(),
        std::fs::read(&out).unwrap()
    );
}

#[test]
fn a_project_of_several_models_exports_the_one_asked_for() {
    let dir = tmp("project-several");
    let clp = dir.join("p.clp");
    let seam = fixture("welded_seam");
    let grid = fixture("two_param_grid");
    let (code, stdout, stderr) = project("create", &[&seam, &grid, &clp]);
    assert_eq!((code, stderr.as_str()), (0, ""), "{stdout}");
    assert!(stdout.contains("2 models"), "{stdout}");
    let (_, stdout, _) = project("check", &[&clp]);
    assert!(
        stdout.contains("model m1: welded_seam\nmodel m2: two_param_grid"),
        "{stdout}"
    );

    let out = dir.join("out.clm");
    let (code, _, stderr) = project("export", &[&clp, &out]);
    assert_eq!(code, 2);
    assert!(
        stderr.contains("--model") && stderr.contains("m2 (two_param_grid)"),
        "{stderr}"
    );

    let by = |model: &str| {
        let args: [&std::ffi::OsStr; 7] = [
            "project".as_ref(),
            "export".as_ref(),
            clp.as_os_str(),
            "--model".as_ref(),
            model.as_ref(),
            "--out".as_ref(),
            out.as_os_str(),
        ];
        run(&args).0
    };
    assert_eq!(by("two_param_grid"), 0);
    assert_eq!(std::fs::read(&grid).unwrap(), std::fs::read(&out).unwrap());
    assert_eq!(by("m1"), 0);
    assert_eq!(std::fs::read(&seam).unwrap(), std::fs::read(&out).unwrap());
    assert_eq!(by("nobody"), 2);
}

#[test]
fn a_project_open_for_writing_can_be_read_but_not_cleaned() {
    let dir = tmp("project-locked");
    let clp = dir.join("p.clp");
    project("create", &[&fixture("welded_seam"), &clp]);
    let editor = ClpFile::open(&clp).unwrap();

    let (code, stdout, _) = project("check", &[&clp]);
    assert_eq!(code, 0, "{stdout}");
    let out = dir.join("out.clm");
    assert_eq!(project("export", &[&clp, &out]).0, 0);
    let (code, _, stderr) = project("gc", &[&clp]);
    assert_eq!(code, 2);
    assert!(stderr.contains("open for writing elsewhere"), "{stderr}");

    drop(editor);
    assert_eq!(project("gc", &[&clp]).0, 0);
}

#[test]
fn tuning_edits_and_rebases_share_one_guarded_project_revision() {
    use catchlight_core::Model;
    use catchlight_project::tuning::{self, Control, Property, Sample, Target, TuningDefinition};
    use serde_json::json;
    let dir = tmp("project-tuning");
    let path = dir.join("model.clp");
    let patch = dir.join("update.json");
    let mut contents = catchlight_project::Contents::of("actor", Model::new());
    let held = contents.models.values_mut().next().unwrap();
    let property = Property::Translation(held.model.root().unwrap().clone());
    let def = TuningDefinition {
        id: "move".into(),
        name: "Move".into(),
        description: String::new(),
        control: Control::Slider {
            keys: vec![0., 1.],
            default: 0.,
        },
        targets: vec![Target {
            property: property.clone(),
            samples: vec![Sample::Numbers(vec![0., 0.]), Sample::Numbers(vec![4., 2.])],
        }],
    };
    tuning::install(held, vec![def], ().into()).unwrap();
    Project::create(&ClpFile::create(&path).unwrap(), &contents).unwrap();
    let (code, stdout, stderr) = project("tuning", &[&path]);
    assert_eq!(code, 0, "{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let revision = report["revision"].as_u64().unwrap();
    let (code, stdout, stderr) = run(&[
        "project".as_ref(),
        "tuning".as_ref(),
        path.as_os_str(),
        "--definition".as_ref(),
        "move".as_ref(),
    ]);
    assert_eq!(code, 0, "{stderr}");
    let inspected: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        inspected["definition"]["targets"][0]["samples"][1],
        json!({"numbers":[4.,2.]})
    );
    let request = json!({"if_revision":revision,
        "edits":[[property,{"numbers":[1.,0.]}]],
        "keep_offsets":["move"],"selections":{"move":{"slider":0.5}}});
    let update = |value: &serde_json::Value| {
        std::fs::write(&patch, serde_json::to_vec(value).unwrap()).unwrap();
        run(&[
            "project".as_ref(),
            "tuning".as_ref(),
            path.as_os_str(),
            "--update".as_ref(),
            patch.as_os_str(),
        ])
    };
    std::fs::write(&patch, serde_json::to_vec(&request).unwrap()).unwrap();
    let (code, stdout, stderr) = run(&[
        "project".as_ref(),
        "tuning".as_ref(),
        path.as_os_str(),
        "--update".as_ref(),
        patch.as_os_str(),
        "--preview".as_ref(),
    ]);
    assert_eq!(code, 0, "{stderr}");
    let preview: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(preview["revision"], revision);
    assert_eq!(
        preview["tuning"]["selections"]["move"],
        json!({"slider":0.5})
    );
    assert_ne!(
        update(&json!({"if_revision":revision, "selection":{"move":null}})).0,
        0
    );
    let (code, stdout, stderr) = update(&request);
    assert_eq!(code, 0, "{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["revision"], revision + 1);
    assert_eq!(report["conflicts"], json!([]));
    assert_eq!(
        report["tuning"]["selections"]["move"],
        json!({"slider":0.5})
    );
    assert_ne!(update(&request).0, 0);
    let position = || {
        let (_, contents) = Project::open(&ClpFile::open_read_only(&path).unwrap()).unwrap();
        property
            .capture(&contents.models.values().next().unwrap().model)
            .unwrap()
    };
    assert_eq!(position(), Sample::Numbers(vec![3., 1.]));
    assert_eq!(
        update(&json!({"if_revision":revision+1,"selections":{"move":null}})).0,
        0
    );
    assert_eq!(position(), Sample::Numbers(vec![1., 0.]));
}
