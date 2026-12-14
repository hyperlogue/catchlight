#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

use catchlight_core::formats::clm::{ClmIndices, ClmMesh, TextureAlpha, TextureEncoding};
use catchlight_core::{
    BindingKey, BindingTarget, Model, ModelNode, ModelNodeKind, ModelParam, ModelPart,
    ModelTexture, Name, NodeId, ParamId, TexId,
};
use catchlight_project::tuning::{
    self, Axis, ConflictKind, Control, Property, Sample, Target, TuningDefinition, TuningEdit,
    TuningValue,
};
use catchlight_project::{Contents, Files, MemoryStore, Project, ProjectModel};

fn id() -> NodeId {
    NodeId::new("part").unwrap()
}

fn triangle() -> ClmMesh {
    ClmMesh {
        verts: vec![0., 0., 1., 0., 0., 1.],
        uvs: vec![0., 0., 1., 0., 0., 1.],
        indices: ClmIndices::U16(vec![0, 1, 2]),
        origin: [0., 0.],
    }
}

fn character() -> ProjectModel {
    let mut model = Model::new();
    let node = ModelNode::new("Part", ModelNodeKind::Part(ModelPart::new(triangle())));
    model
        .add_node_with_id(id(), &model.root().unwrap().clone(), node)
        .unwrap();
    ProjectModel {
        name: "Actor".into(),
        model,
        files: Files::default(),
    }
}

fn definition(
    name: &str,
    control: Control,
    property: Property,
    samples: Vec<Sample>,
) -> TuningDefinition {
    TuningDefinition {
        id: name.into(),
        name: name.into(),
        description: String::new(),
        control,
        targets: vec![Target { property, samples }],
    }
}

fn opacity() -> TuningDefinition {
    definition(
        "fade",
        Control::Slider {
            keys: vec![0., 0.25, 1.],
            default: 1.,
        },
        Property::Opacity(id()),
        [0., 0.5, 1.].map(|v| Sample::Numbers(vec![v])).into(),
    )
}

fn grid() -> TuningDefinition {
    definition(
        "pose",
        Control::Grid {
            x_keys: vec![-1., 3.],
            y_keys: vec![0., 2.],
            default: [-1., 0.],
        },
        Property::Translation(id()),
        [[0., 0.], [4., 0.], [0., 8.], [12., 16.]]
            .map(|v| Sample::Numbers(v.to_vec()))
            .into(),
    )
}

#[test]
fn independently_selected_controls_round_trip_on_one_of_two_models() {
    let mut first = character();
    tuning::install(
        &mut first,
        vec![grid(), opacity()],
        serde_json::json!({"name":"example"}),
    )
    .unwrap();
    let mut second = first.clone();
    let store = MemoryStore::new();
    let selection = [
        ("pose".to_owned(), TuningValue::Grid([0., 1.])),
        ("fade".into(), TuningValue::Slider(0.125)),
    ]
    .into();
    tuning::apply(&mut first, &store, selection).unwrap();
    let mut contents = Contents::from(first);
    let second_id = contents.add("Other", second.model.clone());
    second.name = "Other".into();
    contents.models.insert(second_id.clone(), second);
    Project::create(&store, &contents).unwrap();
    let (_, mut contents) = Project::open(&store).unwrap();
    let other = &contents.models[&second_id];
    assert!(
        tuning::read(other, &store)
            .unwrap()
            .unwrap()
            .selections
            .is_empty()
    );
    assert_eq!(
        Property::Opacity(id()).capture(&other.model).unwrap(),
        Sample::Numbers(vec![1.])
    );
    let first = contents.models.values_mut().next().unwrap();
    assert_eq!(
        Property::Translation(id()).capture(&first.model).unwrap(),
        Sample::Numbers(vec![2., 5.])
    );
    assert_eq!(
        Property::Opacity(id()).capture(&first.model).unwrap(),
        Sample::Numbers(vec![0.25])
    );
    tuning::reset(first, &store, "pose").unwrap();
    assert_eq!(
        Property::Translation(id()).capture(&first.model).unwrap(),
        Sample::Numbers(vec![0., 0.])
    );
    assert_eq!(
        tuning::read(first, &store).unwrap().unwrap().selections,
        [("fade".into(), TuningValue::Slider(0.125))].into()
    );
    assert_eq!(tuning::definition(first, &store, "pose").unwrap(), grid());
}

