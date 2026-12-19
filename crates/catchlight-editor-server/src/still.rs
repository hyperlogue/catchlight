//! A still frame of a model, posed and drawn as a preview's options say, as
//! `catchlight-cli render` poses and draws one: params, then controls,
//! expressions and visemes through the model's mappings, over a background,
//! with only the kept parts when it keeps some.

use std::collections::HashSet;

use catchlight_core::{Model, ModelNodeKind, Pose, Puppet};
use catchlight_editor_protocol::{LiveInput, PreviewOptions, SessionId};
use catchlight_extension_animations::authoring::{check_controls, check_weights};
use catchlight_extension_animations::{AnimationPlayer, LiveInputs, Rig};
use catchlight_extension_expressions::{Group, Weights};
use catchlight_extension_humanoid::ControlValues;
use catchlight_wgpu::{Background, Framing};

use crate::editor::{DEFAULT_CAMERA_HEIGHT, MAX_PREVIEW_PIXELS, lock};
use crate::preview::{Look, PreviewRenderer};
use crate::{Editor, EditorError, PreviewError};

/// A preview's options, checked against the model they pose.
#[derive(Debug)]
pub struct Still {
    pub width: u32,
    pub height: u32,
    framing: Framing,
    pose: Pose,
    inputs: LiveInputs,
    look: Look,
}

impl Still {
    pub fn new(model: &Model, options: &PreviewOptions) -> Result<Self, EditorError> {
        let [width, height] = options.size.unwrap_or([512, 512]);
        let pixels = u64::from(width) * u64::from(height);
        if pixels > MAX_PREVIEW_PIXELS {
            return Err(EditorError::Limit {
                resource: "preview_pixels",
                limit: MAX_PREVIEW_PIXELS,
                requested: pixels,
            });
        }
        // Explicit or the default, never the presence: a script's output must
        // not depend on what some tab last looked at. The wire's camera and
        // the renderer's framing are the same shape and not the same type.
        let framing = match options.camera {
            None => Framing::centered(DEFAULT_CAMERA_HEIGHT),
            Some(camera) => {
                if !(camera.center.iter().all(|c| c.is_finite())
                    && camera.height.is_finite()
                    && camera.height > 0.0)
                {
                    return Err(EditorError::BadRequest(
                        "a camera needs a finite centre and a height above zero".into(),
                    ));
                }
                Framing {
                    center: glam::Vec2::from_array(camera.center),
                    height: camera.height,
                }
            }
        };
        let mut seen = HashSet::new();
        for (noun, inputs) in [
            ("control", &options.controls),
            ("expression", &options.expressions),
            ("viseme", &options.visemes),
        ] {
            for input in inputs {
                if !seen.insert((noun, input.name.as_str())) {
                    return Err(EditorError::BadRequest(format!(
                        "{noun} {} is named twice",
                        input.name
                    )));
                }
            }
        }
        // Before collecting: the collections clamp what they hold.
        check_controls(model, named(&options.controls))?;
        check_weights(model, Group::Expression, named(&options.expressions))?;
        check_weights(model, Group::Viseme, named(&options.visemes))?;
        let inputs = LiveInputs {
            controls: named(&options.controls).collect::<ControlValues>(),
            expressions: named(&options.expressions).collect::<Weights>(),
            visemes: named(&options.visemes).collect::<Weights>(),
        };
        let keep = options
            .keep
            .as_ref()
            .map(|keep| kept_parts(model, keep))
            .transpose()?;
        let background = match options.background {
            Some(background) => {
                let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
                if !(unit(background.alpha) && background.srgb.iter().all(|c| unit(*c))) {
                    return Err(EditorError::BadRequest(
                        "a background's components must be finite in 0..1".into(),
                    ));
                }
                Background {
                    srgb: background.srgb,
                    alpha: background.alpha,
                }
            }
            None if options.keep.is_some() => Background::TRANSPARENT,
            None => Background::WHITE,
        };
        Ok(Self {
            width,
            height,
            framing,
            pose: options
                .pose
                .iter()
                .map(|p| (p.param.clone(), p.value))
                .collect(),
            inputs,
            look: Look { background, keep },
        })
    }

    /// Poses `puppet` and ticks it, holding still.
    pub(crate) fn pose(&self, model: &Model, puppet: &mut Puppet) {
        puppet.apply_pose(&self.pose);
        AnimationPlayer::default().advance_with(puppet, 0.0, Rig::of(model), &self.inputs);
        puppet.tick(model, 0.0);
    }
}

fn named(inputs: &[LiveInput]) -> impl Iterator<Item = (&str, f32)> {
    inputs.iter().map(|i| (i.name.as_str(), i.value))
}

impl Editor {
    /// `puppet`, of `model`, posed as `still` says and drawn as a PNG
    /// through the warm renderer's cache for `session`.
    pub(crate) fn render_still(
        &self,
        session: SessionId,
        model: &Model,
        puppet: &mut Puppet,
        still: &Still,
    ) -> Result<Vec<u8>, EditorError> {
        still.pose(model, puppet);
        let mut renderer = lock(&self.preview);
        if renderer.is_none() {
            *renderer = Some(PreviewRenderer::new()?);
        }
        let renderer = renderer.as_mut().ok_or(PreviewError::RendererUnavailable)?;
        let max_side = renderer.max_texture_dimension();
        let side = still.width.max(still.height);
        if side > max_side {
            return Err(EditorError::Limit {
                resource: "preview_dimension",
                limit: max_side.into(),
                requested: side.into(),
            });
        }
        Ok(renderer.render_png(
            session,
            model,
            puppet,
            &still.look,
            still.width,
            still.height,
            still.framing,
        )?)
    }

