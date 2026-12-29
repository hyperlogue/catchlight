#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! Resource-lifecycle invariants of `WgpuRenderer`, asserted on calls and
//! buffer state: each breaks only once a frame grows, so no pixel baseline
//! catches it.

use crate::common;

use crate::common::Scene;
use catchlight_core::{Mesh, Model};
use catchlight_wgpu::{
    FrameStats, FrameTargets, PipelineOptions, Pipelines, RenderList, RenderStats, RenderTarget,
    RendererError, Submission, WgpuRenderer, create_orthographic_camera,
};
use std::path::PathBuf;
use std::sync::Arc;

const W: u32 = 256;
const H: u32 = 256;

/// Matches the visual-test baselines' zoom, scaled to this viewport.
const CAMERA_HEIGHT: f32 = 512.0;

struct Stage {
    device: wgpu::Device,
    queue: wgpu::Queue,
    shared: Arc<Pipelines>,
    target: wgpu::Texture,
    view: wgpu::TextureView,
    /// Counted by hand: the renderer's submits plus the test's own.
    submits: u32,
}

impl Stage {
    fn new() -> Self {
        let (device, queue) = common::shared_context();
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lifecycle-target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let shared = Arc::new(Pipelines::new(&device, format, PipelineOptions::default()));
        Self {
            device,
            queue,
            shared,
            target,
            view,
            submits: 0,
        }
    }

    fn target(&self) -> RenderTarget<'_> {
        RenderTarget::copyable(&self.view)
    }

    fn renderer(&self) -> WgpuRenderer {
        WgpuRenderer::from_pipelines(self.device.clone(), self.queue.clone(), self.shared.clone())
    }

    fn admit(&self, renderer: &mut WgpuRenderer, model: Model) -> Scene {
        let scene = Scene::new(renderer, model);
        renderer.update_camera(create_orthographic_camera(
            CAMERA_HEIGHT,
            W as f32 / H as f32,
        ));
        scene
    }

    /// No submit: the caller owns the frame boundary.
    fn record(
        &mut self,
        renderer: &mut WgpuRenderer,
        submission: &mut Submission,
        encoder: &mut wgpu::CommandEncoder,
        render_list: &RenderList,
        composites: &mut FrameTargets,
        clear: Option<wgpu::Color>,
    ) -> (RenderStats, FrameStats) {
        let stats = self
            .try_record(
                renderer,
                submission,
                encoder,
                render_list,
                composites,
                clear,
            )
            .expect("render_into");
        (stats, renderer.frame_stats())
    }

    fn try_record(
        &mut self,
        renderer: &mut WgpuRenderer,
        submission: &mut Submission,
        encoder: &mut wgpu::CommandEncoder,
        render_list: &RenderList,
        composites: &mut FrameTargets,
        clear: Option<wgpu::Color>,
    ) -> Result<RenderStats, RendererError> {
        renderer.render_into(
            submission,
            &[render_list],
            encoder,
            self.target(),
            composites,
            clear,
        )
    }

    fn frame(
        &mut self,
        renderer: &mut WgpuRenderer,
        scene: &mut Scene,
        composites: &mut FrameTargets,
    ) -> (RenderStats, FrameStats) {
        let render_list = scene.frame(renderer, 0.0);
        let done = renderer
            .frame()
            .render(&[&render_list], self.target(), composites, Some(CLEAR));
        let stats = done.stats();
        done.submit();
        self.submits += 1;
        (stats, renderer.frame_stats())
    }

    fn readback(&self) -> Vec<u8> {
        pollster::block_on(catchlight_wgpu::read_texture_to_rgba(
            &self.device,
            &self.queue,
            &self.target,
        ))
        .expect("readback")
    }
}

const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

fn grid_model(n: usize) -> Model {
    let mut build = common::Build::new();
    let tex = build.texture(common::solid_texture(4, 4, [220, 90, 40, 255]));
    let root = build.root();
    let cols = (n as f32).sqrt().ceil().max(1.0) as usize;
    let mesh = common::mesh_to_clm(&Mesh::quad(6.0, 6.0));
    for i in 0..n {
        let col = (i % cols) as f32;
        let row = (i / cols) as f32;
        let span = cols as f32;
        let id = build.part(
            &root,
            &format!("part-{i}"),
            i as f32,
            mesh.clone(),
            &tex,
            |_| {},
        );
        build
            .model
            .update_node(&id, |node| {
                node.transform.translation =
                    [(col - span / 2.0) * 8.0, (row - span / 2.0) * 8.0, 0.0];
            })
            .expect("place the part");
    }
    build.model
}

fn model_path(stem: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/models")
        .join(format!("{stem}.clm"))
}

fn load_test_model(stem: &str) -> Model {
    let path = model_path(stem);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    Model::from_clm_bytes(&bytes).expect("load model")
}

