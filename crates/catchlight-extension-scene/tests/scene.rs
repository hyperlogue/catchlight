#![expect(clippy::unwrap_used, reason = "broken fixture")]
use catchlight_core::{
    Model, ModelComposite, ModelFormat, ModelNode, ModelNodeKind, NodeId,
    extension::{Extension, register_official},
    load_model,
};
use catchlight_extension_humanoid::Humanoid;
use catchlight_extension_scene::*;
use glam::Vec2;
use serde_json::json;

fn id(name: &str) -> NodeId {
    NodeId::new(name).unwrap()
}
fn child(model: &mut Model, parent: &NodeId, name: &str, kind: ModelNodeKind) -> NodeId {
    let key = id(name);
    model
        .add_node_with_id(key.clone(), parent, ModelNode::new(name, kind))
        .unwrap();
    key
}
fn studio() -> Layout {
    serde_json::from_value(json!({"reference_height":1500,"planes":[
        {"id":"sky","depth":-2,"blur_scale":2,"layers":[{"id":"back","items":[]}]},
        {"id":"set","depth":0,"layers":[
         {"id":"characters","items":[{"id":"unassigned","remainder":true},
            {"id":"guest","cast_slot":{"name":"Guest","position":[0,0],"default_bindings":[{"zone":"studio.forearms","layer":"hands"}]}}]},
         {"id":"desk","items":[{"id":"wood","nodes":["table"]}]},
         {"id":"hands","items":[]},
         {"id":"glow","items":[{"id":"ray","nodes":["beam"],"blend_mode":"Screen"}]}
        ]},
        {"id":"frame","depth":1,"parallax_depth":-1,"blur_scale":0,"layers":[{"id":"border","items":[]}]}
    ]})).unwrap()
}
fn set() -> Model {
    let mut model = Model::new();
    let root = model.root().unwrap().clone();
    child(&mut model, &root, "table", ModelNodeKind::Group);
    child(&mut model, &root, "beam", ModelNodeKind::Group);
    model
}

#[test]
fn maintained_clm_round_trip_and_id_changes() {
    register_official::<Scene>().unwrap();
    let mut model = set();
    let scene = Scene::new(&model, studio()).unwrap();
    assert_eq!(scene.refs().len(), 2);
    *model.extension_or_default::<Scene>().unwrap() = scene;
    let mut model = load_model(&model.to_clm_bytes().unwrap(), ModelFormat::Clm).unwrap();
    assert_eq!(model.extension::<Scene>().unwrap().layout(), studio());
    model.rename_node_id(&id("table"), id("flat")).unwrap();
    let resolve = |model: &Model| {
        model
            .extension::<Scene>()
            .unwrap()
            .resolve(model)
            .unwrap()
            .routes
    };
    assert_eq!(resolve(&model)[&id("flat")].layer, "desk");
    model.delete_node(&id("flat")).unwrap();
    let root = model.root().unwrap().clone();
    child(&mut model, &root, "flat", ModelNodeKind::Group);
    assert_eq!(resolve(&model)[&id("flat")].owner, "unassigned");
}

#[test]
fn fallbacks_do_not_rewrite_authored_ownership() {
    let model = set();
    let mut layout = studio();
    layout.planes[1].layers[0].items.remove(0);
    assert!(layout.validate(&model).is_err());
    let view = layout.resolve(&model).unwrap();
    assert_eq!(view.warnings.len(), 1);
    assert_eq!(view.routes[&id("table")].owner, "wood");
    assert_eq!(view.routes[model.root().unwrap()].owner, "implicit");
    assert_eq!(layout.planes[1].layers.len(), 4);
    layout.planes[1].depth = 1.;
    assert_eq!(layout.resolve(&model).unwrap().layout.planes[1].depth, 0.);
}

#[test]
fn planes_decouple_parallax_and_defocus_and_invert_the_displayed_frame() {
    let mut layout = studio();
    let size = Vec2::new(1920., 1080.);
    let mut camera = Camera {
        height: 1500.,
        observer: Vec2::new(0.05, 0.),
        defocus_strength: 0.005,
        ..Camera::default()
    };
    for (f, expected) in [(0., 21.6), (-1., 10.8), (-2., 0.)] {
        camera.focus_depth = f;
        for (i, sigma) in [(0, expected), (2, 0.)] {
            let effect = camera.effects(&layout.planes[i], 1500., 1080.).unwrap();
            assert!((effect.sigma - sigma).abs() < 0.0001);
            assert_eq!(effect.offset, Vec2::ZERO);
            let x = Vec2::new(11., 42.);
            assert!(
                camera
                    .world_at(camera.canvas_at(x, size, effect), size, effect)
                    .distance(x)
                    < 0.001
            );
        }
    }
    camera.parallax = 0.5;
    assert_eq!(
        camera
            .effects(&layout.planes[2], 1500., 1080.)
            .unwrap()
            .offset
            .x,
        -37.5
    );
    layout.planes[2].parallax_depth = Some(-1.01);
    assert!(layout.validate(&set()).is_err());
    layout.planes[2].parallax_depth = None;
    layout.planes[2].blur_scale = Some(f32::NAN);
    assert!(layout.validate(&set()).is_err());
}

