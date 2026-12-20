//! Nudge: "like this" at a moment. The person pauses a review clip, or
//! poses the character, and drags the art into the shape they want: the
//! brush moves the vertices of the part under it, Move the part whole from
//! the gizmo. It shows as scratch on the view and never reaches the model.
//! "Comment with this nudge" opens a thread there that carries it, for the
//! agent to build properly. Leaving the tool, the frame or the pose drops
//! it.

use catchlight_core::{ScratchTransform, Transform, Vec2, Vec3};
use catchlight_editor_protocol::{
    ClipMoment, ErrorCode, NodeId, NudgedNode, ReviewNudge, ReviewPlace, ReviewTarget, SessionId,
};

use catchlight_editor_view::room::seconds;

use super::clips::ClipRef;
use super::{LookTool, MANUAL_ONLY};
use crate::modes::workspace::TabButton;
use crate::scene::NudgeMarks;
use crate::tools::gizmo::Handle;
use crate::tools::{Button, GizmoChange, PointerEvent, gizmo_change};
use crate::{NoticeLevel, Refusal, Replica, Workbench};

/// The brush's radius in logical pixels: to start with, and its least and
/// most.
pub const BRUSH_RADIUS: f32 = 48.0;
pub const MIN_BRUSH_RADIUS: f32 = 8.0;
pub const MAX_BRUSH_RADIUS: f32 = 320.0;
/// `[` and `]` shrink and grow the brush by this.
pub const BRUSH_STEP: f32 = 1.25;
/// Less than this, in a part's own units, is not a move.
const STILL: f32 = 1e-4;

/// Why a press nudges nothing while Compare is open.
pub const NUDGE_IN_COMPARE: &str = "Close Compare to nudge: a nudge is made on one view.";
/// Why "Comment with this nudge" waits.
pub const NOTHING_NUDGED: &str = "Drag the art into the shape you want first.";
/// Said when an edit lands under a nudge.
pub const NUDGE_DROPPED_EDIT: &str = "The model changed, so your nudge was dropped.";
/// Said when the composer loses the nudge it held.
pub const NUDGE_LEFT_COMMENT: &str =
    "Your nudge was dropped from the comment: the view left the frame it was made on.";

/// What a Nudge drag moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NudgeTool {
    /// The vertices of the part under the brush, those at its centre the
    /// most.
    #[default]
    Brush,
    /// The part pressed, whole; the gizmo's corners scale it and its handle
    /// turns it.
    Move,
}

/// The window's Nudge choices.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct NudgeChoices {
    pub tool: NudgeTool,
    /// Logical pixels.
    pub brush: f32,
}

impl Default for NudgeChoices {
    fn default() -> Self {
        Self {
            tool: NudgeTool::default(),
            brush: BRUSH_RADIUS,
        }
    }
}

/// Nudge's bar over the viewport, while it is the look tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NudgeBar {
    pub tools: Vec<TabButton<NudgeTool>>,
    /// The brush's radius in whole logical pixels, while the brush is
    /// chosen.
    pub brush: Option<u32>,
    /// What to do, or what is nudged.
    pub status: String,
    /// Something is nudged: Reset and Comment take it.
    pub nudged: bool,
    pub comment_title: &'static str,
}

/// Where a nudge was made; the view leaving it drops the nudge.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Made {
    /// A paused frame of the clip held.
    Frame { held: u64, frame: u32, time: f32 },
    /// The pose shown, no clip held.
    Pose,
}

/// One nudged node.
#[derive(Debug, Clone, PartialEq)]
struct Part {
    node: NodeId,
    /// One per vertex, in the part's own frame; empty until brushed.
    offsets: Vec<Vec2>,
    /// Its posed transform before the nudge.
    posed: Transform,
    /// In its parent's frame.
    translate: Vec2,
    /// Radians, counter-clockwise.
    rotate: f32,
    scale: Vec2,
}

impl Part {
    const fn new(node: NodeId, posed: Transform) -> Self {
        Self {
            node,
            offsets: Vec::new(),
            posed,
            translate: Vec2::ZERO,
            rotate: 0.0,
            scale: Vec2::ONE,
        }
    }

