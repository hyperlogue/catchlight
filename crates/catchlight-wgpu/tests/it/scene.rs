use crate::common;
use catchlight_core::{BlendMode, NodeId, Puppet, Vec2};
use catchlight_wgpu::{
    BlurMode, BlurTier, Framing, PrepareOptions, RenderContext, RenderTarget, SceneInstance,
    SceneItem, SceneRenderer, WgpuRenderer,
};
use std::collections::HashMap;

fn target() -> RenderContext {
    let (device, queue) = common::shared_context();
    RenderContext::with_renderer(
        WgpuRenderer::new(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb),
        64,
        64,
    )
}
const fn item(plane: usize, mode: BlendMode, sigma: f32) -> SceneItem {
    SceneItem {
        plane,
        blend_mode: mode,
        sigma,
        offset: Vec2::ZERO,
        scale: 1.,
    }
}
fn art(build: &mut common::Build, width: f32, rgba: [u8; 4]) -> NodeId {
    let tex = build.texture(common::solid_texture(8, 8, rgba));
    build.part(
        &build.root(),
        "part",
        0.,
        common::quad(width, width),
        &tex,
        |_| {},
    )
}

#[test]
fn overlays_are_filtered_separately_and_preserve_their_destinations() {
    let ctx = target();
    let mut renderer = SceneRenderer::new(&ctx.renderer, PrepareOptions::default());
    let mut a = common::Build::new();
    let back = art(&mut a, 1., [120, 90, 75, 255]);
    let light = art(&mut a, 2., [50, 60, 70, 128]);
    let mut p = Puppet::new(&a.model);
    p.tick(&a.model, 0.);
    let routes = HashMap::from([(back, 0), (light, 1)]);
    let sources = [SceneInstance {
        model: &a.model,
        puppet: &p,
        routes: &routes,
    }];
    let view = ctx.target().create_view(&Default::default());
    for clear in [wgpu::Color::TRANSPARENT, wgpu::Color::WHITE] {
        for mode in [
            BlendMode::Normal,
            BlendMode::Multiply,
            BlendMode::Screen,
            BlendMode::Add,
            BlendMode::LinearDodge,
            BlendMode::Overlay,
        ] {
            for sigma in [0., 2.] {
                let layers = [item(0, BlendMode::Normal, sigma), item(0, mode, sigma)];
                let stats = renderer
                    .render(
                        &sources,
                        &layers,
                        Framing::centered(2.),
                        RenderTarget::copyable(&view),
                        clear,
                    )
                    .unwrap();
                assert_eq!(
                    stats.filters,
                    if sigma == 0. {
                        0
                    } else if mode == BlendMode::Normal {
                        1
                    } else {
                        2
                    }
                );
                assert_eq!(stats.isolations, 0);
                let pixels = ctx.read_rgba().unwrap();
                let center = &pixels[32 * 64 * 4 + 32 * 4..][..4];
                let corner = &pixels[8 * 64 * 4 + 8 * 4..][..4];
                assert_eq!(center[3], 255, "{mode:?} {sigma} {center:?}");
                match mode {
                    BlendMode::Multiply => {
                        assert!(center[0] < 115 && center[0] > 45, "{center:?}");
                        assert_eq!(corner[3], (clear.a * 255.) as u8);
                        if clear.a == 0. {
                            assert_eq!(corner, [0; 4]);
                        }
                    }
                    BlendMode::Screen | BlendMode::Add | BlendMode::LinearDodge => {
                        assert!(center[0] > 120, "{mode:?} {center:?}");
                        assert!(corner[3] > 0);
                    }
                    _ => {}
                }
                renderer.force_isolation = true;
                renderer
                    .render(
                        &sources,
                        &layers,
                        Framing::centered(2.),
                        RenderTarget::copyable(&view),
                        clear,
                    )
                    .unwrap();
                let isolated = ctx.read_rgba().unwrap();
                assert!(
                    isolated
                        .iter()
                        .zip(&pixels)
                        .all(|(a, b)| a.abs_diff(*b) <= 2)
                );
                renderer.force_isolation = false;
            }
        }
    }
}