#[test]
fn zone_swap_missing_and_explicit_override() {
    let layout = studio();
    let mut placement = Placement {
        cast_slot: Some("guest".into()),
        ..Placement::default()
    };
    for prefix in ["bob", "mei"] {
        let mut model = Model::new();
        let root = model.root().unwrap().clone();
        let left = child(
            &mut model,
            &root,
            &format!("{prefix}-L"),
            ModelNodeKind::Group,
        );
        let right = child(
            &mut model,
            &root,
            &format!("{prefix}-R"),
            ModelNodeKind::Group,
        );
        let cuff = child(&mut model, &right, "cuff", ModelNodeKind::Group);
        let route = |p: &Placement, m: &Model| layout.place(m, "guest", p).unwrap().routes.layers;
        assert_eq!(route(&placement, &model)[&left], "characters");
        model.extension_or_default::<Humanoid>().unwrap().set_zone(
            "studio.forearms",
            [left.clone(), right.clone(), cuff.clone()],
        );
        let model = load_model(&model.to_clm_bytes().unwrap(), ModelFormat::Clm).unwrap();
        assert_eq!(route(&placement, &model)[&cuff], "hands");
        placement.bindings.push(Binding::Node {
            node: right.clone(),
            layer: "characters".into(),
        });
        assert_eq!(route(&placement, &model)[&cuff], "characters");
        assert_eq!(route(&placement, &model)[&left], "hands");
        placement.bindings.clear();
    }
    placement.bindings.push(Binding::Zone {
        zone: "studio.forearms".into(),
        layer: "hands".into(),
    });
    assert!(
        layout
            .place(&Model::new(), "guest", &placement)
            .unwrap_err()
            .0
            .contains("studio.forearms")
    );
    let mut model = Model::new();
    let root = model.root().unwrap().clone();
    let arm = child(
        &mut model,
        &root,
        "arm",
        ModelNodeKind::Composite(ModelComposite::new()),
    );
    let wrist = child(&mut model, &arm, "wrist", ModelNodeKind::Group);
    model
        .extension_or_default::<Humanoid>()
        .unwrap()
        .set_zone("studio.forearms", [wrist]);
    let mut warnings = vec![];
    let view = layout
        .preview_placement(&model, "guest", &placement, &mut warnings)
        .unwrap();
    assert_eq!(view.routes.layers[&id("wrist")], "characters");
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("wrist") && w.contains("studio.forearms"))
    );
    let error = layout.place(&model, "guest", &placement).unwrap_err().0;
    assert!(error.contains("studio.forearms") && error.contains("wrist") && error.contains("arm"));
    assert!(
        serde_json::from_value::<Binding>(json!({"node":"a","zone":"head","layer":"hands"}))
            .is_err()
    );
    assert!(
        serde_json::from_value::<Item>(
            json!({"id":"a","cast_slot":{"name":"Host","position":[0,0]},"blend_mode":"Multiply"})
        )
        .is_err()
    );
}

#[test]
fn recipe_round_trips_slot_and_zone_defaults() {
    let recipe:Recipe=serde_json::from_value(json!({"version":1,"assets":{"set":"room.clm","bob":"guest.clm"},"scene":"set","placements":[{"id":"guest1","model":"bob","cast_slot":"guest","default_bindings":[{"zone":"studio.cuff","layer":"hands"}]}],"shot":{"frame":["guest"],"focus_depth":0,"parallax":1}})).unwrap();
    assert_eq!(
        recipe,
        serde_json::from_value(serde_json::to_value(&recipe).unwrap()).unwrap()
    );
}