    fn turned(&self) -> bool {
        self.translate.length() > STILL || self.rotate.abs() > STILL || self.scale != Vec2::ONE
    }

    /// The vertices it moved.
    fn moved(&self) -> Vec<u32> {
        (0u32..)
            .zip(&self.offsets)
            .filter(|(_, offset)| offset.length() > STILL)
            .map(|(index, _)| index)
            .collect()
    }

    fn nudged(&self) -> bool {
        self.turned() || self.offsets.iter().any(|o| o.length() > STILL)
    }

    /// The posed transform with the nudge's changes, only those it made.
    fn scratch(&self) -> Option<ScratchTransform> {
        let moved = self.translate.length() > STILL;
        let turned = self.rotate.abs() > STILL;
        let scaled = self.scale != Vec2::ONE;
        (moved || turned || scaled).then(|| ScratchTransform {
            translation: moved.then(|| self.posed.translation + self.translate.extend(0.0)),
            rotation: turned.then(|| self.posed.rotation + Vec3::Z * self.rotate),
            scale: scaled.then(|| self.posed.scale * self.scale),
            ..ScratchTransform::default()
        })
    }

    fn wire(&self) -> NudgedNode {
        let brushed = self.offsets.iter().any(|o| o.length() > STILL);
        NudgedNode {
            node: self.node.clone(),
            offsets: if brushed {
                self.offsets.iter().map(Vec2::to_array).collect()
            } else {
                Vec::new()
            },
            translate: (self.translate.length() > STILL).then(|| self.translate.to_array()),
            rotate: (self.rotate.abs() > STILL).then_some(self.rotate),
            scale: (self.scale != Vec2::ONE).then(|| self.scale.to_array()),
            approximate_under: None,
        }
    }
}

/// The person's nudge on one view.
#[derive(Debug)]
pub(crate) struct Nudging {
    made: Made,
    rev: u64,
    /// In the order first pressed.
    parts: Vec<Part>,
    stroke: Option<Stroke>,
}

impl Nudging {
    fn nudged(&self) -> bool {
        self.parts.iter().any(Part::nudged)
    }

    fn wire(&self) -> ReviewNudge {
        ReviewNudge {
            nodes: self
                .parts
                .iter()
                .filter(|p| p.nudged())
                .map(Part::wire)
                .collect(),
        }
    }
}

/// One drag, press to release.
#[derive(Debug)]
struct Stroke {
    node: NodeId,
    /// World units, where the press landed.
    from: Vec2,
    /// The part as it was before, for Escape; `None` when it was not
    /// nudged.
    before: Option<Part>,
    kind: StrokeKind,
}

#[derive(Debug)]
enum StrokeKind {
    /// Each vertex's share of the drag, fixed at the press.
    Brush {
        weights: Vec<f32>,
    },
    Move,
    /// World units.
    Handle {
        handle: Handle,
        pivot: Vec2,
    },
}

/// How much of the drag a vertex `distance` from the press takes, inside
/// `reach`: all at the centre, none at the rim.
fn falloff(distance: f32, reach: f32) -> f32 {
    if distance >= reach {
        return 0.0;
    }
    let t = distance / reach;
    (1.0 - t * t).powi(2)
}

/// Each vertex's share of a brush pressed at `at` with `reach`, in world
/// units; the nearest vertex takes all of it when none is inside.
fn brush_weights(vertices: &[Vec2], at: Vec2, reach: f32) -> Vec<f32> {
    let mut weights: Vec<f32> = vertices
        .iter()
        .map(|v| falloff(v.distance(at), reach))
        .collect();
    if weights.iter().all(|w| *w <= 0.0) {
        let nearest = vertices
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| a.distance(at).total_cmp(&b.distance(at)))
            .map(|(i, _)| i);
        if let Some(slot) = nearest.and_then(|i| weights.get_mut(i)) {
            *slot = 1.0;
        }
    }
    weights
}

