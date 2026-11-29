#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]
//! Finding the head, upper body and full body from the art the head
//! controls carry.

use catchlight_core::extension::register_official;
use catchlight_core::formats::clm::{ClmIndices, ClmMesh};
use catchlight_core::geometry::Bounds2;
use catchlight_core::{
    BindingKey, BindingTarget, Model, ModelFormat, ModelNode, ModelNodeKind, ModelParam, ModelPart,
    Name, NodeId, ParamId, ScalarTarget, Vec2, load_model,
};
use catchlight_extension_humanoid::{BodyRegion, BodyRegions, ControlMapping, Humanoid};

fn rect(min: [f32; 2], max: [f32; 2]) -> ClmMesh {
    ClmMesh {
        verts: vec![
            min[0], min[1], max[0], min[1], max[0], max[1], min[0], max[1],
        ],
        uvs: vec![],
        indices: ClmIndices::U16(vec![0, 1, 2, 0, 2, 3]),
        origin: [0.0, 0.0],
    }
}

/// A body from y 0 to 8, a head from 8 to 10 that the `turn` param slides a
/// unit either way, and hair hanging from 10 to 0 that follows a fifth as
/// far. With `mapped`, head yaw drives `turn`.
fn figure(mapped: bool) -> Model {
    let mut model = Model::new();
    let root = model.root().unwrap().clone();
    let turn = ParamId::new("turn").unwrap();
    model
        .add_param_with_id(
            turn.clone(),
            ModelParam::new(Name::truncated("turn"), -1.0, 1.0, 0.0),
        )
        .unwrap();
    for (name, min, max, slide) in [
        ("body", [-3.0, 0.0], [3.0, 8.0], 0.0),
        ("head", [-1.0, 8.0], [1.0, 10.0], 1.0),
        ("hair", [-1.5, 0.0], [-1.2, 10.0], 0.2),
    ] {
        let id = NodeId::new(name).unwrap();
        model
            .add_node_with_id(
                id.clone(),
                &root,
                ModelNode::new(name, ModelNodeKind::Part(ModelPart::new(rect(min, max)))),
            )
            .unwrap();
        if slide != 0.0 {
            let key = BindingKey::new(turn.clone(), id, BindingTarget::Scalar(ScalarTarget::Tx));
            model
                .add_binding_with_positions(&key, vec![vec![0.0, 0.5, 1.0]])
                .unwrap();
            for (cell, value) in [(0, -slide), (1, 0.0), (2, slide)] {
                model.set_binding_key(&key, [cell, 0], value).unwrap();
            }
        }
    }
    if mapped {
        model.extension_or_default::<Humanoid>().unwrap().set(
            "head_yaw",
            ControlMapping {
                param: turn,
                stops: [-1.0, 0.0, 1.0],
            },
        );
    }
    model
}

fn b(min: [f32; 2], max: [f32; 2]) -> Bounds2 {
    Bounds2 {
        min: Vec2::from(min),
        max: Vec2::from(max),
    }
}

#[test]
fn the_head_is_the_art_the_head_controls_carry() {
    register_official::<Humanoid>().ok();
    let regions = BodyRegions::of(&figure(true)).unwrap();
    assert_eq!(regions.head, Some(b([-1.0, 8.0], [1.0, 10.0])));
    assert_eq!(regions.full_body, Some(b([-3.0, 0.0], [3.0, 10.0])));
    // The band from the crown to a head below the chin holds the
    // body's top edge and the hair's top, not their bottoms.
    assert_eq!(regions.upper_body, Some(b([-3.0, 8.0], [3.0, 10.0])));
    assert_eq!(regions.get(BodyRegion::Head), regions.head);
}

#[test]
fn without_head_controls_only_the_full_body_is_known() {
    register_official::<Humanoid>().ok();
    let regions = BodyRegions::of(&figure(false)).unwrap();
    assert_eq!(regions.head, None);
    assert_eq!(regions.upper_body, None);
    assert_eq!(regions.full_body, Some(b([-3.0, 0.0], [3.0, 10.0])));
}

#[test]
fn lan_head_is_her_face_and_hair_not_her_long_hair() {
    register_official::<Humanoid>().ok();
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/models/lan.clm"
    ))
    .unwrap();
    let model = load_model(&bytes, ModelFormat::Clm).unwrap();
    let regions = BodyRegions::of(&model).unwrap();
    let [head, upper, full] = BodyRegion::ALL.map(|region| regions.get(region).unwrap());
    // Her face part spans x -102..97, y 689..937; her front hair hangs to
    // y 422 and her neck starts at y 645.
    assert!(head.min.x < -102.0 && head.max.x > 97.0, "{head:?}");
    assert!(head.min.y < 689.0 && head.max.y > 937.0, "{head:?}");
    assert!(head.min.y > 600.0, "long hair counted as head: {head:?}");
    // Her waist is near y 350 and her feet near y -940.
    assert!(upper.min.y > 100.0 && upper.min.y < 450.0, "{upper:?}");
    assert!(upper.max.y >= head.max.y);
    assert!(full.min.y < -900.0 && full.max.y >= head.max.y, "{full:?}");
}