#[test]
fn a_new_cross_plane_dependency_recovers_only_its_conflicting_assignments() {
    use catchlight_core::{
        MaskMode, ModelMeshGroup, ModelPart, ModelWeld, SlotId, SlotPair,
        formats::clm::{ClmIndices, ClmMesh},
    };
    let mesh = ClmMesh {
        verts: vec![0., 0., 1., 0., 0., 1.],
        uvs: vec![0., 0., 1., 0., 0., 1.],
        indices: ClmIndices::U16(vec![0, 1, 2]),
        origin: [0.; 2],
    };
    for link in ["mask", "weld", "mesh_group"] {
        let mut m = Model::new();
        let root = m.root().unwrap().clone();
        let part = || ModelNodeKind::Part(ModelPart::new(mesh.clone()));
        let a = child(&mut m, &root, "table", part());
        let b = child(&mut m, &root, "beam", part());
        let group = child(
            &mut m,
            &root,
            "grid",
            ModelNodeKind::MeshGroup(ModelMeshGroup::new(mesh.clone())),
        );
        child(&mut m, &root, "other", part());
        let layout:Layout = serde_json::from_value(json!({"reference_height": 100, "planes":[
            {"id":"people","depth":0,"layers":[{"id":"middle","items":[{"id":"rest","remainder":true}]}]},
            {"id":"desk","depth":0,"layers":[{"id":"front","items":[
                {"id":"wood","nodes":["table"]},{"id":"lamp","nodes":["other"]}
            ]}]}
        ]})).unwrap();
        layout.validate(&m).unwrap();
        match link {
            "mask" => m.mask_add(&a, &b, MaskMode::Mask).unwrap(),
            "weld" => {
                let slot = SlotId::new("seam").unwrap();
                for n in [&a, &b] {
                    m.slot_add(n, slot.clone()).unwrap();
                    m.slot_fill(n, &slot, 0).unwrap();
                }
                m.set_welds(vec![ModelWeld::new(
                    a.clone(),
                    b.clone(),
                    vec![SlotPair {
                        a: slot.clone(),
                        b: slot,
                        weight: 0.5,
                    }],
                )])
                .unwrap();
            }
            _ => m.reparent(&a, &group).unwrap(),
        };
        assert!(layout.validate(&m).is_err());
        let plan = layout.resolve(&m).unwrap();
        assert!(plan.warnings.iter().any(|w| w.contains("table")));
        assert_eq!(plan.routes[&a].layer, "middle");
        assert_eq!(plan.routes[&id("other")].layer, "front");
        assert!(layout.validate(&m).is_err());
    }
}

#[test]
fn remainder_repair_preserves_file_order_and_uses_the_first_zero_plane() {
    let m = set();
    let mut layout = studio();
    layout.planes[0].depth = 0.;
    let first = layout.planes[1].layers[0].items.remove(0);
    let repaired = layout.repair_remainder(&m).unwrap();
    assert!(repaired.validate(&m).is_ok());
    assert!(matches!(
        repaired.planes[0].layers[0].items[0],
        Item::Remainder { .. }
    ));
    layout.planes[0].layers[0].items.push(first);
    layout.planes[1].layers[0].items.push(Item::Remainder {
        id: "duplicate".into(),
        remainder: true,
        blend_mode: catchlight_core::BlendMode::Normal,
    });
    layout.planes[0].depth = 2.;
    assert_eq!(layout.resolve(&m).unwrap().warnings.len(), 1);
    let repaired = layout.repair_remainder(&m).unwrap();
    assert_eq!(repaired.planes[0].id, "sky");
    assert_eq!(
        repaired.validate(&m).unwrap().routes[m.root().unwrap()].owner,
        "unassigned"
    );
}

#[test]
fn dolly_scales_about_the_optical_center_and_preserves_independent_focus() {
    let mut layout = studio();
    layout.planes[2].parallax_depth = Some(1.);
    let size = Vec2::new(1920., 1080.);
    let mut camera = Camera {
        center: Vec2::new(50., 20.),
        height: 1080.,
        observer: Vec2::new(0.01, -0.02),
        defocus_strength: 0.005,
        ..Camera::default()
    };
    for dolly in [0., 0.2, -0.2] {
        camera.dolly = dolly;
        let base = 1. + dolly;
        for (index, scale, sigma) in [(0, 1., 21.6 * base), (1, base, 0.), (2, base * base, 0.)] {
            let e = camera
                .effects(&layout.planes[index], 1080., size.y)
                .unwrap();
            assert!((e.scale - scale).abs() < 1e-5);
            assert!((e.sigma - sigma).abs() < 1e-4);
            let world = camera.center - e.offset + Vec2::new(100., -50.);
            let displayed = camera.canvas_at(world, size, e);
            assert!(displayed.distance(size * 0.5 + Vec2::new(100., 50.) * scale) < 0.001);
            assert!(camera.world_at(displayed, size, e).distance(world) < 0.001);
        }
    }
    camera.parallax = 0.;
    for plane in &layout.planes {
        assert_eq!(camera.effects(plane, 1080., size.y).unwrap().scale, 0.8);
    }
    for dolly in [-1., -1.1, f32::INFINITY, f32::NAN] {
        camera.dolly = dolly;
        assert!(camera.validate().is_err());
    }
}
