//! Frames rendered off-screen and read back: the model against the
//! renderer's own headless path, backgrounds, primitives, switching scenes,
//! edits and the moving flag.

mod common;

use std::time::{Duration, Instant};

use catchlight_core::{NodeId, TexId, Vec2};
use catchlight_editor_frame::FrameRenderer;
use catchlight_editor_protocol::{Camera, Command, NodePatch};
use catchlight_editor_workbench::{
    Backdrop, Background, Color, Content, Look, OverlayStyle, Primitive, Scene, SceneHandle, Stroke,
};
use catchlight_wgpu::{Framing, PrepareOptions, RenderCache, RenderContext, WgpuRenderer, collect};

use common::{Bench, Offscreen, Pixels, assert_near, blend, frame, frame_with, gpu, renderer};

const RED: Color = Color::hex(0xff0000);
const GREEN: Color = Color::hex(0x00ff00);
const BLUE: Color = Color::hex(0x0000ff);

const fn rgb(color: Color) -> [u8; 3] {
    [color.r, color.g, color.b]
}

const fn opaque(color: Color) -> [u8; 4] {
    [color.r, color.g, color.b, 255]
}

fn canvas() -> [u8; 4] {
    opaque(OverlayStyle::default().canvas)
}

/// A scene showing only its background and primitives.
fn bare(scene: &SceneHandle, background: Background) {
    let mut scene = scene.lock();
    scene.set_content(Content::Nothing);
    scene.set_background(background);
}

fn shapes(primitives: Vec<Primitive>) -> impl FnOnce(&Scene, &mut Vec<Primitive>) {
    move |_, out| out.extend(primitives)
}

#[test]
fn the_model_draws_as_the_renderer_draws_it_over_the_canvas() {
    let mut bench = Bench::new();
    let (_, scene) = bench.open("assets/characters/lan.clm");
    scene.lock().set_background(Background::Plain);
    let size = [240, 360];
    let target = Offscreen::new(size);
    let mut renderer = renderer();

    // The first frame copies the model under the lock and builds its GPU
    // copy unlocked, so it shows the background only and asks for another.
    {
        let mut locked = scene.lock();
        renderer.prepare(&mut locked, Duration::ZERO).unwrap();
        assert!(locked.moving(), "the model's first frame is still to come");
    }
    assert_eq!(
        renderer.stats().texture_uploads,
        0,
        "nothing is uploaded with the scene locked"
    );
    renderer.draw(&target.target(1.0)).unwrap();
    assert!(renderer.stats().texture_uploads > 0);
    let first = target.read();
    assert!(
        first.rgba.chunks(4).all(|pixel| pixel == canvas()),
        "the first frame is the background alone"
    );

    let drawn = frame(&mut renderer, &scene, &target, 1.0);
    assert!(
        !scene.lock().moving(),
        "the model is drawn and nothing moves"
    );

    let reference = {
        let gpu = gpu();
        let scene = scene.lock();
        let (model, puppet) = scene.view().model_and_puppet();
        let camera = scene.camera();
        let mut context = RenderContext::with_renderer(
            WgpuRenderer::new(
                gpu.device.clone(),
                gpu.queue.clone(),
                wgpu::TextureFormat::Rgba8UnormSrgb,
            ),
            size[0],
            size[1],
        );
        let mut cache =
            RenderCache::prepare(&mut context.renderer, model, PrepareOptions::default()).unwrap();
        cache.refresh(&mut context.renderer, model, puppet).unwrap();
        let list = collect(&cache, puppet);
        let [r, g, b] = rgb(OverlayStyle::default().canvas).map(linear);
        let clear = wgpu::Color { r, g, b, a: 1.0 };
        let framing = Framing {
            center: Vec2::from_array(camera.center),
            height: camera.height,
        };
        let rgba = context
            .render_rgba(&list, framing, size[0], size[1], Some(clear))
            .unwrap();
        Pixels {
            width: size[0],
            height: size[1],
            rgba,
        }
    };

    let mut worst = 0;
    let mut model_pixels = 0;
    for (ours, theirs) in drawn.rgba.chunks(4).zip(reference.rgba.chunks(4)) {
        let diff = ours
            .iter()
            .zip(theirs)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        worst = worst.max(diff);
        if theirs[..3] != canvas()[..3] {
            model_pixels += 1;
        }
    }
    assert!(
        model_pixels > 10_000,
        "the model covers only {model_pixels} pixels; the camera missed it"
    );
    assert!(worst <= 1, "a pixel differs from the renderer's by {worst}");
}

