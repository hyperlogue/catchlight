use crate::{
    CompositeMaskPartData, CompositeMaskSourceData, DrawableInfo, MaskSourceData, RenderContext,
    RenderList,
};
use catchlight_core::{BlendMode, MaskMode, Mesh};

fn context() -> RenderContext {
    with_resources(super::render_context(64, 64))
}

fn with_resources(mut ctx: RenderContext) -> RenderContext {
    ctx.renderer.upload_mesh(0, &Mesh::quad(1.0, 1.0)).unwrap();
    ctx.renderer
        .upload_textures([(
            0,
            &catchlight_core::DecodedTexture {
                width: 4,
                height: 4,
                rgba: vec![255; 64].into(),
            },
        )])
        .unwrap();
    ctx
}

fn part(x: f32, blend_mode: BlendMode) -> DrawableInfo {
    DrawableInfo::Part {
        mesh_id: 0,
        texture_id: 0,
        transform: glam::Mat4::from_translation(glam::vec3(x, 0.0, 0.0)),
        z_order: 0.0,
        blend_mode,
        opacity: 1.0,
        tint: glam::Vec3::ONE,
        screen_tint: glam::Vec3::ZERO,
        mask_sources: Default::default(),
        mask_threshold: 0.5,
    }
}

fn composite(node_id: u32, blend_mode: BlendMode) -> DrawableInfo {
    DrawableInfo::Composite {
        node_id,
        z_order: 0.0,
        blend_mode,
        opacity: 0.75,
        tint: glam::Vec3::ONE,
        screen_tint: glam::Vec3::ZERO,
        mask_sources: Default::default(),
        mask_threshold: 0.5,
    }
}

#[test]
fn offscreen_parts_and_nested_composites_only_clear_the_frame() {
    let mut ctx = context();
    let mut list = RenderList {
        root_drawables: vec![
            part(3.0, BlendMode::Normal),
            part(-3.0, BlendMode::Overlay),
            composite(1, BlendMode::Normal),
            composite(2, BlendMode::ColorBurn),
        ],
        ..Default::default()
    };
    list.set_children(1, vec![composite(3, BlendMode::Normal)]);
    list.set_children(2, vec![part(3.0, BlendMode::Normal)]);
    list.set_children(3, vec![part(3.0, BlendMode::Normal)]);
    let stats = ctx.render(&list, Some(wgpu::Color::WHITE));
    assert_eq!(stats.total_draw_calls, 0);
    assert_eq!(stats.render_passes, 1);
    assert_eq!(stats.composite_slots_used, 0);
    assert_eq!(ctx.renderer.frame_stats().instance_slots_written, 0);
    assert_eq!(ctx.renderer.frame_stats().part_uniform_writes, 0);
    assert!(ctx.read_rgba().unwrap().iter().all(|&v| v == 255));
}

#[test]
fn culled_barriers_preserve_pixels_and_pending_batches() {
    let mut ctx = context();
    for opacity in [None, Some(0.75), Some(1.0)] {
        let nested = opacity.is_some();
        let mut list = RenderList::default();
        let visible = vec![part(-0.3, BlendMode::Normal), part(0.3, BlendMode::Normal)];
        if nested {
            let mut group = composite(1, BlendMode::Normal);
            if let DrawableInfo::Composite { opacity: value, .. } = &mut group {
                *value = opacity.unwrap();
            }
            list.root_drawables.push(group);
            list.set_children(1, visible);
        } else {
            list.root_drawables = visible;
        }
        let expected = ctx.render(&list, Some(wgpu::Color::TRANSPARENT));
        let pixels = ctx.read_rgba().unwrap();
        let children = if nested {
            list.composite_children.get_mut(&1).unwrap()
        } else {
            &mut list.root_drawables
        };
        children.insert(1, part(3.0, BlendMode::Overlay));
        children.insert(1, composite(2, BlendMode::Normal));
        children.insert(0, part(3.0, BlendMode::ColorBurn));
        list.set_children(2, vec![part(3.0, BlendMode::Normal)]);
        let actual = ctx.render(&list, Some(wgpu::Color::TRANSPARENT));
        assert_eq!(actual.render_passes, expected.render_passes);
        assert_eq!(actual.total_draw_calls, expected.total_draw_calls);
        assert_eq!(ctx.read_rgba().unwrap(), pixels);
    }
}

