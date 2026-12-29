use super::{at, composite, context, list, mask, masked, part, quad, tinted};
use crate::{RenderList, StencilMode};
use catchlight_core::{BlendMode, MaskMode};
use glam::Vec3;

#[test]
fn darken_changes_pixels_its_composite_misses() {
    let mut ctx = context(100, StencilMode::Auto, &[quad(1.0, 1.0)]);
    let mut list = RenderList::default();
    list.root_drawables
        .push(composite(1, 1.0, BlendMode::Darken));
    list.set_children(
        1,
        vec![
            composite(2, 1.0, BlendMode::Normal),
            composite(3, 1.0, BlendMode::Normal),
        ],
    );
    list.set_children(2, vec![part(0, 0.0, BlendMode::Normal)]);
    list.set_children(3, Vec::new());
    ctx.render(&list, Some(wgpu::Color::WHITE));
    let pixels = ctx.read_rgba().unwrap();
    assert_eq!(at(&pixels, 100, -0.98, 0.98), [0; 4]);
    assert_eq!(at(&pixels, 100, 0.0, 0.0), [255; 4]);

    // The same when it misses all of them, but not when it holds nothing.
    list.set_children(2, vec![part(0, 5.0, BlendMode::Normal)]);
    ctx.render(&list, Some(wgpu::Color::WHITE));
    assert!(ctx.read_rgba().unwrap().iter().all(|&v| v == 0));
    let empty = super::list(vec![composite(1, 1.0, BlendMode::Darken)]);
    ctx.render(&empty, Some(wgpu::Color::WHITE));
    assert!(ctx.read_rgba().unwrap().iter().all(|&v| v == 255));
    list.set_children(2, vec![part(0, 0.0, BlendMode::Normal)]);

    // Within another composite it reaches only what that one holds.
    list.root_drawables = vec![composite(4, 1.0, BlendMode::Add)];
    list.set_children(
        4,
        vec![
            part(1, 0.0, BlendMode::Normal),
            composite(1, 1.0, BlendMode::Darken),
        ],
    );
    let mut ctx = context(100, StencilMode::Auto, &[quad(0.5, 0.5), quad(1.0, 1.0)]);
    ctx.render(&list, Some(wgpu::Color::TRANSPARENT));
    let pixels = ctx.read_rgba().unwrap();
    assert_eq!(at(&pixels, 100, 0.0, 0.0), [255; 4]);
    assert_eq!(at(&pixels, 100, 0.4, 0.4), [0; 4]);
}

#[test]
fn a_composite_draws_at_the_size_the_target_was_resized_to() {
    let mut ctx = context(100, StencilMode::Auto, &[quad(1.0, 1.0)]);
    let mut list = RenderList::default();
    list.root_drawables
        .push(composite(1, 0.5, BlendMode::Normal));
    list.set_children(1, vec![part(0, 0.0, BlendMode::Normal)]);
    ctx.render(&list, Some(wgpu::Color::BLACK));
    let faded = at(&ctx.read_rgba().unwrap(), 100, 0.0, 0.0);
    assert_ne!(faded, [0, 0, 0, 255], "the composite draws");

    ctx.resize(300, 200);
    ctx.render(&list, Some(wgpu::Color::BLACK));
    let pixels = ctx.read_rgba().unwrap();
    let at = |x: usize, y: usize| &pixels[(y * 300 + x) * 4..][..4];
    // The quad covers the middle half of the target, here 75..225 by 50..150.
    for (x, y) in [(150, 100), (100, 75), (200, 125)] {
        assert_eq!(at(x, y), faded, "({x}, {y})");
    }
    assert_eq!(at(10, 10), &[0, 0, 0, 255]);
    assert_eq!(at(290, 190), &[0, 0, 0, 255]);
}

/// A composite that shows its parts as they are needs no texture, at the root
/// or within another.
#[test]
fn plain_composites_draw_their_parts_directly() {
    let mut ctx = context(64, StencilMode::Auto, &vec![quad(1.0, 1.0); 3]);
    let mut list = list(vec![
        part(0, -0.4, BlendMode::Normal),
        composite(1, 1.0, BlendMode::Normal),
    ]);
    list.set_children(
        1,
        vec![
            part(1, 0.0, BlendMode::Normal),
            composite(2, 1.0, BlendMode::Normal),
        ],
    );
    list.set_children(2, vec![part(2, 0.4, BlendMode::Normal)]);
    let stats = ctx.render(&list, Some(wgpu::Color::TRANSPARENT));
    assert_eq!((stats.drawn_parts, stats.drawn_composites), (3, 0));
    assert_eq!((stats.render_passes, stats.composite_slots_used), (1, 0));

    // One part that reads what is below it needs the texture again.
    list.set_children(2, vec![part(2, 0.4, BlendMode::Multiply)]);
    let stats = ctx.render(&list, Some(wgpu::Color::TRANSPARENT));
    assert_eq!((stats.drawn_parts, stats.drawn_composites), (3, 1));
    let pixels = ctx.read_rgba().unwrap();
    assert_eq!(
        at(&pixels, 64, 0.8, 0.0),
        [0; 4],
        "white times nothing below it"
    );
}