fn linear(encoded: u8) -> f64 {
    let c = f64::from(encoded) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[test]
fn a_plain_background_is_the_canvas_colour() {
    let mut bench = Bench::new();
    let (_, scene) = bench.open("tests/models/quad_over_bg.clm");
    bare(&scene, Background::Plain);
    let target = Offscreen::new([40, 30]);
    let drawn = frame(&mut renderer(), &scene, &target, 1.0);
    assert!(drawn.rgba.chunks(4).all(|pixel| pixel == canvas()));
}

#[test]
fn the_dot_grid_is_fixed_to_the_screen_every_24_logical_pixels() {
    let mut bench = Bench::new();
    let (_, scene) = bench.open("tests/models/quad_over_bg.clm");
    bare(&scene, Background::Dots);
    let style = OverlayStyle::default();
    let dot_alpha = f32::from(style.dots.a) / 255.0;
    let mut renderer = renderer();

    // At scale 1 a dot's centre falls on a pixel corner, so the four pixels
    // around it each take about half of it.
    let target = Offscreen::new([60, 60]);
    let drawn = frame(&mut renderer, &scene, &target, 1.0);
    for (x, y) in [(11, 11), (12, 12), (35, 35), (36, 12)] {
        assert_near(
            drawn.at(x, y),
            blend(rgb(style.canvas), rgb(style.dots), dot_alpha * 0.49),
            1,
            &format!("dot pixel ({x}, {y}) at scale 1"),
        );
    }
    for (x, y) in [(0, 0), (5, 5), (20, 12), (24, 24)] {
        assert_eq!(drawn.at(x, y), canvas(), "between dots at ({x}, {y})");
    }

    // At scale 2 the dot is 2.8 pixels across, centred at (24, 24).
    let target = Offscreen::new([120, 120]);
    let drawn = frame(&mut renderer, &scene, &target, 2.0);
    let full = blend(rgb(style.canvas), rgb(style.dots), dot_alpha);
    for (x, y) in [(23, 23), (24, 24), (71, 71), (72, 24)] {
        assert_near(
            drawn.at(x, y),
            full,
            1,
            &format!("dot ({x}, {y}) at scale 2"),
        );
    }
    for (x, y) in [(10, 10), (40, 24), (48, 48)] {
        assert_eq!(
            drawn.at(x, y),
            canvas(),
            "between dots at ({x}, {y}), scale 2"
        );
    }
}

#[test]
fn the_checkerboard_alternates_every_10_logical_pixels() {
    let mut bench = Bench::new();
    let (_, scene) = bench.open("tests/models/quad_over_bg.clm");
    bare(&scene, Background::Checker);
    let style = OverlayStyle::default();
    let (ground, alt) = (opaque(style.checker), opaque(style.checker_alt));
    let mut renderer = renderer();
    for scale in [1, 2] {
        let target = Offscreen::new([40 * scale, 40 * scale]);
        let drawn = frame(&mut renderer, &scene, &target, scale as f32);
        for (x, y, expected) in [
            (5, 5, ground),
            (15, 5, alt),
            (5, 15, alt),
            (15, 15, ground),
            (25, 25, ground),
            (35, 25, alt),
            (9, 9, ground),
            (10, 9, alt),
        ] {
            assert_eq!(
                drawn.at(x * scale, y * scale),
                expected,
                "({x}, {y}) logical at scale {scale}"
            );
        }
    }
}

#[test]
fn each_primitive_lands_where_and_as_it_is_specified_at_scale_1_and_2() {
    let mut bench = Bench::new();
    let (_, scene) = bench.open("tests/models/quad_over_bg.clm");
    bare(&scene, Background::Plain);
    let mut renderer = renderer();
    let canvas3 = rgb(OverlayStyle::default().canvas);
    for scale in [1u32, 2] {
        let s = scale as f32;
        let at = |x: f32, y: f32| ((x * s) as u32, (y * s) as u32);
        let target = Offscreen::new([160 * scale, 120 * scale]);
        let primitives = vec![
            Primitive::Rect {
                min: Vec2::new(10.0, 10.0),
                max: Vec2::new(30.0, 20.0),
                fill: Some(RED),
                stroke: None,
            },
            // A 2-pixel border on whole pixels, from 39 to 61 by 29 to 51.
            Primitive::Rect {
                min: Vec2::new(40.0, 30.0),
                max: Vec2::new(60.0, 50.0),
                fill: None,
                stroke: Some(Stroke {
                    width: 2.0,
                    color: GREEN,
                }),
            },
            Primitive::Circle {
                center: Vec2::new(100.0, 30.0),
                radius: 12.0,
                fill: Some(BLUE),
                stroke: Some(Stroke {
                    width: 2.0,
                    color: RED,
                }),
            },
            Primitive::Triangle {
                points: [
                    Vec2::new(10.0, 60.0),
                    Vec2::new(50.0, 60.0),
                    Vec2::new(10.0, 100.0),
                ],
                color: GREEN,
            },
            // On a pixel row's centre at scale 1: rows 79 and 81 take a
            // quarter each.
            Primitive::Line {
                from: Vec2::new(70.0, 80.5),
                to: Vec2::new(150.0, 80.5),
                width: 1.5,
                color: BLUE,
            },
            Primitive::Line {
                from: Vec2::new(70.0, 100.5),
                to: Vec2::new(150.0, 100.5),
                width: 0.6,
                color: RED,
            },
        ];
        let drawn = frame_with(
            &mut renderer,
            &scene,
            &target,
            s,
            Duration::ZERO,
            shapes(primitives),
        );
        let px = |x: f32, y: f32| {
            let (x, y) = at(x, y);
            drawn.at(x, y)
        };
        let what = |thing: &str| format!("{thing} at scale {scale}");

        assert_eq!(px(20.0, 15.0), opaque(RED), "{}", what("rect fill"));
        assert_eq!(
            px(10.0, 10.0),
            opaque(RED),
            "{}",
            what("rect's first pixel")
        );
        assert_eq!(px(9.5, 15.0), canvas(), "{}", what("left of the rect"));
        assert_eq!(px(29.5, 19.5), opaque(RED), "{}", what("rect's last pixel"));
        assert_eq!(px(30.0, 15.0), canvas(), "{}", what("right of the rect"));

        assert_eq!(
            px(39.0, 40.0),
            opaque(GREEN),
            "{}",
            what("stroke, outer half")
        );
        assert_eq!(
            px(40.0, 40.0),
            opaque(GREEN),
            "{}",
            what("stroke, inner half")
        );
        assert_eq!(px(41.0, 40.0), canvas(), "{}", what("inside the border"));
        assert_eq!(px(38.5, 40.0), canvas(), "{}", what("outside the border"));

        assert_eq!(px(100.0, 30.0), opaque(BLUE), "{}", what("circle fill"));
        assert_eq!(
            px(100.0, 20.0),
            opaque(BLUE),
            "{}",
            what("inside the circle")
        );
        assert_eq!(px(100.0, 18.0), opaque(RED), "{}", what("circle stroke"));
        assert_eq!(px(100.0, 15.0), canvas(), "{}", what("past the circle"));
        assert_eq!(
            px(93.0, 23.0),
            opaque(BLUE),
            "{}",
            what("circle's inner diagonal")
        );

        assert_eq!(
            px(15.0, 65.0),
            opaque(GREEN),
            "{}",
            what("inside the triangle")
        );
        assert_eq!(px(45.0, 95.0), canvas(), "{}", what("past the hypotenuse"));
        let edge = px(29.5, 80.0);
        assert!(
            edge != opaque(GREEN) && edge != canvas(),
            "{}: {edge:?}",
            what("the hypotenuse is antialiased")
        );

        let (x, y) = at(100.0, 80.5);
        assert_eq!(drawn.at(x, y), opaque(BLUE), "{}", what("line centre"));
        if scale == 1 {
            for row in [y - 1, y + 1] {
                assert_near(
                    drawn.at(x, row),
                    blend(canvas3, rgb(BLUE), 0.25),
                    1,
                    "line edge at scale 1",
                );
            }
            assert_eq!(drawn.at(x, y - 2), canvas(), "past the line at scale 1");
            assert_near(
                px(100.0, 100.5),
                blend(canvas3, rgb(RED), 0.6),
                1,
                "a 0.6-pixel line at scale 1",
            );
        } else {
            // 3 pixels wide about y = 161: rows 160 and 161 whole, 159 and
            // 162 half.
            assert_eq!(drawn.at(x, 160), opaque(BLUE), "line at scale 2");
            assert_near(
                drawn.at(x, 159),
                blend(canvas3, rgb(BLUE), 0.5),
                1,
                "line edge at scale 2",
            );
            assert_near(
                drawn.at(x, 162),
                blend(canvas3, rgb(BLUE), 0.5),
                1,
                "line edge at scale 2",
            );
            // 1.2 pixels wide about y = 201: rows 200 and 201 take 0.6.
            for row in [200, 201] {
                assert_near(
                    drawn.at(x, row),
                    blend(canvas3, rgb(RED), 0.6),
                    1,
                    "thin line at scale 2",
                );
            }
            assert_eq!(drawn.at(x, 199), canvas(), "past the thin line at scale 2");
        }
    }
}

#[test]
fn primitives_draw_in_the_order_given_with_translucency_over_what_came_before() {
    let mut bench = Bench::new();
    let (_, scene) = bench.open("tests/models/mip_checker.clm");
    bare(&scene, Background::Plain);
    let texture = TexId::new("tex-0").unwrap();
    let image = |opacity| Primitive::Image {
        texture: texture.clone(),
        corners: [
            Vec2::new(0.0, 0.0),
            Vec2::new(40.0, 0.0),
            Vec2::new(40.0, 40.0),
            Vec2::new(0.0, 40.0),
        ],
        opacity,
    };
    let square = |x: f32, color| Primitive::Rect {
        min: Vec2::new(x, 10.0),
        max: Vec2::new(x + 20.0, 30.0),
        fill: Some(color),
        stroke: None,
    };
    let half_green = Color { a: 128, ..GREEN };
    let target = Offscreen::new([80, 40]);
    let drawn = frame_with(
        &mut renderer(),
        &scene,
        &target,
        1.0,
        Duration::ZERO,
        shapes(vec![
            square(0.0, RED),
            image(1.0),
            square(10.0, BLUE),
            square(50.0, RED),
            square(55.0, half_green),
        ]),
    );
    assert_ne!(
        drawn.at(5, 20),
        opaque(RED),
        "the image covers the first red"
    );
    assert_eq!(drawn.at(15, 20), opaque(BLUE), "blue over the image");
    assert_eq!(drawn.at(52, 20), opaque(RED));
    assert_near(
        drawn.at(60, 20),
        blend(rgb(RED), rgb(GREEN), 128.0 / 255.0),
        1,
        "half green over red, in encoded values",
    );
}

#[test]
fn an_image_draws_its_texture_straight_under_its_opacity() {
    let mut bench = Bench::new();
    let (_, scene) = bench.open("tests/models/mip_checker.clm");
    bare(&scene, Background::Plain);
    let texture = TexId::new("tex-0").unwrap();
    let straight = scene.lock().view().texture_image(&texture, 0).unwrap();
    let (width, height) = (straight.width, straight.height);
    // One texel per pixel, so each pixel samples one texel exactly.
    let target = Offscreen::new([width, height]);
    let mut renderer = renderer();
    let corners = [
        Vec2::new(0.0, 0.0),
        Vec2::new(width as f32, 0.0),
        Vec2::new(width as f32, height as f32),
        Vec2::new(0.0, height as f32),
    ];
    let drawn = frame_with(
        &mut renderer,
        &scene,
        &target,
        1.0,
        Duration::ZERO,
        shapes(vec![Primitive::Image {
            texture: texture.clone(),
            corners,
            opacity: 0.5,
        }]),
    );
    let canvas3 = rgb(OverlayStyle::default().canvas);
    let mut opaque_texels = 0;
    for y in (0..height).step_by(7) {
        for x in (0..width).step_by(7) {
            let i = ((y * width + x) * 4) as usize;
            let texel = &straight.rgba[i..i + 4];
            if texel[3] < 255 {
                continue;
            }
            opaque_texels += 1;
            assert_near(
                drawn.at(x, y),
                blend(canvas3, [texel[0], texel[1], texel[2]], 0.5),
                2,
                &format!("texel ({x}, {y})"),
            );
        }
    }
    assert!(
        opaque_texels > 100,
        "only {opaque_texels} opaque texels sampled"
    );
    assert_eq!(renderer.stats().image_uploads, 1);

    // The same texture next frame is not uploaded again.
    frame_with(
        &mut renderer,
        &scene,
        &target,
        1.0,
        Duration::ZERO,
        shapes(vec![Primitive::Image {
            texture,
            corners,
            opacity: 1.0,
        }]),
    );
    assert_eq!(renderer.stats().image_uploads, 1);
}

#[test]
fn twenty_thousand_primitives_draw_in_a_few_draw_calls() {
    let mut bench = Bench::new();
    let (_, scene) = bench.open("tests/models/quad_over_bg.clm");
    bare(&scene, Background::Checker);
    // A mesh being edited: per face a triangle and three edges, per vertex
    // a circle.
    let mut primitives = Vec::new();
    let point = |i: u32, j: u32| Vec2::new(4.0 + i as f32 * 6.0, 4.0 + j as f32 * 6.0);
    'grid: for j in 0..80 {
        for i in 0..80 {
            let (a, b, c) = (point(i, j), point(i + 1, j), point(i, j + 1));
            primitives.push(Primitive::Triangle {
                points: [a, b, c],
                color: Color { a: 40, ..BLUE },
            });
            for (from, to) in [(a, b), (b, c), (c, a)] {
                primitives.push(Primitive::Line {
                    from,
                    to,
                    width: 0.85,
                    color: Color::hex(0x419fe8),
                });
            }
            primitives.push(Primitive::Circle {
                center: a,
                radius: 2.5,
                fill: Some(Color::hex(0x171d22)),
                stroke: Some(Stroke {
                    width: 1.25,
                    color: Color::hex(0x68b7f7),
                }),
            });
            if primitives.len() >= 20_000 {
                break 'grid;
            }
        }
    }
    let target = Offscreen::new([1000, 1000]);
    let mut renderer = renderer();
    // Once to build the pipelines and buffers.
    frame_with(
        &mut renderer,
        &scene,
        &target,
        2.0,
        Duration::ZERO,
        shapes(primitives.clone()),
    );
    let started = Instant::now();
    {
        let mut scene = scene.lock();
        renderer
            .prepare_with(&mut scene, Duration::ZERO, shapes(primitives))
            .unwrap();
    }
    let prepared = started.elapsed();
    renderer.draw(&target.target(2.0)).unwrap();
    let recorded = started.elapsed();
    gpu()
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let finished = started.elapsed();
    eprintln!(
        "20,000 primitives at 2000x2000: prepared in {prepared:?}, recorded and submitted by \
         {recorded:?}, finished on the GPU by {finished:?}"
    );
    let stats = renderer.stats();
    assert_eq!(stats.primitives, 20_000);
    assert_eq!(stats.primitive_draws, 1);
    let drawn = target.read();
    assert_ne!(
        drawn.at(4 * 2, 4 * 2),
        drawn.at(999, 999),
        "the mesh was drawn"
    );
}

