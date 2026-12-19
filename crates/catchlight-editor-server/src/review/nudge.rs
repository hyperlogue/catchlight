//! A comment's nudge drawn beside the frame it was made on, for the agent to
//! see the shape the person wants. Nothing is committed: the nudge goes on a
//! copy of the frame's puppet as scratch.

use catchlight_core::{Model, NodeId, Pose, Puppet, ScratchTransform, Vec2, Vec3};
use catchlight_editor_protocol::*;
use catchlight_player::drawn_bounds;
use catchlight_wgpu::Background;

use crate::clip_render::{DEFAULT_SIZE, GAP, RenderAsk, Seeked, framing, framing_of, sheet};
use crate::editor::lock;
use crate::preview::{Look, PreviewRenderer};
use crate::session::Captured;
use crate::{Editor, EditorError, Payload, PreviewError};

fn bad(why: impl Into<String>) -> EditorError {
    EditorError::BadRequest(why.into())
}

/// A comment holding a nudge, and where it was made.
struct Nudged {
    comment: u64,
    rev: u64,
    version: Option<u64>,
    place: ReviewPlace,
    nudge: ReviewNudge,
    /// The thread's pose, the frame when the comment names no moment.
    pose: Vec<ParamPose>,
}

/// Puts `nudge` on `puppet`, posed against `model`, as scratch moved from
/// the frame it shows, and evaluates it; the nodes it could not put.
pub fn put_nudge(model: &Model, puppet: &mut Puppet, nudge: &ReviewNudge) -> Vec<NodeId> {
    let mut skipped = Vec::new();
    for nudged in &nudge.nodes {
        let Some(idx) = puppet.node_idx(&nudged.node) else {
            skipped.push(nudged.node.clone());
            continue;
        };
        if !nudged.offsets.is_empty() {
            let vertices = model
                .node_mesh(&nudged.node)
                .map_or(0, catchlight_core::formats::clm::ClmMesh::vertex_count);
            let offsets: Vec<Vec2> = nudged.offsets.iter().map(|&o| Vec2::from(o)).collect();
            if vertices != offsets.len() || !puppet.set_scratch_deform(idx, &offsets) {
                skipped.push(nudged.node.clone());
                continue;
            }
        }
        let Some(posed) = puppet.get(idx).map(|node| node.transform) else {
            continue;
        };
        let scratch = ScratchTransform {
            translation: nudged
                .translate
                .map(|[x, y]| posed.translation + Vec3::new(x, y, 0.0)),
            rotation: nudged.rotate.map(|turn| posed.rotation + Vec3::Z * turn),
            scale: nudged.scale.map(|s| posed.scale * Vec2::from(s)),
            ..ScratchTransform::default()
        };
        if scratch != ScratchTransform::default() {
            puppet.set_scratch_transform(idx, scratch);
        }
    }
    puppet.tick(model, 0.0);
    skipped
}

impl Editor {
    fn nudged(
        &self,
        session: SessionId,
        thread: ThreadId,
        comment: Option<u64>,
    ) -> Result<Nudged, EditorError> {
        self.with_session(session, |s| {
            let found = s
                .review
                .threads
                .iter()
                .find(|t| t.id == thread)
                .ok_or(EditorError::NoThread(thread))?;
            let said = match comment {
                Some(id) => found
                    .comments
                    .iter()
                    .find(|c| c.comment == id)
                    .ok_or(EditorError::NoComment(id))?,
                None => found
                    .comments
                    .iter()
                    .find(|c| c.place.as_ref().is_some_and(|p| p.nudge.is_some()))
                    .ok_or_else(|| bad(format!("thread {} holds no nudge", thread.0)))?,
            };
            let place = said.place.clone().unwrap_or(ReviewPlace {
                moment: None,
                camera: None,
                spot: None,
                parts: Vec::new(),
                compare: None,
                nudge: None,
            });
            let nudge = place
                .nudge
                .clone()
                .ok_or_else(|| bad(format!("comment {} holds no nudge", said.comment)))?;
            Ok(Nudged {
                comment: said.comment,
                rev: said.rev,
                version: said.version,
                place,
                nudge,
                pose: found.pose.clone(),
            })
        })
    }