impl Replica {
    /// Something is nudged on this view.
    #[must_use]
    pub fn nudged(&self) -> bool {
        self.tools.nudge.as_ref().is_some_and(Nudging::nudged)
    }

    /// The nudge on this view as a comment carries it.
    #[must_use]
    pub fn review_nudge(&self) -> Option<ReviewNudge> {
        self.tools
            .nudge
            .as_ref()
            .filter(|n| n.nudged())
            .map(Nudging::wire)
    }

    /// Puts `nudge` on this view as the person left it, where the view is
    /// now. A node the model lacks is left out, and so are offsets its
    /// mesh no longer fits.
    fn put_review_nudge(&mut self, made: Made, nudge: &ReviewNudge) {
        self.drop_nudge();
        let parts: Vec<Part> = nudge
            .nodes
            .iter()
            .filter_map(|nudged| {
                let posed = self
                    .scene()
                    .lock()
                    .view()
                    .node_local_transform(&nudged.node)?;
                let vertices = self
                    .model()
                    .node_mesh(&nudged.node)
                    .map_or(0, catchlight_core::formats::clm::ClmMesh::vertex_count);
                let offsets = if nudged.offsets.len() == vertices {
                    nudged.offsets.iter().map(|&o| Vec2::from(o)).collect()
                } else {
                    Vec::new()
                };
                Some(Part {
                    node: nudged.node.clone(),
                    offsets,
                    posed,
                    translate: nudged.translate.map_or(Vec2::ZERO, Vec2::from),
                    rotate: nudged.rotate.unwrap_or(0.0),
                    scale: nudged.scale.map_or(Vec2::ONE, Vec2::from),
                })
            })
            .collect();
        for part in &parts {
            self.put_part(part);
        }
        self.tools.nudge = Some(Nudging {
            made,
            rev: self.rev(),
            parts,
            stroke: None,
        });
        self.mark_nudge();
    }

    /// Drops the nudge, clearing its scratch; whether there was one.
    pub(crate) fn drop_nudge(&mut self) -> bool {
        let Some(nudging) = self.tools.nudge.take() else {
            return false;
        };
        let had = nudging.nudged();
        self.with_scene(|scene| {
            let view = scene.view_mut();
            for part in &nudging.parts {
                view.clear_scratch_deform(&part.node);
                view.clear_scratch_transform(&part.node);
            }
            view.playback_mut().refold();
            let brush = scene.nudge_marks().brush;
            scene.set_nudge_marks(NudgeMarks {
                parts: Vec::new(),
                brush,
            });
        });
        self.sync_gizmo();
        had
    }

    /// Ends a stroke, putting its part back as it was before it.
    pub(crate) fn cancel_nudge_stroke(&mut self) {
        let Some(nudging) = &mut self.tools.nudge else {
            return;
        };
        let Some(stroke) = nudging.stroke.take() else {
            return;
        };
        let part = match stroke.before {
            Some(before) => {
                if let Some(part) = nudging.parts.iter_mut().find(|p| p.node == stroke.node) {
                    *part = before.clone();
                }
                before
            }
            None => {
                nudging.parts.retain(|p| p.node != stroke.node);
                let posed = Transform::default();
                Part::new(stroke.node, posed)
            }
        };
        self.put_part(&part);
        self.mark_nudge();
    }

    /// Puts `part`'s nudge on the view as scratch, or clears it.
    fn put_part(&mut self, part: &Part) {
        let scratch = part.scratch();
        self.with_scene(|scene| {
            let view = scene.view_mut();
            if part.offsets.is_empty() {
                view.clear_scratch_deform(&part.node);
            } else {
                view.set_scratch_deform(&part.node, &part.offsets);
            }
            match scratch {
                Some(scratch) => view.set_scratch_transform(&part.node, scratch),
                None => view.clear_scratch_transform(&part.node),
            };
            // A paused clip's frame is never ticked again on its own.
            view.playback_mut().refold();
        });
    }