#[test]
fn switching_scenes_keeps_each_models_textures() {
    let mut bench = Bench::new();
    let (_, a) = bench.open("assets/characters/lan.clm");
    let (_, b) = bench.open("tests/models/quad_over_bg.clm");
    let target = Offscreen::new([120, 160]);
    let mut renderer = renderer();

    frame(&mut renderer, &a, &target, 1.0);
    let first = frame(&mut renderer, &a, &target, 1.0);
    let after_a = renderer.stats().texture_uploads;
    frame(&mut renderer, &b, &target, 1.0);
    let other = frame(&mut renderer, &b, &target, 1.0);
    let after_b = renderer.stats().texture_uploads;
    let again = frame(&mut renderer, &a, &target, 1.0);

    assert_ne!(first, other);
    assert_eq!(first, again, "A draws the same after B");
    assert!(after_b > after_a);
    assert_eq!(
        renderer.stats().texture_uploads,
        after_b,
        "A's textures were kept"
    );
    assert_eq!(renderer.stats().scenes_kept, 2);

    // With room for one scene, going back re-uploads.
    renderer.set_kept_scenes(1);
    frame(&mut renderer, &b, &target, 1.0);
    let back = frame(&mut renderer, &b, &target, 1.0);
    assert_eq!(back, other);
    assert!(renderer.stats().texture_uploads > after_b);
}

