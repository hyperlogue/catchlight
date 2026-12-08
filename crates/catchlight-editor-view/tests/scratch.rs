//! Scratch on a view's puppet, ended all at once.

#![expect(clippy::expect_used, reason = "a test aborts on a broken fixture")]

use catchlight_core::{Model, ModelNodeKind, NodeId, ScratchTransform, Vec2, Vec3};
use catchlight_editor_view::EditorView;

fn lan() -> EditorView {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/characters/lan.clm"
    ))
    .expect("assets/characters/lan.clm needs its Git LFS object");
    let model = Model::from_clm_bytes(&bytes).expect("lan.clm loads");
    let mut view = EditorView::new();
    view.replace_model(&model);
    view.tick(0.0);
    view
}

/// Two drawn parts, so one can carry a deform and the other a transform.
fn two_parts(view: &EditorView) -> (NodeId, NodeId) {
    let mut parts = view.model().node_ids().filter(|id| {
        matches!(
            view.model().node(id).map(|node| &node.kind),
            Some(ModelNodeKind::Part(_))
        ) && view.node_vertices(id).is_some_and(|v| !v.is_empty())
    });
    let first = parts.next().expect("lan has parts").clone();
    let second = parts.next().expect("lan has two parts").clone();
    (first, second)
}

#[test]
fn clear_all_scratch_ends_every_deform_and_transform() {
    let mut view = lan();
    let (deformed, moved) = two_parts(&view);
    let deformed_at = view.node_vertices(&deformed).unwrap();
    let moved_at = view.node_vertices(&moved).unwrap();

    let offsets = vec![Vec2::new(5.0, -3.0); deformed_at.len()];
    assert!(view.set_scratch_deform(&deformed, &offsets));
    let shift = ScratchTransform {
        translation: Some(
            view.node_local_transform(&moved).unwrap().translation + Vec3::new(40.0, 0.0, 0.0),
        ),
        ..ScratchTransform::default()
    };
    assert!(view.set_scratch_transform(&moved, shift));
    view.tick(0.0);
    assert_ne!(view.node_vertices(&deformed).unwrap(), deformed_at);
    assert_ne!(view.node_vertices(&moved).unwrap(), moved_at);

    view.clear_all_scratch();
    view.tick(0.0);
    let idx = view.puppet().node_idx(&moved).unwrap();
    assert!(view.puppet().scratch_transform(idx).is_none());
    let close = |a: &[Vec2], b: &[Vec2]| a.iter().zip(b).all(|(a, b)| (*a - *b).length() < 1e-3);
    assert!(
        close(&view.node_vertices(&deformed).unwrap(), &deformed_at),
        "the deform is gone"
    );
    assert!(
        close(&view.node_vertices(&moved).unwrap(), &moved_at),
        "the transform is gone"
    );
}
