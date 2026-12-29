use super::{at, composite, context, list, mask, masked, part, quad, tinted};
use crate::{
    CompositeMaskPartData, CompositeMaskSourceData, DrawableInfo, MaskSourceData, StencilMode,
};
use catchlight_core::{BlendMode, MaskMode};
use glam::{Mat4, Vec3};

const CLEAR: Option<wgpu::Color> = Some(wgpu::Color::TRANSPARENT);
const MODES: [StencilMode; 2] = [StencilMode::Auto, StencilMode::Off];

/// Which of `xs` show something, in one row.
fn shown(pixels: &[u8], xs: &[f32]) -> Vec<bool> {
    xs.iter().map(|&x| at(pixels, 64, x, 0.0)[3] > 0).collect()
}

#[test]
fn masks_add_up_and_dodge_masks_cut_away() {
    let wide = part(0, 0.0, BlendMode::Normal);
    let left = |mode| mask(1, -0.5, mode);
    let right = |mode| mask(2, 0.5, mode);
    let middle = |mode| mask(3, 0.0, mode);
    let xs = [-0.6, 0.0, 0.6, 0.95];
    use MaskMode::{DodgeMask, Mask};
    for stencil in MODES {
        let meshes = [
            quad(2.0, 2.0),
            quad(0.8, 0.8),
            quad(0.8, 0.8),
            quad(0.4, 0.4),
        ];
        let mut ctx = context(64, stencil, &meshes);
        for (sources, expected) in [
            (vec![left(Mask)], [true, false, false, false]),
            (vec![left(Mask), right(Mask)], [true, false, true, false]),
            (vec![left(DodgeMask)], [false, true, true, true]),
            (
                vec![left(DodgeMask), right(DodgeMask)],
                [false, true, false, true],
            ),
            (
                vec![left(Mask), middle(Mask), right(DodgeMask)],
                [true, true, false, false],
            ),
        ] {
            let list = list(vec![masked(wide.clone(), &sources)]);
            ctx.render(&list, CLEAR);
            let pixels = ctx.read_rgba().unwrap();
            assert_eq!(shown(&pixels, &xs), expected, "{stencil:?} {sources:?}");
        }
    }
}

/// More masks than one texture has channels, some of them shared, over parts
/// that no mask clips.
#[test]
fn every_part_is_clipped_by_its_own_mask() {
    const N: u32 = 6;
    for stencil in MODES {
        let mut meshes = vec![quad(2.0, 0.6); N as usize];
        meshes.extend(vec![quad(0.2, 2.0); N as usize]);
        meshes.push(quad(0.1, 2.0));
        let mut ctx = context(64, stencil, &meshes);
        let column = |i: u32| i as f32 * 0.32 - 0.9;
        let mut list = list(vec![part(2 * N, 0.95, BlendMode::Normal)]);
        for i in 0..N {
            let color = Vec3::new(1.0, i as f32 / N as f32, 0.0);
            let content = tinted(part(i, 0.0, BlendMode::Normal), color);
            let source = mask(N + i, column(i), MaskMode::Mask);
            list.root_drawables.push(masked(content, &[source]));
        }
        let stats = ctx.render(&list, CLEAR);
        let masks = if stencil == StencilMode::Off { 2 } else { 0 };
        let passes = if stencil == StencilMode::Off { 2 } else { 1 };
        assert_eq!(stats.render_passes, passes + masks, "{stencil:?}");
        let pixels = ctx.read_rgba().unwrap();
        for i in 0..N {
            let [_, g, _, a] = at(&pixels, 64, column(i), 0.0);
            assert_eq!(a, 255, "{stencil:?} column {i}");
            let level = (f32::from(g) / 255.0 * N as f32).round();
            assert_eq!(level as u32, i, "{stencil:?} column {i}");
            assert_eq!(at(&pixels, 64, column(i) + 0.16, 0.0)[3], 0);
        }
        assert_eq!(at(&pixels, 64, 0.95, 0.5), [255; 4]);
    }
}

#[test]
fn neighbours_with_one_mask_draw_it_once() {
    let mut ctx = context(64, StencilMode::Auto, &vec![quad(1.0, 1.0); 4]);
    let source = [mask(0, 0.0, MaskMode::Mask)];
    let mut list = list(
        (1..4)
            .map(|slot| masked(part(slot, 0.0, BlendMode::Normal), &source))
            .collect(),
    );
    let stats = ctx.render(&list, CLEAR);
    assert_eq!((stats.drawn_parts, stats.total_draw_calls), (3, 2));

    // A threshold of its own makes it another mask; so does another mode.
    list.root_drawables[2] = masked(
        part(3, 0.0, BlendMode::Normal),
        &[mask(0, 0.0, MaskMode::DodgeMask)],
    );
    let stats = ctx.render(&list, CLEAR);
    assert_eq!((stats.drawn_parts, stats.total_draw_calls), (3, 4));
}