#[test]
fn alternating_sharp_and_blurred_planes_reuse_their_targets() {
    let mut ctx = target();
    ctx.resize(320, 240);
    let view = ctx.target().create_view(&Default::default());
    let mut renderer = SceneRenderer::new(&ctx.renderer, PrepareOptions::default());
    // Exercise the scratch targets even on identical frames.
    renderer.blur_cache_budget = 0;
    let mut model = common::Build::new();
    let routes = HashMap::from([
        (art(&mut model, 1.8, [0, 0, 255, 255]), 0),
        (art(&mut model, 1.2, [255, 0, 0, 255]), 1),
        (art(&mut model, 1.0, [40, 60, 90, 120]), 2),
        (art(&mut model, 0.4, [255, 255, 255, 160]), 3),
    ]);
    let mut puppet = Puppet::new(&model.model);
    puppet.tick(&model.model, 0.);
    let sources = [SceneInstance {
        model: &model.model,
        puppet: &puppet,
        routes: &routes,
    }];
    let draw = |renderer: &mut SceneRenderer, far, near| {
        renderer
            .render(
                &sources,
                &[
                    item(0, BlendMode::Normal, far),
                    item(1, BlendMode::Normal, 0.),
                    item(1, BlendMode::Multiply, 0.),
                    item(2, BlendMode::Normal, near),
                ],
                Framing::centered(2.),
                RenderTarget::copyable(&view),
                wgpu::Color::TRANSPARENT,
            )
            .unwrap()
    };
    draw(&mut renderer, 2.1, 1.5);
    let before = ctx.read_rgba().unwrap();
    let moved = draw(&mut renderer, 2.6, 1.5);
    assert_eq!(moved.intermediates_created, 0);
    assert!(before != ctx.read_rgba().unwrap());

    for budget in [u64::MAX, 336 * 256 * 16] {
        renderer.scratch_budget = budget;
        for isolate in [false, true] {
            renderer.force_isolation = isolate;
            let first = draw(&mut renderer, 6., 1.5);
            assert_eq!(first.filters, 2);
            assert_eq!(first.max_reduction, if budget == u64::MAX { 1 } else { 2 });
            let pixels = ctx.read_rgba().unwrap();
            let next = draw(&mut renderer, 6., 1.5);
            assert_eq!(next.intermediates_created, 0, "{next:?}");
            assert!(pixels == ctx.read_rgba().unwrap());
        }
    }
}

#[test]
fn cached_parallax_crops_keep_the_kernel_border_and_blend_against_the_live_frame() {
    let mut ctx = target();
    ctx.resize(127, 95);
    let view = ctx.target().create_view(&Default::default());
    let mut model = common::Build::new();
    let routes = HashMap::from([(art(&mut model, 96.5, [200, 150, 90, 220]), 0)]);
    let mut puppet = Puppet::new(&model.model);
    puppet.tick(&model.model, 0.);
    let sources = [SceneInstance {
        model: &model.model,
        puppet: &puppet,
        routes: &routes,
    }];
    for (mode, blend, sigma) in [
        (BlurMode::Gaussian, BlendMode::Normal, 2.),
        (BlurMode::Disk, BlendMode::Multiply, 3.),
        (BlurMode::Disk, BlendMode::Overlay, 7.),
    ] {
        let mut renderer = SceneRenderer::new(&ctx.renderer, PrepareOptions::default());
        renderer.blur_mode = mode;
        let draw = |renderer: &mut SceneRenderer, center, offset, clear| {
            let layer = SceneItem {
                offset,
                ..item(0, blend, sigma)
            };
            renderer
                .render(
                    &sources,
                    &[layer],
                    Framing {
                        center,
                        height: 95.,
                    },
                    RenderTarget::copyable(&view),
                    clear,
                )
                .unwrap()
        };
        for _ in 0..2 {
            let warm = draw(
                &mut renderer,
                Vec2::ZERO,
                Vec2::ZERO,
                wgpu::Color::TRANSPARENT,
            );
            assert_eq!(warm.filters, 1);
        }
        let mut reference = SceneRenderer::new(&ctx.renderer, PrepareOptions::default());
        reference.blur_mode = mode;
        reference.blur_cache_budget = 0;
        let clear = wgpu::Color {
            r: 0.3,
            g: 0.4,
            b: 0.5,
            a: 1.,
        };
        for (x, hit) in [(1., true), (12., false), (10., true)] {
            let center = Vec2::new(x, -1.);
            let offset = Vec2::new(-1., 1.);
            let stats = draw(&mut renderer, center, offset, clear);
            assert_eq!(stats.blur_cache_hits, u32::from(hit));
            assert_eq!(stats.filters, u32::from(!hit));
            assert_eq!(stats.intermediates_created, 0);
            let cached = ctx.read_rgba().unwrap();
            draw(&mut reference, center, offset, clear);
            let fresh = ctx.read_rgba().unwrap();
            let error = cached
                .iter()
                .zip(fresh)
                .map(|(a, b)| a.abs_diff(b))
                .max()
                .unwrap();
            assert!(error <= 2, "{mode:?} {blend:?} {x}: {error}");
        }
    }
}