    /// The overlay's marks for the nudge as it is now.
    fn mark_nudge(&mut self) {
        let parts = self.tools.nudge.as_ref().map_or_else(Vec::new, |nudging| {
            nudging
                .parts
                .iter()
                .filter(|p| p.nudged())
                .map(|p| (p.node.clone(), p.moved()))
                .collect()
        });
        self.with_scene(|scene| {
            let brush = scene.nudge_marks().brush;
            scene.set_nudge_marks(NudgeMarks { parts, brush });
        });
    }

    /// Draws the brush's ring at `position`, or with `None` none.
    fn ring_at(&mut self, position: Option<Vec2>, radius: f32) {
        let brush = position.map(|p| (self.world_at(p), radius));
        let scene = self.scene().clone();
        let stale = scene.lock().nudge_marks().brush != brush;
        if stale {
            scene.change(|scene| {
                let parts = scene.nudge_marks().parts.clone();
                scene.set_nudge_marks(NudgeMarks { parts, brush });
            });
            self.changed();
        }
    }

    /// Starts a stroke at `position`; the node pressed, or `None` when
    /// the press is on no part the tool moves.
    fn start_nudge(
        &mut self,
        position: Vec2,
        made: Made,
        tool: NudgeTool,
        radius: f32,
    ) -> Option<NodeId> {
        if self
            .tools
            .nudge
            .as_ref()
            .is_some_and(|n| n.made != made || n.rev != self.rev())
        {
            self.drop_nudge();
        }
        let world = self.world_at(position);
        let (node, kind) = match tool {
            NudgeTool::Brush => {
                let node = self.parts_at(world).into_iter().next()?;
                let vertices = self.scene().lock().view().node_vertices(&node)?;
                if vertices.is_empty() {
                    return None;
                }
                let reach = (self.world_at(position + Vec2::X * radius) - world).length();
                let weights = brush_weights(&vertices, world, reach);
                (node, StrokeKind::Brush { weights })
            }
            NudgeTool::Move => match self.handle_at(position) {
                Some(handle) => {
                    let node = self.gizmo_node()?.clone();
                    let matrix = self.scene().lock().view().node_world_transform(&node)?;
                    let pivot = Vec2::new(matrix.w_axis.x, matrix.w_axis.y);
                    (node, StrokeKind::Handle { handle, pivot })
                }
                None => (self.look_target(world)?, StrokeKind::Move),
            },
        };
        let posed = self
            .scene()
            .lock()
            .view()
            .node_local_transform(&node)
            .unwrap_or_default();
        let rev = self.rev();
        let nudging = self.tools.nudge.get_or_insert_with(|| Nudging {
            made,
            rev,
            parts: Vec::new(),
            stroke: None,
        });
        let before = nudging.parts.iter().find(|p| p.node == node).cloned();
        if before.is_none() {
            nudging.parts.push(Part::new(node.clone(), posed));
        }
        nudging.stroke = Some(Stroke {
            node: node.clone(),
            from: world,
            before,
            kind,
        });
        Some(node)
    }

