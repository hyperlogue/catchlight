use catchlight_core::Model;
use catchlight_extension_scene::Cast;
use catchlight_project::{Contents, MemoryStore, Project, SavedCast};

#[test]
fn casts_live_outside_model_records_and_save_independently() {
    let mut contents = Contents::default();
    let id = contents.add("Studio", Model::new());
    let store = MemoryStore::new();
    let mut project = Project::create(&store, &contents).unwrap();
    let cast = Cast {
        scene: id.to_string(),
        ..Cast::default()
    };
    contents.casts.insert(
        "studio".into(),
        SavedCast {
            cast: Some(cast),
            revision: 7,
            missing: vec![],
        },
    );
    project.save(&store, &contents).unwrap();
    let (mut project, opened) = Project::open(&store).unwrap();
    assert_eq!(contents.casts, opened.casts);
    assert!(project.plan(&opened).unwrap().is_none());
    contents.casts.clear();
    project.save(&store, &contents).unwrap();
    assert!(Project::open(&store).unwrap().1.casts.is_empty());
}

#[test]
fn a_missing_model_reference_does_not_adopt_a_later_addition() {
    let mut contents = Contents::default();
    let id = contents.add("Studio", Model::new());
    contents.casts.insert(
        "show".into(),
        SavedCast {
            cast: Some(Cast {
                scene: id.to_string(),
                ..Cast::default()
            }),
            ..SavedCast::default()
        },
    );
    contents.models.remove(&id);
    assert_ne!(id, contents.add("Other", Model::new()));
}
