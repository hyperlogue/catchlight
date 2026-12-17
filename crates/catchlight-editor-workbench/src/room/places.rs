//! Comments that name where they are about: a moment or a span of a review
//! clip, the camera it was seen through, and a spot on the frame with the
//! parts under it. On Send each carries the frames the person saw, drawn
//! by the host, and "Show" on an agent's comment plays its place.

use catchlight_core::Vec2;
use catchlight_core::components::NodeIdx;
use catchlight_editor_protocol::{
    Camera, ClipFrames, ClipMoment, Command, ErrorCode, NodeId, Reply, ResponseBody, ReviewPlace,
    ReviewSpot, ReviewTarget, SessionId, ThreadId, ThreadStatus,
};
use catchlight_editor_server::{Attachments, Editor, MAX_COMMENT_IMAGES};

use super::clips::{ClipRef, seconds, span_text};
use crate::panels::official::no_session;
use crate::panels::review::is_unsent;
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

/// A review sheet of a span draws this many frames.
pub const SHEET_FRAMES: u32 = 8;
const SHEET_COLUMNS: u32 = 4;
/// The longer side of a moment's frame, and of each frame of a sheet, in
/// pixels.
const FRAME_SIDE: f32 = 768.0;
const CELL_SIDE: f32 = 384.0;

/// Why a comment cannot be made at the playhead.
pub const NO_CLIP_HELD: &str = "Play a review clip to comment on a moment of it.";

/// Where a comment is about, as a chip on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceChip {
    /// As in "Hair in motion · 1.20–1.80 s · spot on Fringe".
    pub label: String,
    pub title: &'static str,
    /// "Show" on an agent's comment, which plays its place.
    pub show: Option<&'static str>,
}

/// One frame or sheet to draw for a comment on Send.
#[derive(Debug, Clone)]
pub(crate) struct FrameAsk {
    thread: ThreadId,
    comment: u64,
    body: String,
    clip: u64,
    from: f32,
    to: Option<f32>,
    revision: u64,
    version: Option<u64>,
    camera: Option<Camera>,
    size: [u32; 2],
}

impl Replica {
    /// The parts under `world` on the frame shown, front to back.
    pub(crate) fn parts_at(&self, world: Vec2) -> Vec<NodeId> {
        let scene = self.scene().lock();
        let view = scene.view();
        catchlight_editor_core::picking::pick_all(view.model(), view.puppet(), world)
            .into_iter()
            .filter_map(|hit| view.puppet().node_id(NodeIdx(hit)).cloned())
            .collect()
    }
}

/// The size of a frame `side` pixels along its longer side, shaped as the
/// viewport is.
fn frame_size(viewport: [u32; 2], side: f32) -> [u32; 2] {
    let [w, h] = viewport;
    let aspect = if w > 0 && h > 0 {
        (w as f32 / h as f32).clamp(0.5, 2.0)
    } else {
        1.0
    };
    if aspect >= 1.0 {
        [side as u32, (side / aspect).round() as u32]
    } else {
        [(side * aspect).round() as u32, side as u32]
    }
}