#[test]
fn a_model_edit_between_frames_is_drawn_and_keeps_the_textures() {
    let mut bench = Bench::new();
    let (source, _) = bench.open("assets/characters/lan.clm");
    let session = bench.workbench.edit_copy(source).unwrap();
    let scene = bench.workbench.replica(session).unwrap().scene().clone();
    let target = Offscreen::new([120, 160]);
    let mut renderer = renderer();
    frame(&mut renderer, &scene, &target, 1.0);
    let before = frame(&mut renderer, &scene, &target, 1.0);
    let uploads = renderer.stats().texture_uploads;

    bench
        .workbench
        .send(Command::NodeSet {
            session,
            node: NodeId::new("face").unwrap(),
            patch: NodePatch {
                enabled: Some(false),
                ..NodePatch::default()
            },
        })
        .unwrap();
    let after = frame(&mut renderer, &scene, &target, 1.0);
    assert_ne!(before, after, "the hidden face is drawn hidden");
    assert_eq!(renderer.stats().texture_uploads, uploads);
}

#[test]
fn a_playing_clip_keeps_the_scene_moving_and_a_still_one_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clip.clm");
    let mut model = catchlight_core::load_model(
        &std::fs::read(common::fixture("tests/models/quad_over_bg.clm")).unwrap(),
        catchlight_core::ModelFormat::Clm,
    )
    .unwrap();
    *model
        .extension_or_default::<catchlight_extension_animations::Animations>()
        .unwrap() = catchlight_extension_animations::Animations::from_clips([
        catchlight_extension_animations::Clip {
            name: "wave".to_owned(),
            timestep: 0.1,
            length: 11,
            lead_in: None,
            lead_out: None,
            lanes: Vec::new(),
        },
    ]);
    std::fs::write(&path, model.to_clm_bytes().unwrap()).unwrap();

    let mut bench = Bench::new();
    bench.workbench.open_file(&path).unwrap();
    while !bench.workbench.jobs().is_empty() || bench.workbench.active().is_none() {
        bench.workbench.pump();
        std::thread::sleep(Duration::from_millis(5));
    }
    let session = bench.workbench.active().unwrap();
    let scene = bench.workbench.replica(session).unwrap().scene().clone();
    let target = Offscreen::new([16, 16]);
    let mut renderer = renderer();
    let at = |ms: u64, renderer: &mut FrameRenderer| {
        frame_with(
            renderer,
            &scene,
            &target,
            1.0,
            Duration::from_millis(ms),
            |_, _| {},
        );
        scene.lock().moving()
    };

    assert!(
        at(0, &mut renderer),
        "the model's first frame is still to come"
    );
    assert!(!at(16, &mut renderer), "nothing plays");
    assert!(bench.workbench.replica_mut(session).unwrap().play("wave"));
    assert!(at(32, &mut renderer), "the clip plays");
    assert!(at(48, &mut renderer), "the clip plays on");
    bench.workbench.replica_mut(session).unwrap().stop();
    assert!(!at(64, &mut renderer), "stopped");
}