#[test]
fn blurred_planes_track_pose_optics_and_subpixel_motion_independently() {
    let ctx = target();
    let view = ctx.target().create_view(&Default::default());
    let mut model = common::Build::new();
    let routes = HashMap::from([(art(&mut model, 32., [255; 4]), 0)]);
    let mut puppet = Puppet::new(&model.model);
    let mut renderer = SceneRenderer::new(&ctx.renderer, PrepareOptions::default());
    let mut draw = |renderer: &mut SceneRenderer, height, sigma, offset, pose| {
        puppet.tick_with_root(
            &model.model,
            catchlight_core::Mat4::from_translation(catchlight_core::Vec3::new(pose, 0., 0.)),
            0.,
        );
        let mut layer = item(0, BlendMode::Normal, sigma);
        layer.offset.x = offset;
        renderer
            .render(
                &[SceneInstance {
                    model: &model.model,
                    puppet: &puppet,
                    routes: &routes,
                }],
                &[layer],
                Framing::centered(height),
                RenderTarget::copyable(&view),
                wgpu::Color::TRANSPARENT,
            )
            .unwrap()
            .blur_cache_hits
    };
    for _ in 0..2 {
        assert_eq!(draw(&mut renderer, 64., 2., 0., 0.), 0);
    }
    let original = ctx.read_rgba().unwrap();
    assert_eq!(draw(&mut renderer, 64., 2., 0.5, 0.), 1);
    let shifted = ctx.read_rgba().unwrap();
    let alpha = |pixels: &[u8], x: usize| u16::from(pixels[(32 * 64 + x) * 4 + 3]);
    let expected = (alpha(&original, 15) + alpha(&original, 16)) / 2;
    assert!(alpha(&shifted, 16).abs_diff(expected) <= 1);
    assert_eq!(draw(&mut renderer, 64., 2., 0., 0.), 1);
    assert!(original == ctx.read_rgba().unwrap());
    for (height, sigma, pose) in [(60., 2., 0.), (60., 1., 0.), (60., 1., 5.)] {
        for expected in [0, 0, 1] {
            assert_eq!(draw(&mut renderer, height, sigma, 0., pose), expected);
        }
    }
    renderer.blur_mode = BlurMode::Disk;
    for expected in [0, 0, 1] {
        assert_eq!(draw(&mut renderer, 60., 1., 0., 5.), expected);
    }
    renderer.blur_cache_budget = 64 * 64 * 4;
    for _ in 0..3 {
        assert_eq!(draw(&mut renderer, 60., 1., 0., 5.), 0);
    }
}

#[test]
fn a_deforming_hidden_mask_only_invalidates_its_own_plane() {
    let ctx = target();
    let view = ctx.target().create_view(&Default::default());
    let mut renderer = SceneRenderer::new(&ctx.renderer, PrepareOptions::default());
    let mut b = common::Build::new();
    let painted = art(&mut b, 2., [255, 0, 0, 255]);
    let mask = art(&mut b, 0.5, [255; 4]);
    let sky = art(&mut b, 2., [0, 0, 255, 128]);
    b.model.update_node(&mask, |n| n.enabled = false).unwrap();
    b.model
        .mask_add(&painted, &mask, catchlight_core::MaskMode::Mask)
        .unwrap();
    let mut puppet = Puppet::new(&b.model);
    puppet.tick(&b.model, 0.);
    let cutout = puppet.node_idx(&mask).unwrap();
    let routes = HashMap::from([(painted, 0), (sky, 1)]);
    let draw = |renderer: &mut SceneRenderer, puppet: &Puppet| {
        renderer
            .render(
                &[SceneInstance {
                    model: &b.model,
                    puppet,
                    routes: &routes,
                }],
                &[
                    item(0, BlendMode::Normal, 1.),
                    item(1, BlendMode::Normal, 2.),
                ],
                Framing::centered(2.),
                RenderTarget::copyable(&view),
                wgpu::Color::TRANSPARENT,
            )
            .unwrap()
    };
    for hits in [0, 0, 2] {
        assert_eq!(draw(&mut renderer, &puppet).blur_cache_hits, hits);
    }
    let red = |x: usize| ctx.read_rgba().unwrap()[(32 * 64 + x) * 4];
    assert!(red(32) > 100);
    for direction in [1., -1.] {
        puppet.set_scratch_deform(cutout, &[Vec2::new(direction * 0.5, 0.); 4]);
        puppet.combine_deforms();
        let stats = draw(&mut renderer, &puppet);
        assert_eq!((stats.filters, stats.blur_cache_hits), (1, 1));
        assert_eq!(red(32), 0);
        assert!(red(if direction > 0. { 48 } else { 16 }) > 100);
    }
}