impl Workbench {
    /// Where the timeline is now on the held review clip: its moment, or
    /// the span chosen, and the camera the view looks through.
    fn place_now(&self, session: SessionId) -> Result<ReviewPlace, Refusal> {
        let replica = self.replica(session).ok_or_else(|| no_session(session))?;
        let state = &replica.panels.timeline;
        let held = state
            .held
            .as_ref()
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, NO_CLIP_HELD))?;
        let (ClipRef::Review(clip), Some(revision)) = (&held.clip, held.revision) else {
            return Err(Refusal::new(ErrorCode::BadRequest, NO_CLIP_HELD));
        };
        let shown = self.shown(session).ok_or_else(|| no_session(session))?;
        let at = shown
            .clip_at()
            .filter(|at| at.held == held.held)
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, NO_CLIP_HELD))?;
        let (from, to) = match state.span {
            Some((from, to)) => (from, Some(to)),
            None => (at.time, None),
        };
        Ok(ReviewPlace {
            moment: Some(ClipMoment {
                clip: *clip,
                revision,
                from,
                to,
            }),
            camera: Some(shown.scene().lock().camera()),
            spot: None,
            compare: None,
        })
    }

    /// A review clip is held on the shown view.
    pub(crate) fn holds_review_clip(&self, session: SessionId) -> bool {
        self.replica(session)
            .and_then(|r| r.panels.timeline.held.as_ref())
            .is_some_and(|held| matches!(held.clip, ClipRef::Review(_)))
    }

    /// Opens the composer at the playhead, or on the span chosen, with the
    /// camera the view looks through; a moment pauses there, a span loops
    /// while the comment is written. Aimed at the selection, or the model.
    pub fn comment_at_playhead(&mut self, session: SessionId) -> Result<(), Refusal> {
        // Paused first, so the moment is the frame the person then sees.
        let spanned = self
            .replica(session)
            .is_some_and(|r| r.panels.timeline.span.is_some());
        if !spanned
            && self.holds_review_clip(session)
            && self
                .shown(session)
                .and_then(Replica::clip_at)
                .is_some_and(|at| at.playing)
        {
            self.pause_clip(session)?;
        }
        let place = self.place_now(session)?;
        let target = self.shown_target(session);
        self.open_placed(session, target, place)
    }

    fn open_placed(
        &mut self,
        session: SessionId,
        target: ReviewTarget,
        place: ReviewPlace,
    ) -> Result<(), Refusal> {
        self.compose(session, Some(target))?;
        let state = &mut self
            .replica_mut(session)
            .ok_or_else(|| no_session(session))?
            .panels_mut()
            .review;
        state.placing = Some(place);
        self.follow_spots();
        Ok(())
    }

    /// What a comment written now is about: the node selected on the view
    /// shown, or the whole model.
    pub(crate) fn shown_target(&self, session: SessionId) -> ReviewTarget {
        self.shown(session)
            .and_then(|shown| {
                let node = shown.selection()?;
                shown.model().node(node)?;
                Some(ReviewTarget::Node { node: node.clone() })
            })
            .unwrap_or(ReviewTarget::Model)
    }

    /// A press with Look at `world` on a paused review clip leaves a spot
    /// there with the parts under it, and opens the composer with it.
    /// Whether it did: a press on nothing, or on a clip playing, is not a
    /// spot.
    pub(crate) fn spot_press(
        &mut self,
        session: SessionId,
        position: Vec2,
    ) -> Result<bool, Refusal> {
        if !self.holds_review_clip(session)
            || self.room.instrument != crate::room::Instrument::Clip
            || self.room.look != crate::room::LookTool::Look
        {
            return Ok(false);
        }
        let Some(shown) = self.shown(session) else {
            return Ok(false);
        };
        if shown.clip_at().is_none_or(|at| at.playing) {
            return Ok(false);
        }
        let world = shown.world_at(position);
        let parts = shown.parts_at(world);
        let Some(front) = parts.first().cloned() else {
            return Ok(false);
        };
        let mut place = self.place_now(session)?;
        place.spot = Some(ReviewSpot {
            min: world.into(),
            max: world.into(),
            parts,
        });
        if let Some(shown) = self.shown_mut(session) {
            shown.set_selection(Some(front.clone()));
        }
        self.open_placed(session, ReviewTarget::Node { node: front }, place)?;
        Ok(true)
    }

    /// Plays the place a comment names: its clip, paused at its moment or
    /// looping its span, through its camera, with its spot drawn; and
    /// opens its thread.
    pub fn show_place(
        &mut self,
        session: SessionId,
        thread: ThreadId,
        comment: u64,
    ) -> Result<(), Refusal> {
        let place = self
            .review_of(session)
            .threads
            .iter()
            .find(|t| t.thread == thread)
            .and_then(|t| t.comments.iter().find(|c| c.comment == comment))
            .and_then(|c| c.place.clone())
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, "That comment names no place."))?;
        let Some(moment) = place.moment else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "That comment names no moment of a clip.",
            ));
        };
        if !self
            .review_clips(session)
            .iter()
            .any(|c| c.clip == moment.clip)
        {
            return Err(self.refuse(session, "The clip that comment is about was removed."));
        }
        let holding = self
            .replica(session)
            .and_then(|r| r.panels.timeline.held.as_ref())
            .is_some_and(|held| held.clip == ClipRef::Review(moment.clip));
        if !holding {
            self.hold_clip(session, ClipRef::Review(moment.clip))?;
        }
        match moment.to {
            Some(to) => self.loop_span(session, moment.from, to)?,
            None => {
                self.clear_span(session)?;
                self.pause_clip(session)?;
                self.seek_clip(session, moment.from)?;
            }
        }
        if let Some(camera) = place.camera
            && let Some(shown) = self.shown_mut(session)
        {
            shown.set_camera(camera);
        }
        self.room.instrument = crate::room::Instrument::Clip;
        self.focus_thread(session, Some(thread))
    }

    /// The spots to draw: the one the composer holds, and those of the
    /// thread being read on the clip held.
    pub(crate) fn follow_spots(&mut self) {
        let sessions: Vec<SessionId> = self.replicas.keys().copied().collect();
        for session in sessions {
            let Some(replica) = self.replica(session) else {
                continue;
            };
            let held = replica
                .panels
                .timeline
                .held
                .as_ref()
                .and_then(|h| match h.clip {
                    ClipRef::Review(clip) => Some(clip),
                    ClipRef::Animation(_) => None,
                });
            let mut spots: Vec<Vec2> = Vec::new();
            if let Some(held) = held {
                let review = &replica.panels.review;
                if let Some(place) = &review.placing
                    && let Some(spot) = &place.spot
                {
                    spots.push(Vec2::from(spot.min));
                }
                if let Some(focused) = review.focused {
                    let read = self.review_of(session);
                    if let Some(thread) = read.threads.iter().find(|t| t.thread == focused) {
                        spots.extend(
                            thread
                                .comments
                                .iter()
                                .filter_map(|c| c.place.as_ref())
                                .filter(|p| p.moment.is_some_and(|m| m.clip == held))
                                .filter_map(|p| p.spot.as_ref())
                                .map(|spot| Vec2::from(spot.min)),
                        );
                    }
                }
            }
            if let Some(shown) = self.shown(session) {
                let scene = shown.scene();
                if scene.lock().spots() != spots.as_slice() {
                    scene.change(|scene| scene.set_spots(spots));
                    self.changes.bump();
                }
            }
        }
    }

    /// A chip naming where `place` is, with `names` for the parts under
    /// its spot.
    pub(crate) fn place_chip(
        &self,
        session: SessionId,
        place: &ReviewPlace,
        agent: bool,
        name: impl Fn(&NodeId) -> String,
    ) -> Option<PlaceChip> {
        let moment = place.moment?;
        let clips = self.review_clips(session);
        let title = clips
            .iter()
            .find(|c| c.clip == moment.clip)
            .map_or_else(|| "A removed clip".to_owned(), |c| c.title.clone());
        let when = match moment.to {
            Some(to) => span_text(moment.from, to),
            None => seconds(moment.from),
        };
        let mut label = format!("{title} · {when}");
        if let Some(spot) = &place.spot {
            let parts: Vec<String> = spot.parts.iter().take(2).map(&name).collect();
            if parts.is_empty() {
                label.push_str(" · spot");
            } else {
                label.push_str(&format!(" · spot on {}", parts.join(", ")));
            }
        }
        Some(PlaceChip {
            label,
            title: "Play this place in the clip",
            show: agent.then_some("Show"),
        })
    }

    /// The frames Send draws: one for each unsent comment at a moment, a
    /// review sheet for each at a span.
    pub(crate) fn frames_to_send(&self, session: SessionId) -> Vec<FrameAsk> {
        let viewport = self
            .shown(session)
            .map_or([0, 0], |shown| shown.scene().lock().viewport());
        let review = self.review_of(session);
        let mut asks = Vec::new();
        for thread in review
            .threads
            .iter()
            .filter(|t| t.status == ThreadStatus::Open)
        {
            for comment in thread.comments.iter().filter(|c| is_unsent(c)) {
                let Some(place) = &comment.place else {
                    continue;
                };
                let Some(moment) = place.moment else {
                    continue;
                };
                if comment.images.len() >= MAX_COMMENT_IMAGES {
                    continue;
                }
                asks.push(FrameAsk {
                    thread: thread.thread,
                    comment: comment.comment,
                    body: comment.body.clone(),
                    clip: moment.clip,
                    from: moment.from,
                    to: moment.to,
                    revision: comment.rev,
                    version: comment.version,
                    camera: place.camera,
                    size: frame_size(
                        viewport,
                        if moment.to.is_some() {
                            CELL_SIDE
                        } else {
                            FRAME_SIDE
                        },
                    ),
                });
            }
        }
        asks
    }
}