#[test]
fn a_frame_uploads_once_regardless_of_part_count() {
    let mut stage = Stage::new();
    let mut pool = FrameTargets::new();

    let cases: Vec<(&str, Model)> = vec![
        ("3 parts", grid_model(3)),
        ("40 parts", grid_model(40)),
        ("composite_masks.clm", load_test_model("composite_masks")),
        (
            "blend_modes_composite.clm",
            load_test_model("blend_modes_composite"),
        ),
    ];

    for (label, model) in cases {
        let mut renderer = stage.renderer();
        let mut scene = stage.admit(&mut renderer, model);

        let (stats, fs) = stage.frame(&mut renderer, &mut scene, &mut pool);

        assert!(stats.drawn_parts > 0, "{label}: drew nothing");
        assert_eq!(
            fs.queue_submits, 0,
            "{label}: a frame's own submit is not counted, so anything here is a \
             second submit the frame did not need",
        );
        assert_eq!(
            fs.queue_writes, 1,
            "{label}: undeformed parts need only their table",
        );
        assert_eq!(fs.deform_buffer_writes, 0, "{label}");
    }

    let mut renderer = stage.renderer();
    let mut scene = stage.admit(&mut renderer, grid_model(40));
    let (stats, _) = stage.frame(&mut renderer, &mut scene, &mut pool);
    assert_eq!(stats.drawn_parts, 40);
    assert_eq!(stats.total_draw_calls, 1);
}

#[test]
fn a_steady_loop_replaces_no_buffer_and_draws_the_same() {
    for parts in [8, 600] {
        let mut stage = Stage::new();
        let mut pool = FrameTargets::new();
        let mut renderer = stage.renderer();
        let mut scene = stage.admit(&mut renderer, grid_model(parts));

        let (_, first) = stage.frame(&mut renderer, &mut scene, &mut pool);
        assert!(
            first.buffer_reallocs <= 1,
            "{parts} parts: the table grows once to fit the frame",
        );
        let drawn = stage.readback();
        for round in 2..=4 {
            let (stats, again) = stage.frame(&mut renderer, &mut scene, &mut pool);
            assert_eq!(stats.drawn_parts, parts as u32);
            assert_eq!(again.buffer_reallocs, 0, "{parts} parts, frame {round}");
            assert!(stage.readback() == drawn, "{parts} parts, frame {round}");
        }
    }
}

/// A shared pool must hold the deepest single model's slot count, not the sum.
#[test]
fn shared_composite_pool_costs_the_deepest_puppet_not_the_sum() {
    let stems = [
        "composite_masks",
        "nested_composite",
        "blend_modes_composite",
    ];
    let mut stage = Stage::new();

    let mut alone = Vec::new();
    for stem in &stems {
        let mut pool = FrameTargets::new();
        let mut renderer = stage.renderer();
        let mut scene = stage.admit(&mut renderer, load_test_model(stem));
        let (stats, _) = stage.frame(&mut renderer, &mut scene, &mut pool);
        let (peak, capacity) = (stats.composite_slots_used as usize, pool.composite_slots());
        println!("{stem}: composite pool peak={peak} capacity={capacity}");
        alone.push((*stem, peak, capacity));
    }

    let deepest = alone.iter().map(|(_, _, cap)| *cap).max().unwrap();
    let sum: usize = alone.iter().map(|(_, _, cap)| *cap).sum();
    assert!(
        deepest > 0,
        "these models must use composite slots for the test to mean anything: {alone:?}",
    );
    assert!(
        sum > deepest,
        "at least two models must need slots, else sharing is untested: {alone:?}",
    );

    let mut pool = FrameTargets::new();
    let mut scenes: Vec<(WgpuRenderer, Scene)> = stems
        .iter()
        .map(|stem| {
            let mut r = stage.renderer();
            let scene = stage.admit(&mut r, load_test_model(stem));
            (r, scene)
        })
        .collect();

    let lists: Vec<RenderList> = scenes
        .iter_mut()
        .map(|(r, scene)| scene.frame(r, 0.0))
        .collect();

    let mut encoder = stage
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("shared-pool-frame"),
        });
    for (i, ((renderer, _), list)) in scenes.iter_mut().zip(&lists).enumerate() {
        let clear = (i == 0).then_some(CLEAR);
        let mut submission = renderer.submission();
        let (_, fs) = stage.record(
            renderer,
            &mut submission,
            &mut encoder,
            list,
            &mut pool,
            clear,
        );
        assert_eq!(
            fs.queue_writes, 1,
            "puppet {i} owns its table and writes it once",
        );
    }
    stage.queue.submit(std::iter::once(encoder.finish()));
    stage.submits += 1;

    let shared_capacity = pool.composite_slots();
    println!(
        "shared pool over {} puppets: capacity={shared_capacity} (deepest alone={deepest}, \
         sum of alone={sum})",
        stems.len(),
    );
    assert_eq!(
        shared_capacity,
        deepest,
        "one pool across {} puppets must allocate the deepest puppet's slots \
         ({deepest}), not the sum ({sum}): {alone:?}",
        stems.len(),
    );
}