    /// Follows the pointer with the stroke; `false` when none runs.
    fn nudge_to(&mut self, event: &PointerEvent) -> bool {
        let world = self.world_at(event.position);
        let Some(Nudging {
            stroke: Some(stroke),
            ..
        }) = &self.tools.nudge
        else {
            return false;
        };
        let delta = world - stroke.from;
        let changed = {
            let scene = self.scene().lock();
            let view = scene.view();
            let base = stroke
                .before
                .clone()
                .unwrap_or_else(|| Part::new(stroke.node.clone(), Transform::default()));
            match &stroke.kind {
                StrokeKind::Brush { weights } => view
                    .node_delta_from_world(&stroke.node, delta)
                    .map(|local| {
                        let start = |i: usize| base.offsets.get(i).copied().unwrap_or_default();
                        let offsets: Vec<Vec2> = weights
                            .iter()
                            .enumerate()
                            .map(|(i, w)| start(i) + local * *w)
                            .collect();
                        Change::Offsets(offsets)
                    }),
                StrokeKind::Move => {
                    let authored = self
                        .model()
                        .node(&stroke.node)
                        .map(|n| Vec3::from_array(n.properties.transform.translation));
                    view.translation_after_world_delta(&stroke.node, delta)
                        .zip(authored)
                        .map(|(moved, authored)| {
                            Change::Translate(base.translate + (moved - authored).truncate())
                        })
                }
                StrokeKind::Handle { handle, pivot } => {
                    gizmo_change(*handle, stroke.from, *pivot, world, event.modifiers.shift).map(
                        |change| match change {
                            GizmoChange::Scale(ratio) => Change::Scale(base.scale * ratio),
                            GizmoChange::Rotate(angle) => Change::Rotate(base.rotate + angle),
                        },
                    )
                }
            }
        };
        let Some(change) = changed else {
            return true;
        };
        let Some(nudging) = &mut self.tools.nudge else {
            return true;
        };
        let Some(node) = nudging.stroke.as_ref().map(|s| s.node.clone()) else {
            return true;
        };
        let Some(part) = nudging.parts.iter_mut().find(|p| p.node == node) else {
            return true;
        };
        match change {
            Change::Offsets(offsets) => part.offsets = offsets,
            Change::Translate(translate) => part.translate = translate,
            Change::Scale(scale) => part.scale = scale,
            Change::Rotate(rotate) => part.rotate = rotate,
        }
        let part = part.clone();
        self.put_part(&part);
        self.mark_nudge();
        true
    }

    /// Ends the stroke; `false` when none ran. A part it left unmoved is
    /// no longer nudged.
    fn finish_nudge(&mut self) -> bool {
        let Some(nudging) = &mut self.tools.nudge else {
            return false;
        };
        if nudging.stroke.take().is_none() {
            return false;
        }
        let still: Vec<Part> = nudging
            .parts
            .iter()
            .filter(|p| !p.nudged())
            .cloned()
            .collect();
        nudging.parts.retain(Part::nudged);
        for part in &still {
            self.put_part(part);
        }
        self.mark_nudge();
        true
    }

    /// Shows the gizmo's handles for Nudge's Move outside manual mode.
    fn set_nudge_handles(&mut self, shown: bool) {
        if self.tools.nudge_handles != shown {
            self.tools.nudge_handles = shown;
            self.sync_gizmo();
            self.changed();
        }
    }

    /// Drops the nudge when it may no longer show here: `keep` false, an
    /// edit landed, or the view left its frame or pose.
    fn follow_own_nudge(&mut self, keep: bool) -> Option<Dropped> {
        let nudging = self.tools.nudge.as_ref()?;
        let at = self.clip_at();
        let why = if !keep {
            Dropped::Left
        } else if nudging.rev != self.rev() {
            Dropped::Edited
        } else {
            let left = match nudging.made {
                Made::Frame { held, frame, .. } => {
                    at.is_none_or(|at| at.held != held || at.frame != frame || at.playing)
                }
                Made::Pose => at.is_some(),
            };
            if !left {
                return None;
            }
            Dropped::Left
        };
        self.drop_nudge().then_some(why)
    }
}

