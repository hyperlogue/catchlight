use crate::common;
use catchlight_core::{BlendMode, NodeId, Puppet, Vec2};
use catchlight_wgpu::{
    BlurTier, Framing, PrepareOptions, RenderContext, RenderTarget, SceneInstance, SceneItem,
    SceneRenderer, WgpuRenderer,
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