#[test]
fn a_mask_that_misses_its_content_leaves_nothing_to_draw() {
    let mut ctx = context(64, StencilMode::Auto, &vec![quad(0.4, 0.4); 2]);
    let content = part(0, -0.5, BlendMode::Normal);
    let mut list = list(vec![masked(
        content.clone(),
        &[mask(1, 0.5, MaskMode::Mask)],
    )]);
    assert_eq!(ctx.render(&list, CLEAR).drawn_parts, 0);
    list.root_drawables = vec![masked(content, &[mask(1, 0.5, MaskMode::DodgeMask)])];
    let stats = ctx.render(&list, CLEAR);
    assert_eq!((stats.drawn_parts, stats.total_draw_calls), (1, 1));
    assert_eq!(at(&ctx.read_rgba().unwrap(), 64, -0.5, 0.0), [255; 4]);
}

#[test]
fn a_composite_masks_by_what_its_parts_cover() {
    let covering = |opacity| CompositeMaskSourceData {
        opacity,
        mask_threshold: 0.5,
        parts: (1..3)
            .map(|slot| CompositeMaskPartData {
                mesh_id: slot,
                texture_id: 0,
                transform: Mat4::from_translation(Vec3::X * (slot as f32 - 1.5)),
                mask_threshold: 0.5,
            })
            .collect(),
    };
    let xs = [-0.5, 0.0, 0.5];
    for stencil in MODES {
        let meshes = [quad(2.0, 2.0), quad(0.6, 0.6), quad(0.6, 0.6)];
        let mut ctx = context(64, stencil, &meshes);
        for (opacity, mode, expected) in [
            (1.0, MaskMode::Mask, [true, false, true]),
            (1.0, MaskMode::DodgeMask, [false, true, false]),
            (0.6, MaskMode::Mask, [true, false, true]),
            // Fainter than its threshold, or not there at all.
            (0.4, MaskMode::Mask, [false; 3]),
            (0.0, MaskMode::DodgeMask, [true; 3]),
        ] {
            let source = [MaskSourceData::Composite { node_id: 7, mode }];
            let mut list = list(vec![masked(part(0, 0.0, BlendMode::Normal), &source)]);
            list.set_mask_source(7, covering(opacity));
            ctx.render(&list, CLEAR);
            let pixels = ctx.read_rgba().unwrap();
            assert_eq!(
                shown(&pixels, &xs),
                expected,
                "{stencil:?} {opacity} {mode:?}"
            );

            // The same within a composite, which takes a second texture.
            let content = std::mem::take(&mut list.root_drawables);
            list.root_drawables = vec![composite(1, 0.5, BlendMode::Normal)];
            list.set_children(1, content);
            let stats = ctx.render(&list, CLEAR);
            assert_eq!(stats.composite_slots_used, 2);
            assert_eq!(shown(&ctx.read_rgba().unwrap(), &xs), expected);
        }
    }
}

#[test]
fn composite_masks_are_drawn_only_for_visible_content() {
    let mut ctx = context(64, StencilMode::Auto, &vec![quad(1.0, 1.0); 2]);
    let source = [MaskSourceData::Composite {
        node_id: 7,
        mode: MaskMode::Mask,
    }];
    let mut list = list(vec![masked(part(0, 3.0, BlendMode::Normal), &source)]);
    list.set_mask_source(
        7,
        CompositeMaskSourceData {
            opacity: 1.0,
            mask_threshold: 0.5,
            parts: vec![CompositeMaskPartData {
                mesh_id: 1,
                texture_id: 0,
                transform: Mat4::IDENTITY,
                mask_threshold: 0.5,
            }],
        },
    );
    let stats = ctx.render(&list, CLEAR);
    assert_eq!(stats.total_draw_calls, 0);
    assert_eq!(stats.composite_slots_used, 0);
    if let DrawableInfo::Part { transform, .. } = &mut list.root_drawables[0] {
        *transform = Mat4::IDENTITY;
    }
    let stats = ctx.render(&list, CLEAR);
    assert_eq!(stats.drawn_parts, 1);
    let pixels = ctx.read_rgba().unwrap();
    assert_eq!(at(&pixels, 64, 0.0, 0.0), [255; 4]);
    assert_eq!(at(&pixels, 64, -0.98, 0.98), [0; 4]);
}