#[test]
fn model_switches_preserve_order_without_consuming_camera_slots() {
    let ctx = target();
    let mut renderer = SceneRenderer::new(&ctx.renderer, PrepareOptions::default());
    let (mut a, mut b) = (common::Build::new(), common::Build::new());
    let mut layers = vec![];
    let mut routes = [HashMap::new(), HashMap::new()];
    for i in 0..135 {
        let n = if i % 2 == 0 {
            art(&mut a, if i == 134 { 0.5 } else { 2. }, [220, 0, 0, 255])
        } else {
            art(&mut b, 1., [0, 220, 0, 255])
        };
        routes[i % 2].insert(n, i);
        layers.push(item(0, BlendMode::Normal, 0.));
    }
    let mut pa = Puppet::new(&a.model);
    let mut pb = Puppet::new(&b.model);
    pa.tick(&a.model, 0.);
    pb.tick(&b.model, 0.);
    let view = ctx.target().create_view(&Default::default());
    let stats = renderer
        .render(
            &[
                SceneInstance {
                    model: &a.model,
                    puppet: &pa,
                    routes: &routes[0],
                },
                SceneInstance {
                    model: &b.model,
                    puppet: &pb,
                    routes: &routes[1],
                },
            ],
            &layers,
            Framing::centered(2.),
            RenderTarget::copyable(&view),
            wgpu::Color::TRANSPARENT,
        )
        .unwrap();
    assert_eq!(stats.contributions, 135);
    let pixels = ctx.read_rgba().unwrap();
    let sample = |x: usize| &pixels[32 * 64 * 4 + x * 4..][..3];
    assert!(sample(32)[0] > 210 && sample(21)[1] > 210 && sample(9)[0] > 210);
}

#[test]
fn padding_preserves_the_kernel_on_small_devices() {
    let tier = BlurTier::choose((3840, 2160), 50., 4096, u64::MAX).unwrap();
    assert_eq!(tier.reduction, 2);
    assert_eq!(tier.size, (2070, 1230));
    assert!(BlurTier::choose((3840, 2160), 50., 4096, 1).is_err());
}