#[test]
fn siblings_take_turns_with_one_texture() {
    let mut ctx = context(64, StencilMode::Auto, &vec![quad(0.4, 1.0); 3]);
    let mut list = RenderList::default();
    let colors = [Vec3::X, Vec3::Y, Vec3::Z];
    for (i, color) in (0..).zip(colors) {
        list.root_drawables
            .push(composite(i + 1, 0.5, BlendMode::Normal));
        let child = part(i, i as f32 * 0.5 - 0.5, BlendMode::Normal);
        list.set_children(i + 1, vec![tinted(child, color)]);
    }
    let stats = ctx.render(&list, Some(wgpu::Color::BLACK));
    assert_eq!(stats.drawn_composites, 3);
    assert_eq!(stats.composite_slots_used, 1);
    assert_eq!(stats.render_passes, 6);
    let pixels = ctx.read_rgba().unwrap();
    for (i, color) in (0..).zip(colors) {
        let [r, g, b, _] = at(&pixels, 64, i as f32 * 0.5 - 0.5, 0.0);
        let shown = [r, g, b].map(|v| f32::from(u8::from(v > 0)));
        assert_eq!(shown, color.to_array(), "composite {i}");
    }
}

/// Blends that read what is below them need it copied, and one copy serves
/// all that do not cover each other.
#[test]
fn reading_blends_share_a_copy_unless_they_overlap() {
    let grey = Vec3::splat(0.5);
    for stencil in [StencilMode::Auto, StencilMode::Off] {
        let mut ctx = context(
            64,
            stencil,
            &[
                quad(2.0, 2.0),
                quad(0.4, 0.4),
                quad(0.4, 0.4),
                quad(0.4, 0.4),
            ],
        );
        let base = || tinted(part(0, 0.0, BlendMode::Normal), grey);
        let burn = |slot, x| tinted(part(slot, x, BlendMode::LinearBurn), grey);
        let mut list = RenderList::default();
        let clear = Some(wgpu::Color::BLACK);

        list.root_drawables = vec![base(), burn(1, -0.5), burn(2, 0.5)];
        let apart = ctx.render(&list, clear);
        assert_eq!(apart.render_passes, 2, "{stencil:?}");
        let pixels = ctx.read_rgba().unwrap();
        let once = at(&pixels, 64, 0.5, 0.0);
        assert_eq!(once, at(&pixels, 64, -0.5, 0.0));
        assert!(once[0] < at(&pixels, 64, 0.0, 0.0)[0], "{stencil:?}");

        // The part between them covers the first and is covered by the second.
        let light = part(3, 0.5, BlendMode::Normal);
        list.root_drawables = vec![base(), burn(1, 0.5), light, burn(2, 0.5)];
        let stacked = ctx.render(&list, clear);
        assert_eq!(stacked.render_passes, 3, "{stencil:?}");
        let burnt_white = at(&ctx.read_rgba().unwrap(), 64, 0.5, 0.0);
        assert!(burnt_white[0] > once[0], "{stencil:?}: {burnt_white:?}");

        // With nothing below but the clear, that is what they read.
        list.root_drawables = vec![part(1, 0.0, BlendMode::Overlay)];
        ctx.render(&list, clear);
        let stats = ctx.render(&list, Some(wgpu::Color::WHITE));
        assert_eq!(stats.drawn_parts, 1);
        assert!(ctx.read_rgba().unwrap().iter().all(|&v| v == 255));
    }
}

#[test]
fn a_masked_composite_that_reads_what_is_below_keeps_to_its_mask() {
    for stencil in [StencilMode::Auto, StencilMode::Off] {
        let meshes = [quad(2.0, 2.0), quad(1.0, 1.0), quad(0.5, 0.5)];
        let mut ctx = context(64, stencil, &meshes);
        let grey = Vec3::splat(0.5);
        let mut list = RenderList::default();
        let burn = composite(1, 1.0, BlendMode::LinearBurn);
        list.root_drawables = vec![
            tinted(part(0, 0.0, BlendMode::Normal), grey),
            masked(burn, &[mask(2, 0.0, MaskMode::Mask)]),
        ];
        list.set_children(1, vec![tinted(part(1, 0.0, BlendMode::Normal), grey)]);
        ctx.render(&list, Some(wgpu::Color::BLACK));
        let pixels = ctx.read_rgba().unwrap();
        let below = at(&pixels, 64, 0.8, 0.0);
        assert!(at(&pixels, 64, 0.0, 0.0)[0] < below[0], "{stencil:?}");
        assert_eq!(at(&pixels, 64, 0.4, 0.0), below, "{stencil:?}");
    }
}