#[test]
fn a_zero_sized_frame_draws_nothing() {
    let mut bench = Bench::new();
    let (_, scene) = bench.open("tests/models/quad_over_bg.clm");
    let mut target = Offscreen::new([8, 8]);
    let mut renderer = renderer();
    {
        let mut scene = scene.lock();
        renderer.prepare(&mut scene, Duration::ZERO).unwrap();
    }
    for size in [[0, 0], [0, 8], [8, 0]] {
        target.size = size;
        assert!(renderer.draw(&target.target(1.0)).unwrap().is_none());
    }
    assert!(
        target
            .read()
            .rgba
            .chunks(4)
            .all(|p| p == [255, 0, 255, 255]),
        "the target is untouched"
    );
}

#[test]
fn a_frame_smaller_than_its_view_leaves_the_rest_alone() {
    let mut bench = Bench::new();
    let (_, scene) = bench.open("tests/models/quad_over_bg.clm");
    bare(&scene, Background::Plain);
    let mut target = Offscreen::new([20, 20]);
    target.size = [10, 6];
    let drawn = frame(&mut renderer(), &scene, &target, 1.0);
    assert_eq!(drawn.at(9, 5), canvas());
    assert_eq!(drawn.at(10, 5), [255, 0, 255, 255]);
    assert_eq!(drawn.at(9, 6), [255, 0, 255, 255]);
}