#[test]
fn culling_keeps_darken_effects_and_clears_before_the_first_snapshot() {
    let mut ctx = context();
    let mut list = RenderList {
        root_drawables: vec![part(3.0, BlendMode::Normal), part(0.0, BlendMode::Overlay)],
        ..Default::default()
    };
    ctx.render(&list, Some(wgpu::Color::BLACK));
    let expected = ctx.render(&list, Some(wgpu::Color::WHITE));
    assert_eq!(expected.drawn_parts, 1);
    assert!(ctx.read_rgba().unwrap().iter().all(|&v| v == 255));

    list.root_drawables = vec![composite(1, BlendMode::Darken)];
    list.set_children(1, vec![part(3.0, BlendMode::Normal)]);
    let stats = ctx.render(&list, Some(wgpu::Color::WHITE));
    assert_eq!(stats.drawn_parts, 0);
    assert_eq!(stats.drawn_composites, 1);
    assert!(ctx.read_rgba().unwrap().iter().all(|&v| v == 0));
}

#[test]
fn composite_masks_are_prepared_only_for_visible_receivers() {
    let mut ctx = context();
    let mut receiver = part(3.0, BlendMode::Normal);
    if let DrawableInfo::Part { mask_sources, .. } = &mut receiver {
        mask_sources.push(MaskSourceData::Composite {
            node_id: 7,
            mode: MaskMode::Mask,
        });
    }
    let mut list = RenderList::default();
    list.root_drawables.push(receiver);
    list.set_mask_source(
        7,
        CompositeMaskSourceData {
            opacity: 1.0,
            mask_threshold: 0.5,
            parts: vec![CompositeMaskPartData {
                mesh_id: 0,
                texture_id: 0,
                transform: glam::Mat4::IDENTITY,
                mask_threshold: 0.5,
            }],
        },
    );
    let stats = ctx.render(&list, Some(wgpu::Color::TRANSPARENT));
    assert_eq!(stats.total_draw_calls, 0);
    assert_eq!(stats.composite_slots_used, 0);
    if let DrawableInfo::Part { transform, .. } = &mut list.root_drawables[0] {
        *transform = glam::Mat4::IDENTITY;
    }
    let stats = ctx.render(&list, Some(wgpu::Color::TRANSPARENT));
    assert_eq!(stats.drawn_parts, 1);
    let pixels = ctx.read_rgba().unwrap();
    assert_eq!(&pixels[(32 * 64 + 32) * 4..][..4], &[255; 4]);
    assert_eq!(&pixels[..4], &[0; 4]);
}

#[test]
fn resident_mesh_without_triangles_draws_no_pixels_as_a_part_or_mask() {
    use catchlight_core::{MeshIndices, Vec2};

    let mut ctx = context();
    let empty = Mesh::new(
        vec![Vec2::new(-0.5, -0.5), Vec2::new(0.5, 0.5)],
        Vec::new(),
        MeshIndices::U16(Vec::new()),
        Vec2::ZERO,
    );
    ctx.renderer.upload_mesh(1, &empty).unwrap();
    let mut plain = part(0.0, BlendMode::Normal);
    let mut clipped = plain.clone();
    let mut empty_clipped = plain.clone();
    if let DrawableInfo::Part { mesh_id, .. } = &mut plain {
        *mesh_id = 1;
    }
    for (receiver, source, dst) in [(&mut clipped, 1, 0), (&mut empty_clipped, 0, 1)] {
        if let DrawableInfo::Part {
            mesh_id,
            mask_sources,
            ..
        } = receiver
        {
            *mesh_id = dst;
            mask_sources.push(MaskSourceData::Part {
                mesh_id: source,
                texture_id: 0,
                transform: glam::Mat4::IDENTITY,
                mode: MaskMode::Mask,
                mask_threshold: 0.5,
            });
        }
    }
    let list = RenderList {
        root_drawables: vec![plain, clipped, empty_clipped],
        ..Default::default()
    };
    let stats = ctx.render(&list, Some(wgpu::Color::TRANSPARENT));
    assert_eq!(stats.skipped_missing_mesh, 0);
    assert_eq!(stats.skipped_missing_mask_mesh, 0);
    assert!(ctx.read_rgba().unwrap().iter().all(|&v| v == 0));
}

