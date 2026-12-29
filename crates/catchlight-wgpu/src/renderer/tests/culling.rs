use super::{composite, context, list, mask, masked, part, quad};
use crate::{RenderList, StencilMode};
use catchlight_core::{BlendMode, MaskMode};
use glam::{Mat4, Vec2, vec2, vec3};

const CLEAR: Option<wgpu::Color> = Some(wgpu::Color::TRANSPARENT);

#[test]
fn offscreen_parts_and_nested_composites_only_clear_the_frame() {
    let mut ctx = context(64, StencilMode::Auto, &vec![quad(1.0, 1.0); 4]);
    let mut list = list(vec![
        part(0, 3.0, BlendMode::Normal),
        part(1, -3.0, BlendMode::Overlay),
        composite(1, 0.75, BlendMode::Normal),
        composite(2, 0.75, BlendMode::ColorBurn),
    ]);
    list.set_children(1, vec![composite(3, 0.75, BlendMode::Normal)]);
    list.set_children(2, vec![part(2, 3.0, BlendMode::Normal)]);
    list.set_children(3, vec![part(3, 3.0, BlendMode::Normal)]);
    let stats = ctx.render(&list, Some(wgpu::Color::WHITE));
    assert_eq!(stats.total_draw_calls, 0);
    assert_eq!(stats.render_passes, 1);
    assert_eq!(stats.composite_slots_used, 0);
    assert!(ctx.read_rgba().unwrap().iter().all(|&v| v == 255));
}

#[test]
fn culled_drawables_change_neither_pixels_nor_passes() {
    let mut ctx = context(64, StencilMode::Auto, &vec![quad(1.0, 1.0); 5]);
    for opacity in [None, Some(0.75), Some(1.0)] {
        let mut list = RenderList::default();
        let visible = vec![
            part(0, -0.3, BlendMode::Normal),
            part(1, 0.3, BlendMode::Normal),
        ];
        if let Some(opacity) = opacity {
            list.root_drawables
                .push(composite(1, opacity, BlendMode::Normal));
            list.set_children(1, visible);
        } else {
            list.root_drawables = visible;
        }
        let expected = ctx.render(&list, CLEAR);
        let pixels = ctx.read_rgba().unwrap();
        let children = if opacity.is_some() {
            list.composite_children.get_mut(&1).unwrap()
        } else {
            &mut list.root_drawables
        };
        children.insert(1, part(2, 3.0, BlendMode::Overlay));
        children.insert(1, composite(2, 0.75, BlendMode::Normal));
        children.insert(0, part(3, 3.0, BlendMode::ColorBurn));
        list.set_children(2, vec![part(4, 3.0, BlendMode::Normal)]);
        let actual = ctx.render(&list, CLEAR);
        assert_eq!(actual.render_passes, expected.render_passes);
        assert_eq!(actual.total_draw_calls, expected.total_draw_calls);
        assert_eq!(ctx.read_rgba().unwrap(), pixels);
    }
}

#[test]
fn a_mesh_without_triangles_draws_no_pixels_as_a_part_or_mask() {
    let mut empty = quad(1.0, 1.0);
    empty.indices = catchlight_core::formats::clm::ClmIndices::U16(Vec::new());
    let mut ctx = context(
        64,
        StencilMode::Auto,
        &[quad(1.0, 1.0), empty.clone(), empty],
    );
    let list = list(vec![
        part(1, 0.0, BlendMode::Normal),
        masked(
            part(0, 0.0, BlendMode::Normal),
            &[mask(1, 0.0, MaskMode::Mask)],
        ),
        masked(
            part(2, 0.0, BlendMode::Normal),
            &[mask(0, 0.0, MaskMode::Mask)],
        ),
    ]);
    let stats = ctx.render(&list, CLEAR);
    assert_eq!(stats.skipped_missing_mesh, 0);
    assert_eq!(stats.skipped_missing_mask_mesh, 0);
    assert_eq!(stats.total_draw_calls, 0);
    assert!(ctx.read_rgba().unwrap().iter().all(|&v| v == 0));
}