/// One frame of `scene` placed at `origin` in `target`, `size` big and cut
/// to `clip`.
#[expect(clippy::unwrap_used, reason = "a test aborts on a failed frame")]
fn placed(
    renderer: &mut FrameRenderer,
    scene: &SceneHandle,
    target: &Offscreen,
    size: [u32; 2],
    origin: [u32; 2],
    clip: Option<[u32; 4]>,
) {
    {
        let mut scene = scene.lock();
        renderer.prepare(&mut scene, Duration::ZERO).unwrap();
    }
    let mut at = target.target(1.0);
    at.size = size;
    at.origin = origin;
    at.clip = clip;
    renderer.draw(&at).unwrap();
}

/// A model framed whole, told its viewport is `size`.
fn framed(bench: &mut Bench, name: &str, size: [u32; 2]) -> SceneHandle {
    let (_, scene) = bench.open(name);
    scene.lock().set_viewport(size);
    scene
}

#[test]
fn a_frame_placed_in_its_view_draws_there_as_it_would_alone() {
    let mut bench = Bench::new();
    let scene = framed(&mut bench, "tests/models/quad_over_bg.clm", [40, 30]);
    scene.lock().set_background(Background::Checker);
    let mut renderer = renderer();
    let alone = Offscreen::new([40, 30]);
    placed(&mut renderer, &scene, &alone, [40, 30], [0, 0], None);
    placed(&mut renderer, &scene, &alone, [40, 30], [0, 0], None);
    let alone = alone.read();

    let target = Offscreen::new([64, 48]);
    placed(&mut renderer, &scene, &target, [40, 30], [13, 7], None);
    let drawn = target.read();
    for y in 0..30 {
        for x in 0..40 {
            assert_eq!(drawn.at(x + 13, y + 7), alone.at(x, y), "at ({x}, {y})");
        }
    }
    assert_eq!(drawn.at(12, 7), [255, 0, 255, 255], "left of the frame");
    assert_eq!(drawn.at(53, 36), [255, 0, 255, 255], "past its corner");
}