#[test]
fn reflection_about_a_placement_anchor_keeps_a_deformed_weld_and_hidden_mask() {
    use catchlight_core::{
        BindingKey, BindingTarget, MaskMode, Mat4, ModelMeshGroup, ModelNodeKind, ModelParam,
        ModelWeld, Name, ParamId, SlotId, SlotPair, Vec3,
    };
    let mut b = common::Build::new();
    let root = b.root();
    let group = b.node(
        &root,
        "lattice",
        0.,
        ModelNodeKind::MeshGroup(ModelMeshGroup::new(common::quad(2., 2.))),
    );
    let red = b.texture(common::solid_texture(8, 8, [255, 0, 0, 255]));
    let green = b.texture(common::solid_texture(8, 8, [0, 255, 0, 255]));
    // Keep the seam inside solid texels so texture edge filtering cannot
    // imitate a geometric crack.
    let mut square = common::quad(20. / 32., 28. / 32.);
    for uv in &mut square.uvs {
        *uv = 0.25 + *uv * 0.5;
    }
    let left = b.part(&group, "left", 0., square.clone(), &red, |_| {});
    let right = b.part(&root, "right", 1., square, &green, |_| {});
    let mask = b.part(
        &root,
        "cutout",
        2.,
        common::quad(28. / 32., 18. / 32.),
        &green,
        |_| {},
    );
    for (id, x, y) in [(&left, -10., 0.), (&right, 10., 0.), (&mask, 2., 2.)] {
        b.model
            .update_node(id, |n| {
                n.transform.translation = [x / 32., y / 32., 0.];
                n.enabled = id != &mask;
            })
            .unwrap();
    }
    for part in [&left, &right] {
        b.model.mask_add(part, &mask, MaskMode::Mask).unwrap();
    }
    let mut pairs = vec![];
    for (name, l, r) in [("bottom", 1, 0), ("top", 2, 3)] {
        let slot = SlotId::new(name).unwrap();
        for (node, vertex) in [(&left, l), (&right, r)] {
            b.model.slot_add(node, slot.clone()).unwrap();
            b.model.slot_fill(node, &slot, vertex).unwrap();
        }
        pairs.push(SlotPair {
            a: slot.clone(),
            b: slot,
            weight: 0.5,
        });
    }
    b.model
        .set_welds(vec![ModelWeld::new(left.clone(), right.clone(), pairs)])
        .unwrap();
    let param = ParamId::new("pull").unwrap();
    b.model
        .add_param_with_id(
            param.clone(),
            ModelParam::new(Name::truncated("pull"), 0., 1., 0.),
        )
        .unwrap();
    let binding = BindingKey::new(param.clone(), group, BindingTarget::Deform);
    b.model.add_binding(&binding).unwrap();
    b.model
        .set_deform_vertices(&binding, [0, 0], vec![0.; 8])
        .unwrap();
    b.model
        .set_deform_vertices(&binding, [1, 0], [-4. / 32., 0.].repeat(4))
        .unwrap();
    let ctx = target();
    let mut renderer = SceneRenderer::new(&ctx.renderer, PrepareOptions::default());
    let mut puppet = Puppet::new(&b.model);
    let routes = HashMap::from([(left, 0), (right, 1)]);
    let view = ctx.target().create_view(&Default::default());
    let mut draw = |sign, pull| {
        let transform = Mat4::from_scale(Vec3::new(sign, 1., 1.))
            * Mat4::from_translation(Vec3::new(-4. / 32., 0., 0.));
        puppet.set_param_value(&param, pull);
        puppet.tick_with_root(&b.model, transform, 0.);
        renderer
            .render(
                &[SceneInstance {
                    model: &b.model,
                    puppet: &puppet,
                    routes: &routes,
                }],
                &[item(0, BlendMode::Normal, 0.); 2],
                Framing::centered(2.),
                RenderTarget::copyable(&view),
                wgpu::Color::TRANSPARENT,
            )
            .unwrap();
        ctx.read_rgba().unwrap()
    };
    let rest = draw(1., 0.);
    let pose = draw(1., 1.);
    let mirrored = draw(-1., 1.);
    let at = |x: usize, y: usize| (y * 64 + x) * 4;
    // The lattice pulls one side four pixels left. The weld shares
    // that motion, so the seam moves from x=28 to x=26.
    assert_eq!(rest[at(27, 32)], 255);
    assert_eq!(pose[at(25, 32)], 255);
    assert_eq!(pose[at(26, 32) + 1], 255);
    assert_eq!(pose[at(15, 32) + 3], 0);
    assert_eq!(pose[at(44, 32) + 3], 0);
    assert_eq!(pose[at(26, 20) + 3], 0);
    for y in 22..38 {
        for x in 17..43 {
            assert_eq!(pose[at(x, y) + 3], 255, "hole at {x} {y}");
        }
    }
    for y in 0..64 {
        for x in 0..64 {
            for i in 0..4 {
                assert!(
                    pose[at(x, y) + i].abs_diff(mirrored[at(63 - x, y) + i]) <= 2,
                    "{x} {y} channel {i}"
                );
            }
        }
    }
}

#[test]
fn a_characters_internal_multiply_cannot_darken_another_contribution() {
    let ctx = target();
    let mut renderer = SceneRenderer::new(&ctx.renderer, PrepareOptions::default());
    let mut b = common::Build::new();
    let below = art(&mut b, 2., [220, 0, 0, 255]);
    let black = b.texture(common::solid_texture(8, 8, [0, 0, 0, 255]));
    let shadow = b.part(
        &b.root(),
        "internal shadow",
        1.,
        common::quad(1., 1.),
        &black,
        |part| part.blend_mode = BlendMode::Multiply,
    );
    let mut puppet = Puppet::new(&b.model);
    puppet.tick(&b.model, 0.);
    let routes = HashMap::from([(below, 0), (shadow, 1)]);
    let view = ctx.target().create_view(&Default::default());
    for sigma in [0., 2.] {
        let stats = renderer
            .render(
                &[SceneInstance {
                    model: &b.model,
                    puppet: &puppet,
                    routes: &routes,
                }],
                &[item(0, BlendMode::Normal, sigma); 2],
                Framing::centered(2.),
                RenderTarget::copyable(&view),
                wgpu::Color::TRANSPARENT,
            )
            .unwrap();
        assert_eq!(stats.isolations, 1);
        assert!(ctx.read_rgba().unwrap()[32 * 64 * 4 + 32 * 4] > 210);
    }
}

