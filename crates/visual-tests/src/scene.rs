//! Drive the same scene compositor as the player, including target reuse
//! between focus changes. Odd dimensions expose half-texel errors on reduction.
use crate::{Camera, Config, Frame, ModelSpec, render::CachedModel};
use anyhow::{Context, Result, ensure};
use catchlight_core::{BlendMode, Model, NodeId, Puppet};
use catchlight_wgpu::{
    BlurMode, Framing, PrepareOptions, RenderContext, RenderTarget, SceneInstance, SceneItem,
    SceneRenderer, WgpuRenderer,
};
use glam::{Mat4, Vec2, Vec3};
use std::collections::HashMap;

const WIDTH: u32 = 511;
const HEIGHT: u32 = 337;

#[derive(Clone, Copy, Debug)]
pub struct SceneCase {
    clear: wgpu::Color,
    sigma: [f32; 3],
    shift: Vec2,
    reduced: bool,
    mode: BlurMode,
}

pub fn configs() -> impl Iterator<Item = Config> {
    let sharp = SceneCase {
        clear: wgpu::Color::WHITE,
        sigma: [0.; 3],
        shift: Vec2::ZERO,
        reduced: false,
        mode: BlurMode::Gaussian,
    };
    let soft = SceneCase {
        sigma: [6., 2.5, 4.25],
        ..sharp
    };
    let shifted = SceneCase {
        sigma: [6., 0., 6.],
        shift: Vec2::new(18., -9.),
        ..sharp
    };
    [
        ("sharp", sharp),
        ("soft", soft),
        (
            "transparent_sharp",
            SceneCase {
                clear: wgpu::Color::TRANSPARENT,
                ..sharp
            },
        ),
        (
            "transparent_soft",
            SceneCase {
                clear: wgpu::Color::TRANSPARENT,
                ..soft
            },
        ),
        (
            "disk",
            SceneCase {
                mode: BlurMode::Disk,
                clear: wgpu::Color::TRANSPARENT,
                ..soft
            },
        ),
        (
            "disk_reduced",
            SceneCase {
                mode: BlurMode::Disk,
                sigma: [11., 0., 8.5],
                reduced: true,
                ..shifted
            },
        ),
        ("shifted_focus", shifted),
        (
            "shifted_focus_reduced",
            SceneCase {
                reduced: true,
                ..shifted
            },
        ),
    ]
    .into_iter()
    .map(|(name, case)| Config {
        name: format!("scene__{name}"),
        model_stem: "scene".into(),
        params: Vec::new(),
        camera: Camera {
            x: 3.5,
            y: -4.5,
            zoom: 1.,
        },
        frame: Frame::Scene(case),
        ticks_after_pose: 0,
    })
}

struct Instance {
    model: &'static str,
    puppet: Puppet,
    routes: HashMap<NodeId, usize>,
}

pub struct Fixture {
    ctx: RenderContext,
    renderer: SceneRenderer,
    models: HashMap<&'static str, Model>,
    instances: Vec<Instance>,
    layers: Vec<(usize, BlendMode)>,
}

impl Fixture {
    pub fn new(base: WgpuRenderer, specs: &HashMap<String, ModelSpec>) -> Result<Self> {
        let mut models = HashMap::new();
        let mut instances = Vec::new();
        let mut layers = Vec::new();
        let mut add = |stem: &'static str, x, y, sx, sy, routes: &[(&str, usize)]| -> Result<()> {
            let model = match models.entry(stem) {
                std::collections::hash_map::Entry::Occupied(m) => m.into_mut(),
                std::collections::hash_map::Entry::Vacant(m) => {
                    let spec = specs
                        .get(stem)
                        .with_context(|| format!("unknown model '{stem}'"))?;
                    m.insert(CachedModel::load(&spec.path, spec.texture_halvings)?.model)
                }
            };
            let mut puppet = Puppet::new(model);
            let world = Mat4::from_translation(Vec3::new(x, y, 0.))
                * Mat4::from_scale(Vec3::new(sx, sy, 1.));
            puppet.tick_with_root(model, world, 0.);
            let mut map = HashMap::new();
            for &(name, layer) in routes {
                let id = model
                    .node_ids()
                    .find(|id| {
                        model
                            .node(id)
                            .is_some_and(|node| node.properties.name.as_str() == name)
                    })
                    .with_context(|| format!("{stem}: missing '{name}'"))?;
                map.insert(id.clone(), layer);
            }
            instances.push(Instance {
                model: stem,
                puppet,
                routes: map,
            });
            Ok(())
        };
        let mut layer = |plane, mode| {
            layers.push((plane, mode));
            layers.len() - 1
        };
        let back = layer(0, BlendMode::Normal);
        add("composite_masks", 0., 0., 0.85, 0.57, &[("BG", back)])?;