#[test]
fn deforms_are_uploaded_only_for_the_meshes_a_frame_draws() {
    let mut ctx = context(64, StencilMode::Auto, &[quad(1.0, 1.0), quad(2.0, 2.0)]);
    let set = ctx.renderer.first_deform_set();
    let content = part(1, 0.0, BlendMode::Normal);
    let source = [mask(0, 0.0, MaskMode::Mask)];
    let clipped = list(vec![masked(content, &source)]);
    ctx.render(&clipped, CLEAR);
    let clipped_at_rest = ctx.read_rgba().unwrap();

    let away = list(vec![part(0, 5.0, BlendMode::Normal)]);
    for i in 1..=2 {
        let offsets = [vec2(0.1 * i as f32, 0.0); 4];
        ctx.renderer
            .stage_deforms(set, std::iter::once((0, i, &offsets[..], 0.2)))
            .unwrap();
        assert_eq!(ctx.render(&away, CLEAR).deform_bytes_uploaded, 0);
    }
    let shown = list(vec![part(0, 0.0, BlendMode::Normal)]);
    assert_eq!(ctx.render(&shown, CLEAR).deform_bytes_uploaded, 32);
    let shifted = ctx.read_rgba().unwrap();
    assert_eq!(shifted[(32 * 64 + 19) * 4 + 3], 0);
    assert_eq!(shifted[(32 * 64 + 49) * 4 + 3], 255);
    assert_eq!(ctx.render(&shown, CLEAR).deform_bytes_uploaded, 0);

    ctx.renderer.stage_deforms(set, std::iter::empty()).unwrap();
    let nothing = ctx.render(&RenderList::default(), CLEAR);
    assert_eq!(nothing.deform_bytes_uploaded, 0);
    assert_eq!(ctx.render(&clipped, CLEAR).deform_bytes_uploaded, 32);
    assert!(ctx.read_rgba().unwrap() == clipped_at_rest);
}

#[test]
fn neighbours_that_share_a_texture_draw_together() {
    let mut ctx = context(64, StencilMode::Auto, &vec![quad(0.14, 0.14); 48]);
    let mut one_by_one = context(64, StencilMode::Auto, &vec![quad(0.14, 0.14); 48]);
    let mut drawables = Vec::new();
    for slot in 0..48 {
        let mut draw = part(slot, 0.0, BlendMode::Normal);
        if let crate::DrawableInfo::Part {
            transform, opacity, ..
        } = &mut draw
        {
            *transform = Mat4::from_translation(vec3(
                (slot % 8) as f32 * 0.22 - 0.8,
                (slot / 8) as f32 * 0.23 - 0.65,
                0.0,
            ));
            if slot == 22 {
                *opacity = 0.5;
            }
        }
        if slot != 2 {
            drawables.push(draw);
        }
    }
    let delta = [Vec2::new(0.12, 0.0); 4];
    for ctx in [&mut ctx, &mut one_by_one] {
        let set = ctx.renderer.first_deform_set();
        ctx.renderer
            .stage_deforms(set, std::iter::once((27, 1, &delta[..], 0.12)))
            .unwrap();
    }
    let together = list(drawables.clone());
    let stats = ctx.render(&together, CLEAR);
    assert_eq!(stats.drawn_parts, 47);
    assert_eq!(stats.total_draw_calls, 2, "one on either side of the gap");

    // The quads overlap nowhere, so any order draws the same.
    let (even, odd) = drawables.into_iter().enumerate().fold(
        (Vec::new(), Vec::new()),
        |(mut even, mut odd), (i, draw)| {
            if i % 2 == 0 { &mut even } else { &mut odd }.push(draw);
            (even, odd)
        },
    );
    let apart = list([even, odd].concat());
    assert!(one_by_one.render(&apart, CLEAR).total_draw_calls > 40);
    assert_eq!(ctx.read_rgba().unwrap(), one_by_one.read_rgba().unwrap());
}