#[test]
fn two_scenes_share_one_view_each_in_its_part() {
    let mut bench = Bench::new();
    let a = framed(&mut bench, "tests/models/quad_over_bg.clm", [40, 30]);
    let b = framed(&mut bench, "assets/characters/lan.clm", [40, 30]);
    let mut renderer = renderer();
    let alone = |renderer: &mut FrameRenderer, scene: &SceneHandle| {
        let target = Offscreen::new([40, 30]);
        placed(renderer, scene, &target, [40, 30], [0, 0], None);
        placed(renderer, scene, &target, [40, 30], [0, 0], None);
        target.read()
    };
    let (a_alone, b_alone) = (alone(&mut renderer, &a), alone(&mut renderer, &b));
    assert_ne!(a_alone, b_alone);

    // A wipe: both frames whole, A left of x = 15 and B right of it.
    let target = Offscreen::new([40, 30]);
    placed(
        &mut renderer,
        &a,
        &target,
        [40, 30],
        [0, 0],
        Some([0, 0, 15, 30]),
    );
    placed(
        &mut renderer,
        &b,
        &target,
        [40, 30],
        [0, 0],
        Some([15, 0, 25, 30]),
    );
    let wiped = target.read();
    for y in 0..30 {
        for x in 0..40 {
            let expected = if x < 15 {
                a_alone.at(x, y)
            } else {
                b_alone.at(x, y)
            };
            assert_eq!(wiped.at(x, y), expected, "at ({x}, {y})");
        }
    }

    // An empty clip draws nothing.
    let untouched = Offscreen::new([40, 30]);
    placed(
        &mut renderer,
        &a,
        &untouched,
        [40, 30],
        [0, 0],
        Some([0, 0, 0, 30]),
    );
    assert!(
        untouched
            .read()
            .rgba
            .chunks(4)
            .all(|p| p == [255, 0, 255, 255])
    );
}

const PICTURE: Look = Look {
    backdrop: Backdrop::Canvas,
    content: Content::Model,
    camera: None,
};

/// A picture of `scene` as `look` has it.
#[expect(clippy::unwrap_used, reason = "a test aborts on a failed frame")]
fn picture(
    renderer: &mut FrameRenderer,
    scene: &SceneHandle,
    look: &Look,
    target: &Offscreen,
) -> Pixels {
    renderer.prepare_picture(&scene.lock(), look).unwrap();
    renderer.draw(&target.target(1.0)).unwrap();
    target.read()
}

/// The model's live frame on a plain background, from a renderer of its
/// own, once its GPU copy is built.
fn plain_model(scene: &SceneHandle, target: &Offscreen) -> Pixels {
    let held = {
        let mut scene = scene.lock();
        let held = (scene.background(), scene.content());
        scene.set_background(Background::Plain);
        scene.set_content(Content::Model);
        held
    };
    let mut renderer = renderer();
    frame(&mut renderer, scene, target, 1.0);
    let drawn = frame(&mut renderer, scene, target, 1.0);
    let mut scene = scene.lock();
    scene.set_background(held.0);
    scene.set_content(held.1);
    drawn
}