#[test]
fn invalid_inputs_or_a_failed_batch_change_neither_model_nor_selections() {
    let mut held = character();
    let store = MemoryStore::new();
    let before = held.model.to_clm_bytes().unwrap();
    let mut duplicate = opacity();
    duplicate.id = "fade2".into();
    assert!(tuning::install(&mut held, vec![opacity(), duplicate], ().into()).is_err());
    assert!(tuning::read(&held, &store).unwrap().is_none());
    let mut bad = grid();
    bad.targets[0].samples.pop();
    assert!(tuning::evaluate(&bad, &TuningValue::Grid([0., 1.])).is_err());
    bad = opacity();
    bad.control = Control::Slider {
        keys: vec![0., 0., 1.],
        default: 1.,
    };
    assert!(tuning::install(&mut held, vec![bad], ().into()).is_err());
    tuning::install(&mut held, vec![grid(), opacity()], ().into()).unwrap();
    for value in [
        TuningValue::Grid([f64::NAN, 0.]),
        TuningValue::Grid([4., 1.]),
        TuningValue::Slider(0.5),
    ] {
        let selections = [
            ("fade".into(), TuningValue::Slider(0.)),
            ("pose".into(), value),
        ]
        .into();
        assert!(tuning::apply(&mut held, &store, selections).is_err());
    }
    assert_eq!(held.model.to_clm_bytes().unwrap(), before);
    assert!(
        tuning::read(&held, &store)
            .unwrap()
            .unwrap()
            .selections
            .is_empty()
    );
}

fn bound() -> (ProjectModel, BindingKey) {
    let mut held = character();
    let param = ParamId::new("yaw").unwrap();
    held.model
        .add_param_with_id(
            param.clone(),
            ModelParam::new(Name::truncated("yaw"), -1., 1., 0.),
        )
        .unwrap();
    let key = BindingKey::new(param.clone(), id(), BindingTarget::Deform);
    held.model
        .add_binding_with_positions(&key, vec![vec![0., 1.]])
        .unwrap();
    held.model
        .set_deform_vertices(&key, [1, 0], vec![0.; 6])
        .unwrap();
    let bend = definition(
        "lead",
        Control::Slider {
            keys: vec![0., 1.],
            default: 0.,
        },
        Property::Deform {
            node: id(),
            params: vec![param],
            cell: [1, 0],
            axis: Axis::X,
        },
        vec![
            Sample::Numbers(vec![0.; 3]),
            Sample::Numbers(vec![4., 4., 4.]),
        ],
    );
    tuning::install(&mut held, vec![bend, opacity()], ().into()).unwrap();
    (held, key)
}