#[test]
fn activation_shares_resident_art_and_failure_leaves_all_models_intact() {
    let ctx = target();
    let mut renderer = SceneRenderer::new(
        &ctx.renderer,
        PrepareOptions {
            max_decoded_texture_bytes: 2 * 8 * 8 * 4,
            ..PrepareOptions::default()
        },
    );
    let mut a = common::Build::new();
    art(&mut a, 1., [255; 4]);
    let extra = art(&mut a, 1., [128; 4]);
    let mut b = common::Build::new();
    art(&mut b, 1., [100; 4]);
    let more = art(&mut b, 1., [110; 4]);
    let excess = art(&mut b, 1., [120; 4]);
    let hidden = |model: &catchlight_core::Model, nodes: &[NodeId]| {
        let mut p = Puppet::new(model);
        p.set_enabled_overrides(model, nodes.iter().map(|id| (id.clone(), false)).collect());
        p.tick(model, 0.);
        p
    };
    let one = hidden(&a.model, &[extra]);
    let two = hidden(&a.model, &[]);
    let other = hidden(&b.model, &[more, excess]);
    let over = hidden(&b.model, &[]);
    let routes = HashMap::new();
    let first = |p| SceneInstance {
        model: &a.model,
        puppet: p,
        routes: &routes,
    };
    let second = |p| SceneInstance {
        model: &b.model,
        puppet: p,
        routes: &routes,
    };
    renderer.prepare(&[first(&one), second(&other)]).unwrap();
    let initial = renderer.cache_stats(&a.model).unwrap();
    assert_eq!(initial.1, 1);
    renderer
        .prepare(&[first(&one), first(&one), second(&other)])
        .unwrap();
    assert_eq!(renderer.cache_stats(&a.model).unwrap(), initial);
    assert!(
        renderer
            .prepare(&[first(&one), first(&two), second(&over)])
            .is_err()
    );
    assert_eq!(renderer.cache_stats(&a.model).unwrap(), initial);
    assert_eq!(renderer.cache_stats(&b.model).unwrap().1, 1);
    renderer
        .prepare(&[first(&one), first(&two), second(&other)])
        .unwrap();
    let (stats, count) = renderer.cache_stats(&a.model).unwrap();
    assert_eq!(
        (
            count,
            stats.texture_uploads,
            stats.mesh_uploads,
            stats.textures_kept
        ),
        (2, 2, 2, 1)
    );
    renderer.prepare(&[first(&one)]).unwrap();
    let (stats, count) = renderer.cache_stats(&a.model).unwrap();
    assert_eq!(
        (count, stats.texture_uploads, stats.mesh_uploads),
        (1, 2, 2)
    );
    assert!(renderer.cache_stats(&b.model).is_none());
}

#[test]
fn scene_blur_matches_the_discrete_gaussian_at_both_scratch_resolutions() {
    let ctx = target();
    let view = ctx.target().create_view(&Default::default());
    let mut renderer = SceneRenderer::new(&ctx.renderer, PrepareOptions::default());
    let mut square = common::Build::new();
    // Sample inside the solid texture so its transparent border cannot
    // soften the square before the plane filter sees it.
    let tex = square.texture(common::solid_texture(8, 8, [255; 4]));
    let mut mesh = common::quad(1., 1.);
    mesh.uvs.fill(0.5);
    let part = square.part(&square.root(), "square", 0., mesh, &tex, |_| {});
    let routes = HashMap::from([(part, 0)]);
    let mut puppet = Puppet::new(&square.model);
    puppet.tick(&square.model, 0.);
    let sources = [SceneInstance {
        model: &square.model,
        puppet: &puppet,
        routes: &routes,
    }];

    for (sigma, reduction) in [(0.01, 1), (1.5, 1), (2., 1), (15., 1), (1.5, 2), (6., 2)] {
        renderer.scratch_budget = if reduction == 1 {
            u64::MAX
        } else {
            64 * 64 * 16
        };
        let stats = renderer
            .render(
                &sources,
                &[item(0, BlendMode::Normal, sigma)],
                Framing::centered(2.),
                RenderTarget::copyable(&view),
                wgpu::Color::TRANSPARENT,
            )
            .unwrap();
        assert_eq!(stats.max_reduction, reduction);
        let pixels = ctx.read_rgba().unwrap();

        // In each axis the square covers output pixels 16..48. Convolve
        // at scratch resolution, then linearly sample at output centres.
        let k = reduction as i32;
        let s = sigma / k as f32;
        let radius = (3. * s).ceil() as i32;
        let weight = |i: i32| (-0.5 * (i as f32 / s).powi(2)).exp();
        let total = (-radius..=radius).map(weight).sum::<f32>();
        let covered = |x: i32| {
            (-radius..=radius)
                .filter(|i| (16 / k..48 / k).contains(&(x + i)))
                .map(weight)
                .sum::<f32>()
                / total
        };
        let axis: Vec<_> = (0..64)
            .map(|x| {
                let at = (x as f32 + 0.5) / k as f32 - 0.5;
                let i = at.floor() as i32;
                let t = at - i as f32;
                covered(i) * (1. - t) + covered(i + 1) * t
            })
            .collect();
        for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
            let expected = (axis[i % 64] * axis[i / 64] * 255.).round() as u8;
            assert!(
                pixel[3].abs_diff(expected) <= 2,
                "sigma {sigma}, reduction {k}, pixel {i}, expected {expected}, got {}",
                pixel[3]
            );
        }
    }
}