        // Split the same masked puppet around a second model. The reflected
        // instance has its own pose but shares the first one's GPU resources.
        let behind = layer(1, BlendMode::Normal);
        let divider = layer(1, BlendMode::Normal);
        let above = layer(1, BlendMode::Normal);
        let reflected = layer(1, BlendMode::Normal);
        let isolated = layer(1, BlendMode::Normal);
        let masks = |a, b| {
            [
                ("PartTarget", a),
                ("CompositeTarget", b),
                ("AdvancedMaskedComposite", a),
            ]
        };
        add(
            "composite_masks",
            0.,
            58.,
            0.88,
            0.88,
            &masks(behind, above),
        )?;
        add(
            "welded_seam",
            0.,
            0.,
            -1.1,
            0.32,
            &[("upper", divider), ("lower", divider)],
        )?;
        add(
            "composite_masks",
            0.,
            -58.,
            -0.88,
            0.88,
            &masks(reflected, reflected),
        )?;
        add(
            "multiply_blend",
            -183.,
            0.,
            0.21,
            0.21,
            &[("BG", isolated), ("Disk", isolated)],
        )?;

        // The end spots extend beyond the backdrop onto the clear target.
        for (x, mode) in [
            (-214., BlendMode::Multiply),
            (-107., BlendMode::Screen),
            (0., BlendMode::Add),
            (107., BlendMode::LinearDodge),
            (214., BlendMode::Overlay),
        ] {
            add(
                "single_alpha_quad",
                x,
                0.,
                0.34,
                0.61,
                &[("Disk", layer(2, mode))],
            )?;
        }
        Ok(Self {
            renderer: SceneRenderer::new(&base, PrepareOptions::default()),
            ctx: RenderContext::with_renderer(base, WIDTH, HEIGHT),
            models,
            instances,
            layers,
        })
    }

    pub fn render(&mut self, case: SceneCase, camera: Camera) -> Result<(Vec<u8>, u32, u32)> {
        let sources: Vec<_> = self
            .instances
            .iter()
            .map(|actor| SceneInstance {
                model: &self.models[actor.model],
                puppet: &actor.puppet,
                routes: &actor.routes,
            })
            .collect();
        let items: Vec<_> = self
            .layers
            .iter()
            .map(|&(plane, blend_mode)| SceneItem {
                plane,
                sigma: case.sigma[plane],
                scale: 1.,
                offset: case.shift * plane as f32,
                blend_mode,
            })
            .collect();
        self.renderer.blur_mode = case.mode;
        self.renderer.scratch_budget = if case.reduced && case.mode == BlurMode::Gaussian {
            1024 * 1024
        } else {
            16 * 1024 * 1024
        };
        let view = self.ctx.target().create_view(&Default::default());
        let frame = Framing {
            center: Vec2::new(camera.x, camera.y),
            height: HEIGHT as f32 / camera.zoom,
        };
        let mut render = |items: &[SceneItem]| {
            self.renderer.render(
                &sources,
                items,
                frame,
                RenderTarget::copyable(&view),
                case.clear,
            )
        };
        let parallax = case.shift != Vec2::ZERO;
        if parallax {
            // Approach the existing baseline from a different crop on each
            // plane. Whole reduced texels keep the sampling grid comparable.
            let mut prior = items.clone();
            for item in &mut prior {
                item.offset += Vec2::new(2., -2.) * (1. + item.plane as f32);
            }
            render(&prior)?;
            render(&prior)?;
        }
        let stats = render(&items)?;
        if parallax {
            ensure!(stats.blur_cache_hits > 0, "missing cached parallax crop");
        }
        ensure!(stats.isolations > 0, "missing isolated contribution");
        ensure!(
            (stats.max_reduction > 1) == case.reduced,
            "unexpected blur tier"
        );
        Ok((self.ctx.read_rgba()?, WIDTH, HEIGHT))
    }
}