/// Draws each ask's frames and attaches them to its comment, on a job
/// thread. What could not be attached, said for a notice.
pub(crate) fn attach_frames(host: &Editor, session: SessionId, asks: Vec<FrameAsk>) -> Vec<String> {
    let mut problems = Vec::new();
    for ask in asks {
        if let Err(why) = attach_frame(host, session, &ask) {
            problems.push(format!(
                "The frames for your comment at {} could not be attached: {why}",
                ask.to
                    .map_or_else(|| seconds(ask.from), |to| span_text(ask.from, to))
            ));
        }
    }
    problems
}

fn call(
    host: &Editor,
    command: Command,
    attachments: Attachments,
) -> Result<(ResponseBody, Option<Vec<u8>>), String> {
    let (reply, payload) = host.handle_with(crate::host::by_person(0, command), attachments);
    match reply {
        Reply::Ok { body, .. } => Ok((body, payload.map(|p| p.bytes))),
        Reply::Err { message, .. } => Err(message),
        Reply::Event(_) => Err("the host answered with an event".to_owned()),
    }
}

fn attach_frame(host: &Editor, session: SessionId, ask: &FrameAsk) -> Result<(), String> {
    let frames = match ask.to {
        None => ClipFrames::At { time: ask.from },
        Some(to) => ClipFrames::Span {
            from: Some(ask.from),
            to: Some(to),
            count: SHEET_FRAMES,
        },
    };
    let render = |revision: Option<u64>| Command::ClipRender {
        session,
        clip: Some(ask.clip),
        animation: None,
        frames: frames.clone(),
        version: ask.version,
        revision,
        camera: ask.camera,
        size: Some(ask.size),
        columns: ask.to.map(|_| SHEET_COLUMNS),
        transparent: false,
    };
    // A comment on a version names it; one on the live model, its revision,
    // drawn live once the history no longer keeps it.
    let drawn = match ask.version {
        Some(_) => call(host, render(None), Attachments::none()),
        None => call(host, render(Some(ask.revision)), Attachments::none())
            .or_else(|_| call(host, render(None), Attachments::none())),
    };
    let png = drawn?.1.ok_or("the host drew no picture")?;
    let mut image = Attachments::none();
    image.insert("image", png);
    let held = match call(host, Command::ReviewImageAdd { session }, image)?.0 {
        ResponseBody::ReviewImage { image } => image.image,
        _ => return Err("the host did not hold the picture".to_owned()),
    };
    call(
        host,
        Command::ReviewCommentEdit {
            session,
            thread: ask.thread,
            comment: ask.comment,
            body: ask.body.clone(),
            images: vec![held],
        },
        Attachments::none(),
    )
    .map(drop)
}