    /// The frame a nudge was made on, as the comment saw it: its model, the
    /// puppet posed there, and the camera the clip puts there, if any.
    fn nudged_frame(
        &self,
        session: SessionId,
        nudged: &Nudged,
    ) -> Result<(Model, Puppet, Option<Camera>, Option<u64>), EditorError> {
        // A comment on the live model names its revision, drawn live once
        // the history no longer keeps it, as the frames sent with it are.
        let revisions = match nudged.version {
            Some(_) => vec![None],
            None => vec![Some(nudged.rev), None],
        };
        let mut last = None;
        for revision in revisions {
            let drawn = match nudged.place.moment {
                Some(moment) => {
                    let ask = RenderAsk {
                        session,
                        clip: Some(moment.clip),
                        animation: None,
                        frames: ClipFrames::At { time: moment.from },
                        version: nudged.version,
                        revision,
                        camera: None,
                        size: None,
                        columns: None,
                        transparent: false,
                        clip_revision: Some(moment.revision),
                        focus: None,
                        still: false,
                        labels: false,
                        beside: None,
                        keep: None,
                    };
                    self.seeked(&ask).map(|seeked| {
                        let Seeked {
                            seeking,
                            camera_keys,
                            rev,
                            ..
                        } = seeked;
                        let mut seeking = lock(&seeking);
                        let crate::clip_render::Seeking { model, seek } = &mut *seeking;
                        let frame = seek.frame_at(moment.from);
                        let puppet = seek.seek(model, frame).clone();
                        let camera = camera_at(&camera_keys, frame as f32);
                        (model.clone(), puppet, camera, rev)
                    })
                }
                None => self
                    .drawn_model(session, nudged.version, revision)
                    .map(|(model, rev)| {
                        let mut puppet = Puppet::new(&model);
                        puppet.set_motion_responses_enabled(false);
                        let pose: Pose = nudged
                            .pose
                            .iter()
                            .map(|p| (p.param.clone(), p.value))
                            .collect();
                        puppet.apply_pose(&pose);
                        puppet.tick(&model, 0.0);
                        (model, puppet, None, rev)
                    }),
            };
            match drawn {
                Ok(drawn) => return Ok(drawn),
                Err(error) => last = Some(error),
            }
        }
        Err(last.unwrap_or_else(|| bad("the nudge's frame could not be drawn")))
    }

    pub(crate) fn render_nudge(
        &self,
        session: SessionId,
        thread: ThreadId,
        comment: Option<u64>,
        camera: Option<Camera>,
        size: Option<[u32; 2]>,
        payload: &mut Option<Payload>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        let [width, height] = size.unwrap_or(DEFAULT_SIZE);
        if width == 0 || height == 0 {
            return Err(bad("a frame is at least one pixel each way"));
        }
        if let Some(camera) = &camera
            && !(camera.center.iter().all(|c| c.is_finite())
                && camera.height.is_finite()
                && camera.height > 0.0)
        {
            return Err(bad(
                "a camera needs a finite centre and a height above zero",
            ));
        }
        let pixels = (u64::from(width) * 2 + u64::from(GAP)) * u64::from(height);
        if pixels > crate::editor::MAX_PREVIEW_PIXELS {
            return Err(EditorError::Limit {
                resource: "preview_pixels",
                limit: crate::editor::MAX_PREVIEW_PIXELS,
                requested: pixels,
            });
        }
        let nudged = self.nudged(session, thread, comment)?;
        let (model, before, clip_camera, rev) = self.nudged_frame(session, &nudged)?;
        let mut after = before.clone();
        let skipped = put_nudge(&model, &mut after, &nudged.nudge);
        let camera = camera
            .or(nudged.place.camera)
            .or(clip_camera)
            .or_else(|| drawn_bounds(&model, &before).map(|b| framing_of(b, [width, height])))
            .unwrap_or(Camera {
                center: [0.0, 0.0],
                height: crate::editor::DEFAULT_CAMERA_HEIGHT,
            });
        let look = Look {
            background: Background::WHITE,
            keep: None,
        };
        let mut held = lock(&self.preview);
        if held.is_none() {
            *held = Some(PreviewRenderer::new()?);
        }
        let renderer = held.as_mut().ok_or(PreviewError::RendererUnavailable)?;
        let max_side = renderer.max_texture_dimension();
        if width.max(height) > max_side {
            return Err(EditorError::Limit {
                resource: "preview_dimension",
                limit: max_side.into(),
                requested: width.max(height).into(),
            });
        }
        let mut drawn = Vec::with_capacity(2);
        for puppet in [&before, &after] {
            drawn.push(renderer.render_png(
                session,
                &model,
                puppet,
                &look,
                width,
                height,
                framing(camera),
            )?);
        }
        drop(held);
        let cell = |x: u32| SheetCell {
            time: nudged.place.moment.map_or(0.0, |m| m.from),
            frame: 0,
            camera,
            x,
            y: 0,
            version: None,
        };
        let size = [width * 2 + GAP, height];
        let bytes = sheet(
            &drawn,
            &[cell(0), cell(width + GAP)],
            size,
            [width, height],
            false,
            None,
            &[],
        )?;
        *payload = Some(Payload {
            content_type: "image/png",
            bytes,
        });
        Ok(Captured {
            value: ResponseBody::NudgeRender {
                render: NudgeRenderInfo {
                    width: size[0],
                    height: size[1],
                    cell: [width, height],
                    camera,
                    comment: nudged.comment,
                    skipped,
                },
            },
            rev,
        })
    }
}
