//! Frames of the Lan model written as PNGs for a person to look at, with the
//! time phase one takes.

mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use catchlight_core::formats::clm::ClmIndices;
use catchlight_core::{ModelNodeKind, NodeId, Vec2};
use catchlight_editor_workbench::{Background, Color, Content, Primitive, Scene, Stroke};

use common::{Bench, Offscreen, frame_with, renderer};

/// In logical pixels.
const VIEWPORT: Vec2 = Vec2::new(400.0, 600.0);

/// The web editor's `--cl-accent-strong`, which its selection overlay uses.
const ACCENT_STRONG: Color = Color::hex(0x68b7f7);

/// The web mesh editor's triangle edges.
const MESH_EDGE: Color = Color::hex(0x419fe8);

fn to_screen(scene: &Scene, world: Vec2) -> Vec2 {
    let camera = scene.camera();
    let per_unit = VIEWPORT.y / camera.height;
    let center = Vec2::from_array(camera.center);
    Vec2::new(
        (world.x - center.x) * per_unit + VIEWPORT.x / 2.0,
        VIEWPORT.y / 2.0 - (world.y - center.y) * per_unit,
    )
}

/// A selection box around `node` with four corner handles and a rotation
/// handle on a stem, styled as the web editor's.
fn selection(scene: &Scene, node: &NodeId, out: &mut Vec<Primitive>) {
    let style = scene.style();
    let Some(vertices) = scene.view().node_vertices(node) else {
        return;
    };
    let (min, max) = vertices.iter().fold(
        (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN)),
        |(min, max), &world| {
            let at = to_screen(scene, world);
            (min.min(at), max.max(at))
        },
    );
    out.push(Primitive::Rect {
        min,
        max,
        fill: None,
        stroke: Some(Stroke {
            width: 1.0,
            color: ACCENT_STRONG,
        }),
    });
    let handle = Stroke {
        width: 1.25,
        color: ACCENT_STRONG,
    };
    for corner in [min, Vec2::new(max.x, min.y), max, Vec2::new(min.x, max.y)] {
        out.push(Primitive::Rect {
            min: corner - 4.0,
            max: corner + 4.0,
            fill: Some(style.canvas),
            stroke: Some(handle),
        });
    }
    let top = Vec2::new((min.x + max.x) / 2.0, min.y);
    let knob = top - Vec2::new(0.0, 24.0);
    out.push(Primitive::Line {
        from: top,
        to: knob,
        width: 0.7,
        color: ACCENT_STRONG,
    });
    out.push(Primitive::Circle {
        center: knob,
        radius: 5.0,
        fill: Some(style.canvas),
        stroke: Some(handle),
    });
}

/// Mesh mode's view of `node`: its artwork fitted to the viewport, its
/// triangles, edges and vertices.
fn mesh(scene: &Scene, node: &NodeId, out: &mut Vec<Primitive>) {
    let style = scene.style();
    let model = scene.view().model();
    let Some(ModelNodeKind::Part(part)) = model.node(node).map(|node| &node.kind) else {
        return;
    };
    let Some(texture) = part.albedo() else {
        return;
    };
    let Some(image) = scene.view().texture_thumbnail(texture) else {
        return;
    };
    let aspect = image.width as f32 / image.height as f32;
    let room = VIEWPORT * 0.8;
    let size = if room.x / room.y > aspect {
        Vec2::new(room.y * aspect, room.y)
    } else {
        Vec2::new(room.x, room.x / aspect)
    };
    let origin = (VIEWPORT - size) / 2.0;
    out.push(Primitive::Image {
        texture: texture.clone(),
        corners: [
            origin,
            origin + Vec2::new(size.x, 0.0),
            origin + size,
            origin + Vec2::new(0.0, size.y),
        ],
        opacity: 1.0,
    });
    let mesh = part.mesh();
    let points: Vec<Vec2> = mesh
        .uvs
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[u, v]| origin + Vec2::new(u, v) * size)
        .collect();
    let indices: Vec<usize> = match &mesh.indices {
        ClmIndices::U16(indices) => indices.iter().map(|&i| usize::from(i)).collect(),
        ClmIndices::U32(indices) => indices.iter().map(|&i| i as usize).collect(),
    };
    let face = Color {
        a: 0x22,
        ..style.accent
    };
    for triangle in indices.as_chunks::<3>().0 {
        let [a, b, c] = triangle.map(|i| points[i]);
        out.push(Primitive::Triangle {
            points: [a, b, c],
            color: face,
        });
        for (from, to) in [(a, b), (b, c), (c, a)] {
            out.push(Primitive::Line {
                from,
                to,
                width: 0.85,
                color: MESH_EDGE,
            });
        }
    }
    for &center in &points {
        out.push(Primitive::Circle {
            center,
            radius: 3.0,
            fill: Some(style.canvas),
            stroke: Some(Stroke {
                width: 1.25,
                color: style.accent,
            }),
        });
    }
}

#[test]
#[ignore = "writes PNGs for review into the directory CATCHLIGHT_FRAME_CAPTURES names"]
fn lan_captures() {
    let dir = PathBuf::from(
        std::env::var_os("CATCHLIGHT_FRAME_CAPTURES").expect("CATCHLIGHT_FRAME_CAPTURES is set"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let mut bench = Bench::new();
    let (_, scene) = bench.open("assets/characters/lan.clm");
    let face = NodeId::new("face").unwrap();
    let mut renderer = renderer();

    let started = Instant::now();
    {
        let mut scene = scene.lock();
        renderer.prepare(&mut scene, Duration::ZERO).unwrap();
    }
    let cold = started.elapsed();
    let probe = Offscreen::new([8, 8]);
    let started = Instant::now();
    renderer.draw(&probe.target(1.0)).unwrap();
    let built = started.elapsed();
    let started = Instant::now();
    {
        let mut scene = scene.lock();
        renderer
            .prepare(&mut scene, Duration::from_millis(16))
            .unwrap();
    }
    let warm = started.elapsed();
    eprintln!(
        "phase one for lan: {cold:?} on its first frame (the model copied), {warm:?} after; \
         phase two built the GPU copy unlocked in {built:?}"
    );

    for scale in [1u32, 2] {
        let size = [VIEWPORT.x as u32 * scale, VIEWPORT.y as u32 * scale];
        let target = Offscreen::new(size);
        let s = scale as f32;
        scene.lock().set_background(Background::Dots);
        frame_with(&mut renderer, &scene, &target, s, Duration::ZERO, |_, _| {})
            .save(&dir.join(format!("lan-dots@{scale}x.png")));
        frame_with(
            &mut renderer,
            &scene,
            &target,
            s,
            Duration::ZERO,
            |scene, out| {
                selection(scene, &face, out);
            },
        )
        .save(&dir.join(format!("lan-selection@{scale}x.png")));
        {
            let mut scene = scene.lock();
            scene.set_background(Background::Checker);
            scene.set_content(Content::Nothing);
        }
        frame_with(
            &mut renderer,
            &scene,
            &target,
            s,
            Duration::ZERO,
            |scene, out| {
                mesh(scene, &face, out);
            },
        )
        .save(&dir.join(format!("lan-mesh@{scale}x.png")));
        scene.lock().set_content(Content::Model);
    }
}