/// What a stroke changes on its part.
enum Change {
    Offsets(Vec<Vec2>),
    Translate(Vec2),
    Scale(Vec2),
    Rotate(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dropped {
    /// The tool, the frame or the pose was left.
    Left,
    /// An edit landed under it.
    Edited,
}

impl Workbench {
    #[must_use]
    pub const fn nudge_tool(&self) -> NudgeTool {
        self.room.nudge.tool
    }

    /// Chooses what a Nudge drag moves.
    pub fn choose_nudge_tool(&mut self, tool: NudgeTool) {
        self.room.nudge.tool = tool;
        self.follow_nudge();
        self.changes.bump();
    }

    /// The brush's radius in logical pixels.
    #[must_use]
    pub const fn nudge_brush(&self) -> f32 {
        self.room.nudge.brush
    }

    /// Grows the brush by `factor`, within its least and most.
    pub fn size_nudge_brush(&mut self, factor: f32) {
        self.room.nudge.brush =
            (self.room.nudge.brush * factor).clamp(MIN_BRUSH_RADIUS, MAX_BRUSH_RADIUS);
        self.changes.bump();
    }

    /// Nudge's press: `None` when it is not Nudge's, a pan or a press on
    /// nothing the tool moves, so the view's own press takes it. A clip
    /// playing pauses on the frame it shows, which is then nudged.
    pub(crate) fn nudge_press(
        &mut self,
        session: SessionId,
        event: PointerEvent,
    ) -> Option<Result<(), Refusal>> {
        if self.room.manual || self.room.look != LookTool::Nudge {
            return None;
        }
        let tool = self.tool;
        let shown = self.shown(session)?;
        if event.button != Button::Primary || shown.pans(&event, tool) {
            return None;
        }
        let playing = shown.clip_at().is_some_and(|at| at.playing);
        if self.comparing_state(session).is_some() {
            self.notify(NoticeLevel::Warning, Some(session), NUDGE_IN_COMPARE);
            return Some(Ok(()));
        }
        if playing && let Err(refusal) = self.pause_clip(session) {
            return Some(Err(refusal));
        }
        let made = self
            .shown(session)?
            .clip_at()
            .map_or(Made::Pose, |at| Made::Frame {
                held: at.held,
                frame: at.frame,
                time: at.time,
            });
        let NudgeChoices { tool, brush } = self.room.nudge;
        let Some(node) = self
            .shown_mut(session)?
            .start_nudge(event.position, made, tool, brush)
        else {
            return Some(Ok(()));
        };
        if let Err(refusal) = self.select_shown(session, Some(node)) {
            return Some(Err(refusal));
        }
        Some(Ok(()))
    }

    /// Nudge's pointer move: the stroke follows it, or the brush's ring
    /// does; `true` when a stroke took it.
    pub(crate) fn nudge_move(&mut self, session: SessionId, event: &PointerEvent) -> bool {
        let on = !self.room.manual && self.room.look == LookTool::Nudge;
        let ring = on && self.room.nudge.tool == NudgeTool::Brush;
        let radius = self.room.nudge.brush;
        let Some(shown) = self.shown_mut(session) else {
            return false;
        };
        if shown.nudge_to(event) {
            shown.ring_at(None, radius);
            return true;
        }
        shown.ring_at(ring.then_some(event.position), radius);
        false
    }

    /// Nudge's release; `true` when it ended a stroke. A composer holding
    /// the nudge takes it as it is now.
    pub(crate) fn nudge_release(&mut self, session: SessionId) -> bool {
        let Some(shown) = self.shown_mut(session) else {
            return false;
        };
        if !shown.finish_nudge() {
            return false;
        }
        let nudge = shown.review_nudge();
        let parts = nudged_nodes(nudge.as_ref());
        if let Some(replica) = self.replica_mut(session)
            && let Some(place) = &mut replica.panels_mut().review.placing
            && place.nudge.is_some()
        {
            place.parts = parts;
            place.nudge = nudge;
        }
        true
    }

    /// The pointer left the view: no ring.
    pub(crate) fn nudge_leave(&mut self, session: SessionId) {
        let radius = self.room.nudge.brush;
        if let Some(shown) = self.shown_mut(session) {
            shown.ring_at(None, radius);
        }
    }

    /// Escape during a stroke puts its part back; whether one ran.
    pub(crate) fn cancel_nudge(&mut self, session: SessionId) -> bool {
        let Some(shown) = self.shown_mut(session) else {
            return false;
        };
        let stroking = shown
            .tools
            .nudge
            .as_ref()
            .is_some_and(|n| n.stroke.is_some());
        if stroking {
            shown.cancel_nudge_stroke();
        }
        stroking
    }

    /// Drops the nudge on the view shown, and from the composer.
    pub fn reset_nudge(&mut self, session: SessionId) -> Result<(), Refusal> {
        let shown = self
            .shown_mut(session)
            .ok_or_else(|| Refusal::no_replica(session))?;
        shown.drop_nudge();
        self.unplace_nudge(session);
        self.changes.bump();
        Ok(())
    }

    /// Opens the composer with the nudge on the view shown: at the clip's
    /// moment when it is a review clip's paused frame, through the camera,
    /// about the parts it moved.
    pub fn comment_with_nudge(&mut self, session: SessionId) -> Result<(), Refusal> {
        if self.room.manual {
            return Err(Refusal::new(ErrorCode::BadRequest, MANUAL_ONLY));
        }
        let shown = self
            .shown(session)
            .ok_or_else(|| Refusal::no_replica(session))?;
        let (Some(nudge), Some(made)) = (
            shown.review_nudge(),
            shown.tools.nudge.as_ref().map(|n| n.made),
        ) else {
            return Err(self.refuse(session, NOTHING_NUDGED));
        };
        let camera = shown.scene().lock().camera();
        let moment = match made {
            Made::Frame { time, .. } => self
                .replica(session)
                .and_then(|r| r.panels.timeline.held.as_ref())
                .and_then(|held| match (&held.clip, held.revision) {
                    (ClipRef::Review(clip), Some(revision)) => Some(ClipMoment {
                        clip: *clip,
                        revision,
                        from: time,
                        to: None,
                    }),
                    _ => None,
                }),
            Made::Pose => None,
        };
        let parts = nudged_nodes(Some(&nudge));
        let target = match parts.as_slice() {
            [node] => ReviewTarget::Node { node: node.clone() },
            _ => ReviewTarget::Model,
        };
        let place = ReviewPlace {
            moment,
            camera: Some(camera),
            spot: None,
            parts,
            compare: None,
            nudge: Some(nudge),
        };
        self.open_placed(session, target, place)
    }

    /// Shows a comment's nudge on the view shown, where it is now, under
    /// Nudge.
    pub(crate) fn show_nudge(&mut self, session: SessionId, nudge: &ReviewNudge) {
        self.choose_look_tool(LookTool::Nudge);
        let Some(shown) = self.shown_mut(session) else {
            return;
        };
        let made = shown.clip_at().map_or(Made::Pose, |at| Made::Frame {
            held: at.held,
            frame: at.frame,
            time: at.time,
        });
        shown.put_review_nudge(made, nudge);
    }

    /// Takes the nudge out of the composer's place.
    fn unplace_nudge(&mut self, session: SessionId) -> bool {
        let Some(replica) = self.replica_mut(session) else {
            return false;
        };
        let Some(place) = &mut replica.panels.review.placing else {
            return false;
        };
        if place.nudge.take().is_none() {
            return false;
        }
        place.parts.clear();
        replica.changed();
        true
    }

    /// Keeps each view's nudge only while Nudge is the look tool, the view
    /// is the one shown with no compare, and it stays on the frame or pose
    /// it was made on at the same revision. A nudge on a version's view
    /// stays while that version is held.
    pub(crate) fn follow_nudge(&mut self) {
        let on = !self.room.manual && self.room.look == LookTool::Nudge;
        let handles = on && self.room.nudge.tool == NudgeTool::Move;
        let ring = on && self.room.nudge.tool == NudgeTool::Brush;
        let radius = self.room.nudge.brush;
        let sessions: Vec<SessionId> = self.replicas.keys().copied().collect();
        for session in sessions {
            let comparing = self.comparing_state(session).is_some();
            let holding = self.viewing(session).is_some();
            let Some(replica) = self.replica_mut(session) else {
                continue;
            };
            let mut dropped = replica.follow_own_nudge(on && !comparing && !holding);
            replica.set_nudge_handles(handles);
            if !ring {
                replica.ring_at(None, radius);
            }
            for (index, version) in replica.version_replicas_mut().enumerate() {
                // The held version comes first; compare's sides are never
                // nudged.
                let keep = on && !comparing && holding && index == 0;
                // Every view's nudge is followed, whatever came before.
                let gone = version.follow_own_nudge(keep);
                dropped = dropped.or(gone);
                version.set_nudge_handles(handles);
                if !ring {
                    version.ring_at(None, radius);
                }
            }
            let Some(why) = dropped else {
                continue;
            };
            let unplaced = self.unplace_nudge(session);
            if why == Dropped::Edited {
                self.notify(NoticeLevel::Info, Some(session), NUDGE_DROPPED_EDIT);
            } else if unplaced {
                self.notify(NoticeLevel::Info, Some(session), NUDGE_LEFT_COMMENT);
            }
            self.changes.bump();
        }
    }

    /// Nudge's bar, while it is the look tool.
    pub(crate) fn nudge_bar(&self) -> Option<NudgeBar> {
        if self.room.manual || self.room.look != LookTool::Nudge {
            return None;
        }
        let NudgeChoices { tool, brush } = self.room.nudge;
        let session = self.active();
        let shown = session.and_then(|s| self.shown(s));
        let comparing = session.is_some_and(|s| self.comparing_state(s).is_some());
        let nudging = shown.and_then(|s| s.tools.nudge.as_ref().filter(|n| n.nudged()));
        let status = match (nudging, shown) {
            _ if comparing => NUDGE_IN_COMPARE.to_owned(),
            (Some(nudging), _) => {
                let count = nudging.parts.iter().filter(|p| p.nudged()).count();
                let parts = if count == 1 {
                    "1 part".to_owned()
                } else {
                    format!("{count} parts")
                };
                let at = match nudging.made {
                    Made::Frame { time, .. } => format!("at {}", seconds(time)),
                    Made::Pose => "on this pose".to_owned(),
                };
                format!("Nudged {parts} {at}. The model is unchanged.")
            }
            (None, Some(shown)) if shown.clip_at().is_some_and(|at| at.playing) => {
                "Drag the art to pause here and nudge this frame.".to_owned()
            }
            (None, _) => match tool {
                NudgeTool::Brush => {
                    "Drag the art into the shape you want. [ and ] size the brush.".to_owned()
                }
                NudgeTool::Move => {
                    "Drag a part to move it; the corners scale it and the handle turns it."
                        .to_owned()
                }
            },
        };
        let button = |tab, label| TabButton {
            tab,
            label,
            enabled: true,
            active: tool == tab,
            count: 0,
            attention: false,
        };
        Some(NudgeBar {
            tools: vec![
                button(NudgeTool::Brush, "Brush"),
                button(NudgeTool::Move, "Move"),
            ],
            brush: (tool == NudgeTool::Brush).then_some(brush.round() as u32),
            status,
            nudged: nudging.is_some(),
            comment_title: "Open a comment here that carries this nudge for your agent",
        })
    }
}

/// The nodes a nudge moved, in order.
fn nudged_nodes(nudge: Option<&ReviewNudge>) -> Vec<NodeId> {
    nudge
        .iter()
        .flat_map(|n| &n.nodes)
        .map(|n| n.node.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brush_moves_its_centre_most_and_its_rim_not_at_all() {
        let vertices = [
            Vec2::ZERO,
            Vec2::new(5.0, 0.0),
            Vec2::new(10.0, 0.0),
            Vec2::new(20.0, 0.0),
        ];
        let weights = brush_weights(&vertices, Vec2::ZERO, 10.0);
        assert_eq!(weights[0], 1.0);
        assert!(weights[1] > 0.0 && weights[1] < 1.0);
        assert_eq!(&weights[2..], [0.0, 0.0]);
        let far = brush_weights(&vertices, Vec2::new(19.0, 40.0), 1.0);
        assert_eq!(far, [0.0, 0.0, 0.0, 1.0], "the nearest takes it all");
    }

    #[test]
    fn a_part_says_only_what_it_changed() {
        let mut part = Part::new("arm".parse().unwrap(), Transform::default());
        assert!(!part.nudged());
        part.offsets = vec![Vec2::ZERO, Vec2::new(0.0, 2.0)];
        part.rotate = 0.5;
        let wire = part.wire();
        assert_eq!(wire.offsets, [[0.0, 0.0], [0.0, 2.0]]);
        assert_eq!(
            (wire.translate, wire.rotate, wire.scale),
            (None, Some(0.5), None)
        );
        assert_eq!(part.moved(), [1]);
        let scratch = part.scratch().unwrap();
        assert!(scratch.translation.is_none() && scratch.scale.is_none());
    }
}