    /// `model` posed as `still` says on a puppet of its own, as straight
    /// RGBA.
    pub(crate) fn still_rgba(
        &self,
        session: SessionId,
        model: &Model,
        still: &Still,
    ) -> Result<image::RgbaImage, EditorError> {
        let mut puppet = Puppet::new(model);
        puppet.set_motion_responses_enabled(false);
        still.pose(model, &mut puppet);
        let mut renderer = lock(&self.preview);
        if renderer.is_none() {
            *renderer = Some(PreviewRenderer::new()?);
        }
        let renderer = renderer.as_mut().ok_or(PreviewError::RendererUnavailable)?;
        let side = still.width.max(still.height);
        if side > renderer.max_texture_dimension() {
            return Err(EditorError::Limit {
                resource: "preview_dimension",
                limit: renderer.max_texture_dimension().into(),
                requested: side.into(),
            });
        }
        let (pixels, w, h) = renderer.render_rgba(
            session,
            model,
            &puppet,
            &still.look,
            still.width,
            still.height,
            still.framing,
        )?;
        image::RgbaImage::from_raw(w, h, pixels)
            .ok_or_else(|| EditorError::BadRequest("the renderer drew no picture".into()))
    }

    /// `model`, which need not be the session's, on a puppet of its own.
    pub(crate) fn render_model(
        &self,
        session: SessionId,
        model: &Model,
        options: &PreviewOptions,
    ) -> Result<Vec<u8>, EditorError> {
        let still = Still::new(model, options)?;
        let mut puppet = Puppet::new(model);
        // As the session's own preview puppet: deterministic, and posable
        // where a response would drive.
        puppet.set_motion_responses_enabled(false);
        self.render_still(session, model, &mut puppet, &still)
    }
}

/// The box round what each of `parts` draws, posed as `puppet` is; `None`
/// when none draws.
pub fn parts_bounds(
    model: &Model,
    puppet: &Puppet,
    parts: &[catchlight_core::NodeId],
) -> Option<catchlight_core::geometry::Bounds2> {
    catchlight_player::part_points(model, puppet, 1)
        .into_iter()
        .filter(|points| {
            puppet
                .node_id(catchlight_core::NodeIdx(points.slot))
                .is_some_and(|id| parts.contains(id))
        })
        .map(|points| catchlight_core::geometry::Bounds2 {
            min: points.min,
            max: points.max,
        })
        .reduce(|a, b| catchlight_core::geometry::Bounds2 {
            min: a.min.min(b.min),
            max: a.max.max(b.max),
        })
}

/// The names in `options.keep` nothing of which lies in the frame
/// `options` asks for, `model` posed as `puppet` is.
pub fn kept_outside(model: &Model, puppet: &Puppet, options: &PreviewOptions) -> Vec<String> {
    let (Some(keep), Some(camera)) = (&options.keep, options.camera) else {
        return Vec::new();
    };
    let [width, height] = options.size.unwrap_or([512, 512]);
    let half = glam::Vec2::new(
        camera.height / 2.0 * width as f32 / height.max(1) as f32,
        camera.height / 2.0,
    );
    let centre = glam::Vec2::from_array(camera.center);
    let (min, max) = (centre - half, centre + half);
    keep.iter()
        .filter(|named| {
            let parts = kept_parts(model, std::slice::from_ref(named)).unwrap_or_default();
            parts_bounds(model, puppet, &parts)
                .is_some_and(|b| b.max.cmplt(min).any() || b.min.cmpgt(max).any())
        })
        .map(ToString::to_string)
        .collect()
}

/// The parts `keep` names: a part itself, any other node every part under
/// it, and a humanoid zone's name the parts it marks, as `humanoid list`
/// shows them.
pub fn kept_parts(
    model: &Model,
    keep: &[catchlight_core::NodeId],
) -> Result<Vec<catchlight_core::NodeId>, EditorError> {
    let mut parts = Vec::new();
    for named in keep {
        let roots = if model.node(named).is_some() {
            vec![named.clone()]
        } else {
            model
                .extension::<catchlight_extension_humanoid::Humanoid>()
                .ok()
                .and_then(|h| h.zone(named.as_str()))
                .ok_or_else(|| EditorError::NoNode(named.clone()))?
        };
        for root in roots {
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                let Some(node) = model.node(&id) else {
                    continue;
                };
                if matches!(node.kind, ModelNodeKind::Part(_)) && !parts.contains(&id) {
                    parts.push(id.clone());
                }
                stack.extend(node.children().iter().cloned());
            }
        }
    }
    if parts.is_empty() {
        return Err(EditorError::BadRequest(
            "--keep names nodes with no parts under them".into(),
        ));
    }
    Ok(parts)
}