#[test]
fn disk_aperture_matches_a_circular_convolution_and_switches_without_reloading() {
    let ctx = target();
    let view = ctx.target().create_view(&Default::default());
    let mut renderer = SceneRenderer::new(&ctx.renderer, PrepareOptions::default());
    assert_eq!(renderer.blur_mode, BlurMode::Gaussian);
    let mut dot = common::Build::new();
    let tex = dot.texture(common::solid_texture(8, 8, [255; 4]));
    let mut mesh = common::quad(0.25, 0.25);
    mesh.uvs.fill(0.5);
    let part = dot.part(&dot.root(), "light", 0., mesh, &tex, |_| {});
    let routes = HashMap::from([(part, 0)]);
    let mut puppet = Puppet::new(&dot.model);
    puppet.tick(&dot.model, 0.);
    let sources = [SceneInstance {
        model: &dot.model,
        puppet: &puppet,
        routes: &routes,
    }];
    let mut draw = |mode, sigma, reduction| {
        renderer.blur_mode = mode;
        let stats = renderer
            .render(
                &sources,
                &[item(0, BlendMode::Normal, sigma)],
                Framing::centered(2.),
                RenderTarget::copyable(&view),
                wgpu::Color::TRANSPARENT,
            )
            .unwrap();
        assert_eq!(stats.max_reduction, reduction);
        assert_eq!(stats.filters, u32::from(sigma > 0.));
        ctx.read_rgba().unwrap()
    };
    let gaussian = draw(BlurMode::Gaussian, 4., 1);
    assert_eq!(draw(BlurMode::Disk, 0., 1), draw(BlurMode::Gaussian, 0., 1));
    for (sigma, k) in [(0.01, 1), (2.35, 1), (4., 1), (6., 1), (8., 2), (17., 4)] {
        let pixels = draw(BlurMode::Disk, sigma, k);
        // Naive convolution of the 8x8 light, independent of the shader's
        // row extents, paired samples and crop coordinates.
        let k = k as i32;
        let radius = 2. * sigma / k as f32;
        let weight = |x: i32, y: i32| (radius + 0.5 - (x as f32).hypot(y as f32)).clamp(0., 1.);
        let span = radius.ceil() as i32;
        let total = (-span..=span)
            .flat_map(|x| (-span..=span).map(move |y| weight(x, y)))
            .sum::<f32>();
        let light = 28 / k..36 / k;
        let alpha = |x: i32, y: i32| {
            light
                .clone()
                .flat_map(|i| light.clone().map(move |j| weight(x - i, y - j)))
                .sum::<f32>()
                / total
        };
        let axis = |x: usize| {
            let at = (x as f32 + 0.5) / k as f32 - 0.5;
            (at.floor() as i32, at - at.floor())
        };
        for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
            let (x, u) = axis(i % 64);
            let (y, v) = axis(i / 64);
            let row = |j| alpha(x, j) * (1. - u) + alpha(x + 1, j) * u;
            let expected = ((row(y) * (1. - v) + row(y + 1) * v) * 255.).round() as u8;
            assert!(
                pixel[3].abs_diff(expected) <= 2,
                "sigma {sigma}, reduction {k}, pixel {i}, expected {expected}, got {}",
                pixel[3]
            );
        }
    }
    assert_eq!(draw(BlurMode::Gaussian, 4., 1), gaussian);
}

