//! What a press takes: the paint under it, never the bare mesh, and a part
//! that only shades after the parts that paint.

#![expect(clippy::expect_used, reason = "a test aborts on a broken fixture")]

use catchlight_core::formats::clm::{ClmIndices, ClmMesh, TextureAlpha, TextureEncoding};
use catchlight_core::{
    BlendMode, Model, ModelNode, ModelNodeKind, ModelPart, ModelTexture, NodeId, SeededHex, Vec2,
};
use catchlight_editor_view::EditorView;

fn png(image: image::RgbaImage) -> ModelTexture {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("encode a png");
    ModelTexture {
        encoding: TextureEncoding::Png,
        alpha: TextureAlpha::Straight,
        data: bytes.into_inner().into(),
    }
}

fn flat(alpha: u8) -> ModelTexture {
    png(image::RgbaImage::from_pixel(
        8,
        8,
        image::Rgba([200, 100, 50, alpha]),
    ))
}

fn opaque() -> ModelTexture {
    flat(255)
}

/// Opaque where `u < 0.5`, clear beyond.
fn left_half() -> ModelTexture {
    png(image::RgbaImage::from_fn(8, 8, |x, _| {
        image::Rgba([0, 0, 0, if x < 4 { 255 } else { 0 }])
    }))
}

struct Fixture {
    model: Model,
    hex: SeededHex,
}

impl Fixture {
    fn new() -> Self {
        Self {
            model: Model::new(),
            hex: SeededHex::new(7),
        }
    }

    /// A quad over `0..10` on both axes whose `u` runs left to right.
    fn part(&mut self, z: f32, blend: BlendMode, texture: ModelTexture) -> NodeId {
        let mesh = ClmMesh {
            verts: vec![0.0, 0.0, 10.0, 0.0, 10.0, 10.0, 0.0, 10.0],
            uvs: vec![0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
            indices: ClmIndices::U16(vec![0, 1, 2, 0, 2, 3]),
            origin: [0.0, 0.0],
        };
        let mut part = ModelPart::new(mesh);
        part.blend_mode = blend;
        let mut node = ModelNode::new("part", ModelNodeKind::Part(part));
        node.properties.z_order = z;
        let root = self
            .model
            .root()
            .expect("a fresh model has one root")
            .clone();
        let id = self
            .model
            .add_node(&root, node, &mut self.hex)
            .expect("add part");
        self.model
            .add_texture(&id, texture, &mut self.hex)
            .expect("add texture");
        id
    }

    fn view(&self) -> EditorView {
        let mut view = EditorView::new();
        view.replace_model(&self.model);
        view.tick(0.0);
        view
    }
}

#[test]
fn a_press_on_paint_under_a_shadow_takes_the_paint_and_lists_the_shadow_after_it() {
    let mut fixture = Fixture::new();
    let face = fixture.part(0.0, BlendMode::Normal, opaque());
    let shadow = fixture.part(1.0, BlendMode::Multiply, opaque());
    let mut view = fixture.view();
    assert_eq!(view.parts_at(Vec2::new(5.0, 5.0)), [face, shadow]);
}

#[test]
fn a_press_inside_a_mesh_on_clear_texels_takes_what_is_drawn_beneath() {
    let mut fixture = Fixture::new();
    let face = fixture.part(0.0, BlendMode::Normal, opaque());
    let sleeve = fixture.part(1.0, BlendMode::Normal, left_half());
    let mut view = fixture.view();
    assert_eq!(view.parts_at(Vec2::new(2.0, 5.0)), [sleeve, face.clone()]);
    assert_eq!(view.parts_at(Vec2::new(8.0, 5.0)), [face]);
    assert!(view.parts_at(Vec2::new(15.0, 5.0)).is_empty());
}

#[test]
fn a_front_part_under_half_alpha_leaves_the_press_to_what_is_beneath() {
    for (alpha, front_taken) in [(100, false), (160, true)] {
        let mut fixture = Fixture::new();
        let face = fixture.part(0.0, BlendMode::Normal, opaque());
        let veil = fixture.part(1.0, BlendMode::Normal, flat(alpha));
        let mut view = fixture.view();
        let expected = if front_taken {
            vec![veil, face]
        } else {
            vec![face]
        };
        assert_eq!(view.parts_at(Vec2::new(5.0, 5.0)), expected, "{alpha}");
    }
}

#[test]
fn a_texture_whose_bytes_change_under_its_id_is_read_again() {
    // Fixtures from the same seed give their parts and textures the same ids.
    let mut before = Fixture::new();
    let face = before.part(0.0, BlendMode::Normal, opaque());
    let mut after = Fixture::new();
    assert_eq!(after.part(0.0, BlendMode::Normal, left_half()), face);
    assert_eq!(before.model.texture_ids(), after.model.texture_ids());

    let mut view = before.view();
    assert_eq!(
        view.parts_at(Vec2::new(8.0, 5.0)),
        std::slice::from_ref(&face)
    );
    view.replace_model(&after.model);
    view.tick(0.0);
    assert!(view.parts_at(Vec2::new(8.0, 5.0)).is_empty());
    assert_eq!(view.parts_at(Vec2::new(2.0, 5.0)), [face]);
}