#[test]
fn rebasing_an_active_key_keeps_the_nudge_once_and_the_unowned_axis() {
    let (mut held, key) = bound();
    let store = MemoryStore::new();
    tuning::select(&mut held, &store, "lead", TuningValue::Slider(1.)).unwrap();
    held.model
        .set_deform_vertices(&key, [1, 0], vec![5., 7., 4., 0., 4., 0.])
        .unwrap();
    let stale = tuning::preview_rebase(&held, &store).unwrap();
    held.model
        .set_deform_vertices(&key, [1, 0], vec![5.5, 7., 4., 0., 4., 0.])
        .unwrap();
    assert!(tuning::rebase(&mut held, &store, &stale).is_err());
    assert!(tuning::reset(&mut held, &store, "lead").is_err());
    tuning::select(&mut held, &store, "fade", TuningValue::Slider(0.25)).unwrap();
    let reviewed = tuning::preview_rebase(&held, &store).unwrap();
    assert_eq!(reviewed.len(), 1);
    assert_eq!(
        reviewed[0].kind,
        ConflictKind::Numeric {
            last: vec![4.; 3],
            live: vec![5.5, 4., 4.]
        }
    );
    tuning::rebase(&mut held, &store, &reviewed).unwrap();
    assert!(tuning::preview_rebase(&held, &store).unwrap().is_empty());
    Project::create(&store, &held.into()).unwrap();
    let (_, mut saved) = Project::open(&store).unwrap();
    let held = saved.models.values_mut().next().unwrap();
    for _ in 0..2 {
        tuning::reset(held, &store, "lead").unwrap();
        let offsets = held
            .model
            .binding(&key)
            .unwrap()
            .values()
            .deform_cells()
            .unwrap();
        assert_eq!(offsets[0].value, [1.5, 7., 0., 0., 0., 0.]);
        tuning::select(held, &store, "lead", TuningValue::Slider(1.)).unwrap();
        let offsets = held
            .model
            .binding(&key)
            .unwrap()
            .values()
            .deform_cells()
            .unwrap();
        assert_eq!(offsets[0].value, [5.5, 7., 4., 0., 4., 0.]);
    }
    assert_eq!(
        Property::Opacity(id()).capture(&held.model).unwrap(),
        Sample::Numbers(vec![0.5])
    );
}

#[test]
fn same_vertex_count_does_not_make_a_remesh_safe() {
    let (mut held, _) = bound();
    let store = MemoryStore::new();
    let mut mesh = triangle();
    mesh.indices = ClmIndices::U16(vec![2, 0, 1]);
    held.model.set_node_mesh(&id(), mesh.clone()).unwrap();
    let conflicts = tuning::preview_rebase(&held, &store).unwrap();
    assert_eq!(conflicts[0].kind, ConflictKind::Structure);
    assert!(tuning::rebase(&mut held, &store, &conflicts).is_err());
    assert!(tuning::select(&mut held, &store, "lead", TuningValue::Slider(1.)).is_err());
    tuning::select(&mut held, &store, "fade", TuningValue::Slider(0.25)).unwrap();
    assert_eq!(held.model.node_mesh(&id()), Some(&mesh));
}

#[test]
fn one_choice_switches_a_mesh_and_a_shared_texture_without_repainting_its_neighbor() {
    let mut held = character();
    let store = MemoryStore::new();
    let other = NodeId::new("other").unwrap();
    let node = ModelNode::new("other", ModelNodeKind::Part(ModelPart::new(triangle())));
    held.model
        .add_node_with_id(other.clone(), &held.model.root().unwrap().clone(), node)
        .unwrap();
    let tex = TexId::new("shared").unwrap();
    let original = ModelTexture {
        encoding: TextureEncoding::Png,
        alpha: TextureAlpha::Straight,
        data: vec![1, 2, 3].into(),
    };
    held.model
        .add_texture_with_id(tex.clone(), &id(), original)
        .unwrap();
    held.model.set_part_albedo(&other, Some(tex)).unwrap();
    let before = held.model.to_clm_bytes().unwrap();
    let mut alt = triangle();
    alt.verts[2] = 2.;
    let mut outfit = definition(
        "outfit",
        Control::Choice {
            options: vec!["old".into(), "new".into()],
            default: "old".into(),
        },
        Property::Mesh(id()),
        vec![Sample::Mesh(triangle()), Sample::Mesh(alt.clone())],
    );
    let texture = Property::Texture(id());
    let original = texture.capture(&held.model).unwrap();
    let mut changed = original.clone();
    if let Sample::Texture(t) = &mut changed {
        t.id = TexId::new("new").unwrap();
        t.data = vec![4, 5, 6];
    }
    outfit.targets.push(Target {
        property: texture.clone(),
        samples: vec![original.clone(), changed.clone()],
    });
    tuning::install(&mut held, vec![outfit], ().into()).unwrap();
    tuning::select(
        &mut held,
        &store,
        "outfit",
        TuningValue::Choice("new".into()),
    )
    .unwrap();
    assert_eq!(texture.capture(&held.model).unwrap(), changed);
    assert_eq!(
        Property::Texture(other).capture(&held.model).unwrap(),
        original
    );
    assert_eq!(held.model.node_mesh(&id()), Some(&alt));
    tuning::reset(&mut held, &store, "outfit").unwrap();
    assert_eq!(held.model.to_clm_bytes().unwrap(), before);
}