/// `write_buffer` lands before the whole submit, so a second view must not
/// overwrite what the first draws from.
#[test]
fn two_views_in_one_submission_keep_their_own_draw_data() {
    let mut stage = Stage::new();
    let mut pool = FrameTargets::new();
    let mut renderer = stage.renderer();
    let mut scene = stage.admit(&mut renderer, grid_model(6));
    let list = scene.frame(&mut renderer, 0.0);

    let whole = create_orthographic_camera(64.0, W as f32 / H as f32);
    // Frames only the grid's last column.
    let partial = catchlight_wgpu::create_orthographic_camera_at(
        64.0,
        W as f32 / H as f32,
        catchlight_core::Vec2::new(34.0, 0.0),
    );
    let other = stage.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("second-view-target"),
        size: stage.target.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: stage.target.format(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let other_view = other.create_view(&wgpu::TextureViewDescriptor::default());

    let mut render = |stage: &mut Stage, second_view: bool| {
        let mut encoder = stage
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        let mut submission = renderer.submission();
        renderer.update_camera(whole);
        let first = stage.record(
            &mut renderer,
            &mut submission,
            &mut encoder,
            &list,
            &mut pool,
            Some(CLEAR),
        );
        assert_eq!(first.0.drawn_parts, 6);
        if second_view {
            renderer.update_camera(partial);
            let second = renderer
                .render_into(
                    &mut submission,
                    &[&list],
                    &mut encoder,
                    RenderTarget::copyable(&other_view),
                    &mut pool,
                    Some(CLEAR),
                )
                .expect("render the second view");
            assert_eq!(second.drawn_parts, 2, "the second view culls four parts");
        }
        stage.queue.submit(std::iter::once(encoder.finish()));
        stage.readback()
    };

    let alone = render(&mut stage, false);
    let shared = render(&mut stage, true);
    assert!(
        alone == shared,
        "a second view in the submit changed what the first view drew",
    );
}

/// Growing the table for a later view strands no pass recorded before it.
#[test]
fn views_that_outgrow_the_table_leave_the_earlier_ones_intact() {
    const VIEWS: usize = 9;
    let mut stage = Stage::new();
    let mut pool = FrameTargets::new();
    let model = grid_model(300);
    let mut renderer = stage.renderer();
    let mut scene = stage.admit(&mut renderer, model.clone());
    stage.frame(&mut renderer, &mut scene, &mut pool);
    let alone = stage.readback();

    for looks_at_the_grid in [0, VIEWS - 1] {
        let mut renderer = stage.renderer();
        let mut scene = stage.admit(&mut renderer, model.clone());
        let list = scene.frame(&mut renderer, 0.0);
        let mut encoder = stage
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        let mut submission = renderer.submission();
        let mut grown = 0;
        for view in 0..VIEWS {
            let center = if view == looks_at_the_grid { 0.0 } else { 1e4 };
            renderer.update_camera(catchlight_wgpu::create_orthographic_camera_at(
                CAMERA_HEIGHT,
                1.0,
                catchlight_core::Vec2::splat(center),
            ));
            let clear = (view == 0).then_some(CLEAR);
            let (_, fs) = stage.record(
                &mut renderer,
                &mut submission,
                &mut encoder,
                &list,
                &mut pool,
                clear,
            );
            grown += fs.buffer_reallocs;
        }
        assert!(grown > 0, "the views must not fit the first table");
        assert_eq!(submission.views_issued() as usize, VIEWS);
        stage.queue.submit(std::iter::once(encoder.finish()));
        assert!(
            stage.readback() == alone,
            "view {looks_at_the_grid} of {VIEWS} draws as it does alone"
        );
    }
}

#[test]
fn a_submission_from_another_renderer_is_refused() {
    let mut stage = Stage::new();
    let mut pool = FrameTargets::new();
    let mut a = stage.renderer();
    let mut b = stage.renderer();
    let mut scene = stage.admit(&mut a, grid_model(4));
    let list = scene.frame(&mut a, 0.0);
    let _ = stage.admit(&mut b, grid_model(4));

    let mut encoder = stage
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("foreign-token-frame"),
        });
    let mut theirs = a.submission();
    let refused = stage.try_record(&mut b, &mut theirs, &mut encoder, &list, &mut pool, None);
    assert!(
        matches!(refused, Err(RendererError::ForeignSubmission)),
        "a token from another renderer must be refused, got {refused:?}",
    );
    assert_eq!(
        theirs.views_issued(),
        0,
        "a refused token must not have been spent",
    );
}

#[test]
fn a_dropped_frame_never_reaches_the_queue() {
    let mut stage = Stage::new();
    let mut pool = FrameTargets::new();
    let mut renderer = stage.renderer();
    let mut scene = stage.admit(&mut renderer, grid_model(6));

    stage.frame(&mut renderer, &mut scene, &mut pool);
    let drawn = stage.readback();
    let submits = stage.submits;

    // The binding silences `#[must_use]`; the drop is the point.
    let list = scene.frame(&mut renderer, 0.0);
    {
        let _dropped = renderer.frame().render(
            &[&list],
            stage.target(),
            &mut pool,
            Some(wgpu::Color {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            }),
        );
    }

    assert_eq!(
        stage.submits, submits,
        "dropping a recorded frame must submit nothing",
    );
    assert_eq!(
        stage.readback(),
        drawn,
        "the target must still hold the submitted frame: the dropped one's \
         clear never ran",
    );
}
