#![expect(clippy::unwrap_used, reason = "broken fixture")]
use catchlight_core::{
    Model, ModelNode, ModelNodeKind, ModelPart, ModelTexture, NodeId, TexId, Vec2,
    formats::clm::{ClmIndices, ClmMesh, TextureAlpha, TextureEncoding},
};
use catchlight_extension_humanoid::Humanoid;
use catchlight_extension_scene::{Binding, Cast, Layout, Placement, Scene};
use catchlight_player::composition::{Composition, Occupancy};
use serde_json::json;
use std::collections::BTreeMap;

fn node(s: &str) -> NodeId {
    NodeId::new(s).unwrap()
}
fn quad(m: &mut Model, s: &str) {
    let mesh = ClmMesh {
        verts: vec![-1., 0., 1., 0., 1., 2., -1., 2.],
        uvs: vec![0., 1., 1., 1., 1., 0., 0., 0.],
        indices: ClmIndices::U16(vec![0, 1, 2, 0, 2, 3]),
        origin: [0.; 2],
    };
    let root = m.root().unwrap().clone();
    m.add_node_with_id(
        node(s),
        &root,
        ModelNode::new(s, ModelNodeKind::Part(ModelPart::new(mesh))),
    )
    .unwrap();
    let mut bytes = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(8, 8, image::Rgba([255; 4]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    m.add_texture_with_id(
        TexId::new(s).unwrap(),
        &node(s),
        ModelTexture {
            data: bytes.into_inner().into(),
            alpha: TextureAlpha::Straight,
            encoding: TextureEncoding::Png,
        },
    )
    .unwrap();
}
fn models() -> BTreeMap<String, Model> {
    let mut m = Model::new();
    for name in ["table", "embedded"] {
        quad(&mut m, name);
    }
    let layout:Layout=serde_json::from_value(json!({"reference_height":2,"planes":[
        {"id":"people","depth":0,"layers":[{"id":"base","items":[{"id":"rest","remainder":true},{"id":"host","cast_slot":{"name":"Host","position":[0,0],"default_bindings":[{"zone":"studio.forearms","layer":"hands"}],"default_occupant":{"node":"embedded"}}}]},{"id":"desk","items":[{"id":"wood","nodes":["table"]}]},{"id":"hands","items":[]}]},
        {"id":"near","depth":1,"parallax_depth":-1,"blur_scale":0,"layers":[{"id":"front","items":[]}]}
    ]})).unwrap();
    let scene = Scene::new(&m, layout).unwrap();
    *m.extension_or_default::<Scene>().unwrap() = scene;
    let mut all = BTreeMap::from([("set".into(), m)]);
    for key in ["bob", "mei", "plain"] {
        let mut m = Model::new();
        quad(&mut m, "body");
        quad(&mut m, key);
        if key != "plain" {
            m.extension_or_default::<Humanoid>()
                .unwrap()
                .set_zone("studio.forearms", [node(key)]);
        }
        all.insert(key.into(), m);
    }
    all
}
#[test]
fn swapping_uses_only_the_current_zones_and_preserves_the_last_valid_cast() {
    let models = models();
    let shot = serde_json::from_value(json!({"center":[0,1],"observer":[0.05,0]})).unwrap();
    let mut stage = Composition::new(
        Cast {
            scene: "set".into(),
            shot,
            ..Cast::default()
        },
        |k| models.get(k).cloned(),
        1.,
    )
    .unwrap();
    assert_eq!(stage.occupancy("host").unwrap(), Occupancy::Embedded);
    let pick = |s: &mut Composition| {
        s.pick(Vec2::new(43., 50.), Vec2::splat(100.))
            .unwrap()
            .unwrap()
            .node
    };
    assert_eq!(pick(&mut stage), node("table"));
    for name in ["bob", "mei", "plain", "bob"] {
        let c = stage.placing(
            "actor".into(),
            name.into(),
            Placement {
                cast_slot: Some("host".into()),
                flip_x: Some(true),
                ..Placement::default()
            },
        );
        stage.install(stage.candidate(c, &models, 1.).unwrap());
        assert_eq!(stage.occupancy("host").unwrap(), Occupancy::External);
        assert_eq!(
            pick(&mut stage),
            node(if name == "plain" { "table" } else { name })
        );
        let set = stage.instances().next().unwrap().0;
        let slot = set.puppet().node_idx(&node("embedded")).unwrap();
        assert!(!set.puppet().is_visible(slot));
    }
    let bind = |stage: &Composition, layer: &str| {
        stage
            .binding(
                "actor",
                Binding::Node {
                    node: node("bob"),
                    layer: layer.into(),
                },
                false,
            )
            .unwrap()
    };
    assert!(stage.candidate(bind(&stage, "front"), &models, 1.).is_err());
    assert_eq!(pick(&mut stage), node("bob"));
    stage.install(stage.candidate(bind(&stage, "base"), &models, 1.).unwrap());
    assert_eq!(pick(&mut stage), node("table"));
    for (reset, expect) in [(false, Occupancy::Empty), (true, Occupancy::Embedded)] {
        stage.install(
            stage
                .candidate(stage.slot_change("host", reset).unwrap(), &models, 1.)
                .unwrap(),
        );
        assert_eq!(stage.occupancy("host").unwrap(), expect);
    }
}
#[test]
fn camera_timeline_seeks_through_interruptions() {
    use catchlight_player::composition::View;
    let moves = serde_json::from_value::<Vec<_>>(json!([
        {"start":0,"center":[4,2],"height":0.5,"duration":2,"easing":"linear"},
        {"start":1,"center":[8,0],"height":2,"duration":1}
    ]))
    .unwrap();
    let mut v = View::timeline(Default::default(), &moves).unwrap();
    v.seek(1.).unwrap();
    assert_eq!(v.camera().height, 1.);
    let mid = v.camera();
    v.paused = true;
    v.advance(1.);
    assert_eq!(v.camera(), mid);
    v.paused = false;
    v.advance(1.);
    assert_eq!(v.camera().center, Vec2::new(8., 0.));
    v.seek(1.).unwrap();
    assert_eq!(v.camera(), mid);
}