#[test]
fn adding_and_detaching_controls_keeps_other_selections_and_the_visible_result() {
    let mut held = character();
    let store = MemoryStore::new();
    tuning::define(&mut held, &store, grid()).unwrap();
    tuning::select(&mut held, &store, "pose", TuningValue::Grid([0., 1.])).unwrap();
    tuning::define(&mut held, &store, opacity()).unwrap();
    tuning::select(&mut held, &store, "fade", TuningValue::Slider(0.25)).unwrap();
    let visible = held.model.to_clm_bytes().unwrap();
    tuning::detach(&mut held, &store, "fade").unwrap();
    assert_eq!(held.model.to_clm_bytes().unwrap(), visible);
    let summary = tuning::read(&held, &store).unwrap().unwrap();
    assert_eq!(summary.controls.len(), 1);
    assert_eq!(summary.selections["pose"], TuningValue::Grid([0., 1.]));
    assert!(!summary.selections.contains_key("fade"));
    assert!(tuning::definition(&held, &store, "fade").is_err());
}

#[test]
fn a_late_selection_error_rolls_back_edits_definitions_and_offsets() {
    let store = MemoryStore::new();
    let mut held = character();
    tuning::define(&mut held, &store, grid()).unwrap();
    let before = held.model.to_clm_bytes().unwrap();
    let files = held.files.clone();
    let edit = |value| TuningEdit {
        edits: vec![(Property::Translation(id()), Sample::Numbers(vec![1., -2.]))],
        definitions: vec![opacity()],
        keep_offsets: vec!["pose".into()],
        selections: [
            ("fade".into(), Some(TuningValue::Slider(0.25))),
            ("pose".into(), Some(value)),
        ]
        .into(),
        ..TuningEdit::default()
    };
    assert!(tuning::update(&mut held, &store, edit(TuningValue::Slider(1.))).is_err());
    assert_eq!(held.model.to_clm_bytes().unwrap(), before);
    assert_eq!(held.files, files);

    tuning::update(&mut held, &store, edit(TuningValue::Grid([0., 1.]))).unwrap();
    assert_eq!(
        Property::Translation(id()).capture(&held.model).unwrap(),
        Sample::Numbers(vec![3., 3.])
    );
    assert_eq!(
        Property::Opacity(id()).capture(&held.model).unwrap(),
        Sample::Numbers(vec![0.5])
    );
    tuning::apply(
        &mut held,
        &store,
        [("fade".into(), TuningValue::Slider(0.25))].into(),
    )
    .unwrap();
    assert_eq!(
        Property::Translation(id()).capture(&held.model).unwrap(),
        Sample::Numbers(vec![1., -2.])
    );
}

#[test]
fn a_new_control_cannot_take_a_property_from_an_existing_control() {
    let mut held = character();
    let store = MemoryStore::new();
    tuning::define(&mut held, &store, opacity()).unwrap();
    let mut replacement = opacity();
    replacement.id = "other".into();
    assert!(tuning::define(&mut held, &store, replacement).is_err());
    assert!(tuning::reset(&mut held, &store, "other").is_err());
    tuning::select(&mut held, &store, "fade", TuningValue::Slider(0.25)).unwrap();
    assert_eq!(
        Property::Opacity(id()).capture(&held.model).unwrap(),
        Sample::Numbers(vec![0.5])
    );
}
