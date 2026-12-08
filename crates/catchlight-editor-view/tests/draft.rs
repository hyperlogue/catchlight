//! Starting a mesh draft from a part, and what refuses one.

#![expect(clippy::expect_used, reason = "a test aborts on a broken fixture")]

use catchlight_core::formats::clm::{TextureAlpha, TextureEncoding};
use catchlight_core::{Model, ModelNodeKind, ModelTexture, NodeId, Vec2};
use catchlight_editor_view::{EditorView, MeshDraftError, PartMeshDraft};

fn lan() -> Model {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/characters/lan.clm"
    ))
    .expect("assets/characters/lan.clm needs its Git LFS object");
    Model::from_clm_bytes(&bytes).expect("lan.clm loads")
}

fn textured_part(model: &Model) -> NodeId {
    model
        .node_ids()
        .find(|id| {
            matches!(
                &model.node(id).map(|node| &node.kind),
                Some(ModelNodeKind::Part(part)) if part.albedo().is_some() && !part.mesh().verts.is_empty()
            )
        })
        .expect("lan has a textured part")
        .clone()
}

#[test]
fn a_draft_starts_as_the_parts_mesh_over_its_artwork() {
    let model = lan();
    let id = textured_part(&model);
    let ModelNodeKind::Part(part) = &model.node(&id).expect("the part").kind else {
        unreachable!("chosen as a part")
    };
    let draft = PartMeshDraft::new(&model, &id).expect("a draft");
    assert_eq!(Some(&draft.texture), part.albedo());
    assert_eq!(draft.draft.working().verts(), part.mesh().verts.as_slice());
    assert!(!draft.draft.dirty());

    // The rectangle's corners are where UV (0, 0) and (1, 1) land.
    let [top_left, bottom_right] = draft.texture_rect();
    let uv = draft.draft.uv_map();
    let at = |p: Vec2| Vec2::from_array(uv.uv(p.to_array()));
    assert!(at(top_left).abs_diff_eq(Vec2::ZERO, 1e-4), "{top_left}");
    assert!(
        at(bottom_right).abs_diff_eq(Vec2::ONE, 1e-4),
        "{bottom_right}"
    );
    assert!(top_left.y > bottom_right.y, "local space is Y up");

    let mut view = EditorView::new();
    view.replace_model(&model);
    let through_view = view.mesh_draft(&id).expect("a draft through the view");
    assert_eq!(through_view.texture, draft.texture);
    assert_eq!(through_view.draft.working(), draft.draft.working());
}

#[test]
fn a_draft_is_refused_without_a_part_or_readable_artwork() {
    let mut model = lan();
    let root = model.root().expect("a root").clone();
    assert!(matches!(
        PartMeshDraft::new(&model, &root),
        Err(MeshDraftError::NotAPart)
    ));
    let gone = NodeId::new("gone").expect("an id");
    assert!(matches!(
        PartMeshDraft::new(&model, &gone),
        Err(MeshDraftError::PartGone)
    ));
    assert_eq!(
        MeshDraftError::NotAPart.to_string(),
        "Select a textured part to edit its mesh."
    );

    let id = textured_part(&model);
    let mut hex = || 7;
    model
        .add_texture(
            &id,
            ModelTexture {
                encoding: TextureEncoding::Png,
                alpha: TextureAlpha::Straight,
                data: b"not a png"[..].into(),
            },
            &mut hex,
        )
        .expect("a texture");
    assert!(matches!(
        PartMeshDraft::new(&model, &id),
        Err(MeshDraftError::ArtworkUndecodable)
    ));

    model.set_part_albedo(&id, None).expect("cleared");
    let mut view = EditorView::new();
    view.replace_model(&model);
    assert!(matches!(
        view.mesh_draft(&id),
        Err(MeshDraftError::NoArtwork)
    ));
}