#[test]
fn deferred_deforms_follow_visibility_and_mask_use() {
    let mut ctx = context();
    let set = ctx.renderer.first_deform_set();
    let mut list = RenderList {
        root_drawables: vec![part(0., BlendMode::Normal)],
        ..Default::default()
    };
    let clear = Some(wgpu::Color::TRANSPARENT);
    ctx.renderer.upload_mesh(1, &Mesh::quad(2., 2.)).unwrap();
    if let DrawableInfo::Part {
        mesh_id,
        mask_sources,
        ..
    } = &mut list.root_drawables[0]
    {
        *mesh_id = 1;
        mask_sources.push(MaskSourceData::Part {
            mesh_id: 0,
            texture_id: 0,
            transform: glam::Mat4::IDENTITY,
            mode: MaskMode::Mask,
            mask_threshold: 0.5,
        });
    }
    ctx.render(&list, clear);
    let expected_mask = ctx.read_rgba().unwrap();
    let masked = std::mem::replace(&mut list.root_drawables[0], part(5., BlendMode::Normal));
    for i in 1..=2 {
        let offsets = [glam::vec2(0.1 * i as f32, 0.); 4];
        ctx.renderer
            .upload_deforms(set, std::iter::once((0, i, &offsets[..], 0.2)))
            .unwrap();
        assert_eq!(ctx.render(&list, clear).deform_bytes_uploaded, 0);
    }
    list.root_drawables[0] = part(0., BlendMode::Normal);
    assert_eq!(ctx.render(&list, clear).deform_bytes_uploaded, 32);
    let shifted = ctx.read_rgba().unwrap();
    assert_eq!(shifted[(32 * 64 + 19) * 4 + 3], 0);
    assert_eq!(shifted[(32 * 64 + 49) * 4 + 3], 255);
    assert_eq!(ctx.render(&list, clear).deform_bytes_uploaded, 0);

    ctx.renderer
        .upload_deforms(set, std::iter::empty())
        .unwrap();
    assert_eq!(
        ctx.render(&RenderList::default(), clear)
            .deform_bytes_uploaded,
        0
    );
    list.root_drawables[0] = masked;
    assert_eq!(ctx.render(&list, clear).deform_bytes_uploaded, 32);
    assert!(ctx.read_rgba().unwrap() == expected_mask);
}

#[test]
fn page_draws_match_individual_meshes_across_gaps_and_material_changes() {
    let mut ctx = context();
    let mesh = Mesh::quad(0.14, 0.14);
    let mut list = RenderList::default();
    for id in 0..48 {
        ctx.renderer.upload_mesh(id, &mesh).unwrap();
        let mut draw = part(0., BlendMode::Normal);
        if let DrawableInfo::Part {
            mesh_id,
            transform,
            opacity,
            ..
        } = &mut draw
        {
            *mesh_id = id;
            *transform = glam::Mat4::from_translation(glam::vec3(
                (id % 8) as f32 * 0.22 - 0.8,
                (id / 8) as f32 * 0.23 - 0.65,
                0.,
            ));
            if id == 22 {
                *opacity = 0.5;
            }
        }
        if id != 2 {
            list.root_drawables.push(draw);
        }
    }
    let delta = [glam::vec2(0.12, 0.); 4];
    ctx.renderer
        .upload_deforms(
            ctx.renderer.first_deform_set(),
            std::iter::once((27, 1, &delta[..], 0.12)),
        )
        .unwrap();
    let clear = Some(wgpu::Color::TRANSPARENT);
    assert_eq!(ctx.render(&list, clear).total_draw_calls, 47);
    let expected = ctx.read_rgba().unwrap();
    ctx.renderer.pack_page(0, (0..48).map(|_| mesh.clone()));
    let stats = ctx.render(&list, clear);
    assert_eq!(stats.total_draw_calls, 5);
    assert_eq!(ctx.renderer.frame_stats().part_uniform_writes, 2);
    assert_eq!(ctx.read_rgba().unwrap(), expected);
}

#[test]
fn sampled_mask_shares_the_output_pass_without_clipping_the_prefix() {
    let (device, queue) = super::shared_context();
    let pipelines = crate::Pipelines::new(
        &device,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::PipelineOptions {
            stencil: crate::StencilMode::Off,
        },
    );
    let renderer = crate::WgpuRenderer::from_pipelines(device, queue, pipelines.into());
    let mut ctx = with_resources(RenderContext::with_renderer(renderer, 64, 64));
    let mut list = RenderList::default();
    let mesh = Mesh::quad(0.1, 0.1);
    for id in 1..=16 {
        ctx.renderer.upload_mesh(id, &mesh).unwrap();
        let mut draw = part(-0.9 + id as f32 * 0.03, BlendMode::Normal);
        if let DrawableInfo::Part { mesh_id, .. } = &mut draw {
            *mesh_id = id;
        }
        list.root_drawables.push(draw);
    }
    ctx.renderer.pack_page(1, (0..16).map(|_| mesh.clone()));
    let mut masked = part(0.5, BlendMode::Normal);
    if let DrawableInfo::Part { mask_sources, .. } = &mut masked {
        mask_sources.push(MaskSourceData::Part {
            mesh_id: 0,
            texture_id: 0,
            transform: glam::Mat4::IDENTITY,
            mode: MaskMode::Mask,
            mask_threshold: 0.5,
        });
    }
    list.root_drawables.push(masked);
    let stats = ctx.render(&list, Some(wgpu::Color::TRANSPARENT));
    assert_eq!(stats.render_passes, 2);
    assert_eq!(stats.total_draw_calls, 3);
    let pixels = ctx.read_rgba().unwrap();
    let alpha = |x: usize| pixels[(32 * 64 + x) * 4 + 3];
    assert!(alpha(10) > 0);
    assert!(alpha(39) > 0);
    assert_eq!(alpha(51), 0);
}