#[test]
fn a_picture_leaves_out_the_dot_grid() {
    let mut bench = Bench::new();
    let (_, scene) = bench.open("assets/characters/lan.clm");
    scene.lock().set_background(Background::Dots);
    let target = Offscreen::new([120, 160]);
    let mut renderer = renderer();
    frame(&mut renderer, &scene, &target, 1.0);
    let live = frame(&mut renderer, &scene, &target, 1.0);
    assert_ne!(live.at(11, 11), canvas(), "the live frame has its dots");

    let exported = picture(&mut renderer, &scene, &PICTURE, &target);
    assert_eq!(exported, plain_model(&scene, &target));
    assert_eq!(exported.at(11, 11), canvas());
}

#[test]
fn a_picture_of_a_scene_in_mesh_mode_shows_the_posed_model() {
    let mut bench = Bench::new();
    let (_, scene) = bench.open("assets/characters/lan.clm");
    let target = Offscreen::new([120, 160]);
    let expected = plain_model(&scene, &target);
    {
        let mut scene = scene.lock();
        scene.set_content(Content::Nothing);
        scene.set_background(Background::Checker);
    }
    // A renderer that has never drawn the model: the picture builds its GPU
    // copy and draws it in the same frame.
    let mut renderer = renderer();
    assert_eq!(picture(&mut renderer, &scene, &PICTURE, &target), expected);
    let checker = opaque(OverlayStyle::default().checker);
    let live = frame(&mut renderer, &scene, &target, 1.0);
    assert_eq!(
        live.at(5, 5),
        checker,
        "the live frame is still the checker"
    );
}

#[test]
fn a_picture_leaves_the_live_frame_as_it_was() {
    let mut bench = Bench::new();
    let (_, scene) = bench.open("assets/characters/lan.clm");
    scene.lock().set_background(Background::Dots);
    let target = Offscreen::new([120, 160]);
    let mut renderer = renderer();
    frame(&mut renderer, &scene, &target, 1.0);
    let before = frame(&mut renderer, &scene, &target, 1.0);
    let moving = scene.lock().moving();

    let elsewhere = Look {
        camera: Some(Camera {
            center: [0.0, 500.0],
            height: 300.0,
        }),
        ..PICTURE
    };
    let exported = picture(&mut renderer, &scene, &elsewhere, &target);
    assert_ne!(exported, before, "the picture's own camera");
    {
        let scene = scene.lock();
        assert_eq!(scene.background(), Background::Dots);
        assert_eq!(scene.content(), Content::Model);
        assert_eq!(scene.moving(), moving);
    }
    assert_eq!(frame(&mut renderer, &scene, &target, 1.0), before);
}

#[test]
fn a_cast_preview_draws_over_clear_or_white_and_keeps_the_edit_camera() {
    use catchlight_editor_workbench::panels::scene::Action;
    let mut bench = Bench::new();
    let (session, scene) = bench.open("assets/characters/lan.clm");
    let size = [272, 264];
    let target = Offscreen::new(size);
    let mut renderer = renderer();
    bench
        .workbench
        .replica_mut(session)
        .unwrap()
        .set_viewport(size);
    let before = scene.lock().camera();
    let controls = bench.workbench.scene_controls(session).unwrap().unwrap();
    let mut preview = |action| {
        bench
            .workbench
            .preview_scene(session, &controls.panel, &action)
            .unwrap();
    };
    preview(Action::Play(None));
    let clear = frame(&mut renderer, &scene, &target, 1.);
    let style = OverlayStyle::default();
    assert_eq!(clear.at(1, 1), opaque(style.checker));
    assert_ne!(clear.at(136, 132), opaque(style.checker));
    preview(Action::Background);
    let white = frame(&mut renderer, &scene, &target, 1.);
    assert_eq!(white.at(1, 1), [255; 4]);
    assert_ne!(white.at(136, 132), [255; 4]);
    preview(Action::Dolly(-0.2));
    let wider = frame(&mut renderer, &scene, &target, 1.);
    assert_ne!(wider.rgba, white.rgba);
    preview(Action::Dolly(0.2));
    preview(Action::Focus(1.));
    preview(Action::Blur(0.005));
    preview(Action::Observe(0.05));
    let moved = frame(&mut renderer, &scene, &target, 1.);
    assert_ne!(moved.rgba, white.rgba);
    preview(Action::Stop);
    assert!(scene.lock().preview().is_none());
    assert_eq!(scene.lock().camera(), before);
}