#[test]
fn small_zoom_and_dolly_reproject_from_the_original_blur_without_drift() {
    let mut ctx = target();
    ctx.resize(512, 256);
    let view = ctx.target().create_view(&Default::default());
    let mut model = common::Build::new();
    let routes = HashMap::from([(art(&mut model, 320., [255; 4]), 0)]);
    let mut puppet = Puppet::new(&model.model);
    puppet.tick(&model.model, 0.);
    let sources = [SceneInstance {
        model: &model.model,
        puppet: &puppet,
        routes: &routes,
    }];
    let mut renderer = SceneRenderer::new(&ctx.renderer, PrepareOptions::default());
    let draw = |renderer: &mut SceneRenderer, zoom: f32, scale: f32, pan: f32, sigma: f32| {
        let layer = SceneItem {
            scale,
            offset: Vec2::new(8., 0.),
            ..item(0, BlendMode::Normal, sigma * zoom)
        };
        let stats = renderer
            .render(
                &sources,
                &[layer],
                Framing {
                    height: 256. / zoom,
                    center: Vec2::new(16. + pan, 0.),
                },
                RenderTarget::copyable(&view),
                wgpu::Color::TRANSPARENT,
            )
            .unwrap();
        assert_eq!(stats.filters + stats.blur_cache_hits, 1);
        stats.blur_cache_hits
    };
    for mode in [BlurMode::Gaussian, BlurMode::Disk] {
        renderer.blur_mode = mode;
        for _ in 0..2 {
            assert_eq!(draw(&mut renderer, 1., 1., 0., 2.), 0);
        }
        let original = ctx.read_rgba().unwrap();
        let alpha = |pixels: &[u8], x: usize| f32::from(pixels[(128 * 512 + x) * 4 + 3]);
        for (zoom, scale) in [(1.008, 1.), (1.004, 1.004), (1., 1.008), (0.992, 1.)] {
            assert_eq!(draw(&mut renderer, zoom, scale, 0., 2.), 1);
            let current = ctx.read_rgba().unwrap();
            assert!(current != original);
            for x in 8..504 {
                let source = 255.5 + (x as f32 - 255.5) / (zoom * scale);
                let left = source.floor() as usize;
                let expected = alpha(&original, left) * (1. - source.fract())
                    + alpha(&original, left + 1) * source.fract();
                assert!(
                    (alpha(&current, x) - expected).abs() <= 1.,
                    "{mode:?} {zoom} {scale} {x}"
                );
            }
        }
        // Stationary sky while the reference plane moves.
        assert_eq!(draw(&mut renderer, 1.004, 1. / 1.004, 0., 2.), 1);
        assert!(ctx.read_rgba().unwrap() == original);
        // A wider crop consumes some of the eight pixels of available margin.
        assert_eq!(draw(&mut renderer, 0.992, 1., 7., 2.), 0);
        assert_eq!(draw(&mut renderer, 1., 1., 7., 2.), 1);
        assert_eq!(draw(&mut renderer, 1.004, 1., 7., 2.), 0);
        assert_eq!(draw(&mut renderer, 1.004, 1., 7., 2.), 0);
        assert_eq!(draw(&mut renderer, 1.004, 1., 7., 2.), 1);
        assert_eq!(draw(&mut renderer, 1.004, 1., 7., 2.01), 0);
    }
}

#[test]
fn zoom_reversals_refresh_pixels_without_reallocating_textures() {
    let ctx = target();
    let view = ctx.target().create_view(&Default::default());
    let mut model = common::Build::new();
    let routes = HashMap::from([(art(&mut model, 1., [255; 4]), 0)]);
    let mut puppet = Puppet::new(&model.model);
    puppet.tick(&model.model, 0.);
    let sources = [SceneInstance {
        model: &model.model,
        puppet: &puppet,
        routes: &routes,
    }];
    let mut renderer = SceneRenderer::new(&ctx.renderer, PrepareOptions::default());
    let mut draw = |zoom: f32| {
        renderer
            .render(
                &sources,
                &[item(0, BlendMode::Normal, 2. * zoom)],
                Framing::centered(2. / zoom),
                RenderTarget::copyable(&view),
                wgpu::Color::TRANSPARENT,
            )
            .unwrap()
    };
    draw(1.05);
    draw(1.05);
    for zoom in [0.95, 1.05, 0.95, 1.05] {
        for hits in [0, 0, 1] {
            let stats = draw(zoom);
            assert_eq!(stats.blur_cache_hits, hits);
            assert_eq!(stats.intermediates_created, 0);
        }
    }
}
