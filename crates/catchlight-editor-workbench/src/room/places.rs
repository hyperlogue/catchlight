//! Comments that name where they are about: a moment or a span of a review
//! clip, the camera it was seen through, and a spot on the frame with the
//! parts under it. On Send each carries the frames the person saw, drawn
//! by the host: with a spot, framed close around it, and one whole frame
//! besides. "Show" on an agent's comment plays its place.

use catchlight_core::Vec2;
use catchlight_core::components::NodeIdx;
use catchlight_editor_protocol::{
    ClipMoment, Command, ErrorCode, NodeId, Reply, ResponseBody, ReviewPlace, ReviewSpot,
    ReviewTarget, SessionId, ThreadId,
};
use catchlight_editor_room::places::{self, FrameAsk};
use catchlight_editor_server::{Attachments, Editor, MAX_COMMENT_IMAGES};

use super::clips::ClipRef;
use super::view::{CompareLayout, Side};
use crate::panels::official::no_session;
use crate::replica::Replica;
use crate::scene::Spot;
use crate::workbench::{Refusal, Workbench};

pub use catchlight_editor_room::places::{NO_CLIP_HELD, PlaceChip, SHEET_FRAMES};

/// How far, in logical pixels, a press on a paused clip moves before it
/// draws a box rather than leaving a point.
const BOX_DRAG: f32 = 4.0;

/// Points a box samples for the parts under it, along each side.
const BOX_SAMPLES: usize = 5;

/// A press with Look on a paused review clip, until it is released: a
/// point where it stays, a box once it moves. In the viewport's logical
/// pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Spotting {
    from: Vec2,
    to: Vec2,
    moved: bool,
}

/// A spot the person left on a paused frame of a review clip. It belongs
/// to the composer that opens next at that clip and time; with no
/// composer holding it, playing, moving the playhead or another clip
/// drops it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LeftSpot {
    clip: u64,
    /// Seconds into the clip, and its frame's length.
    time: f32,
    step: f32,
    spot: ReviewSpot,
}

impl LeftSpot {
    /// Within half a frame of `time` on `clip`.
    fn at(&self, clip: u64, time: f32) -> bool {
        self.clip == clip && (time - self.time).abs() <= self.step / 2.0 + 1e-4
    }
}

impl Replica {
    /// The parts under the box from `a` to `b` on the frame shown, those
    /// at its middle first, then front to back over the rest of it.
    pub(crate) fn parts_in(&self, a: Vec2, b: Vec2) -> Vec<NodeId> {
        let (min, max) = (a.min(b), a.max(b));
        let mut parts = self.parts_at((min + max) * 0.5);
        let step = (max - min) / (BOX_SAMPLES - 1) as f32;
        for row in 0..BOX_SAMPLES {
            for column in 0..BOX_SAMPLES {
                let at = min + Vec2::new(step.x * column as f32, step.y * row as f32);
                for part in self.parts_at(at) {
                    if !parts.contains(&part) {
                        parts.push(part);
                    }
                }
            }
        }
        parts
    }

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
            parts: Vec::new(),
            compare: None,
            nudge: None,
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
        let mut place = self.place_now(session)?;
        let mut target = self.shown_target(session);
        if let Some(spot) = self.spot_left_here(session) {
            if spot.min != spot.max {
                target = ReviewTarget::Model;
            }
            place.spot = Some(spot);
        }
        self.open_placed(session, target, place)
    }

    /// The spot left on the frame shown, while the held review clip is
    /// within half a frame of where it was left.
    fn spot_left_here(&self, session: SessionId) -> Option<ReviewSpot> {
        let replica = self.replica(session)?;
        let timeline = &replica.panels.timeline;
        let ClipRef::Review(clip) = timeline.held.as_ref()?.clip else {
            return None;
        };
        let at = self.shown(session)?.clip_at()?;
        timeline
            .left
            .as_ref()
            .filter(|left| left.at(clip, at.time))
            .map(|left| left.spot.clone())
    }

    /// Drops the spot left once no composer holds it and the clip held
    /// plays, moves off its frame or is another.
    fn drop_spot_left_behind(&mut self, session: SessionId) {
        let Some(replica) = self.replica(session) else {
            return;
        };
        let Some(left) = &replica.panels.timeline.left else {
            return;
        };
        let composing = replica
            .panels
            .review
            .placing
            .as_ref()
            .and_then(|place| place.spot.as_ref())
            .is_some_and(|spot| *spot == left.spot);
        let still = match (&replica.panels.timeline.held, self.shown(session)) {
            (Some(held), Some(shown)) => {
                let at = shown.clip_at().filter(|at| at.held == held.held);
                held.clip == ClipRef::Review(left.clip)
                    && at.is_some_and(|at| !at.playing && left.at(left.clip, at.time))
            }
            _ => false,
        };
        if !composing
            && !still
            && let Some(replica) = self.replica_mut(session)
        {
            replica.panels_mut().timeline.left = None;
        }
    }

    /// A comment carrying the spot left was written: it is spent.
    pub(crate) fn spot_posted(&mut self, session: SessionId, spot: Option<&ReviewSpot>) {
        if let Some(replica) = self.replica_mut(session)
            && spot.is_some()
            && replica.panels.timeline.left.as_ref().map(|l| &l.spot) == spot
        {
            replica.panels_mut().timeline.left = None;
        }
    }

    pub(super) fn open_placed(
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
        state.reveal(crate::panels::review::DraftAt::Composer);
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

    /// A press with Look on a paused review clip starts a spot at
    /// `position`: a point if it is let go where it was pressed, a box if
    /// it is dragged. Whether it did: on a clip playing it does not.
    pub(crate) fn spot_press(&mut self, session: SessionId, position: Vec2) -> bool {
        if !self.holds_review_clip(session)
            || self.room.instrument != crate::room::Instrument::Clip
            || self.room.look != crate::room::LookTool::Look
        {
            return false;
        }
        let paused = self
            .shown(session)
            .and_then(Replica::clip_at)
            .is_some_and(|at| !at.playing);
        let Some(replica) = self.replica_mut(session).filter(|_| paused) else {
            return false;
        };
        replica.panels_mut().timeline.spotting = Some(Spotting {
            from: position,
            to: position,
            moved: false,
        });
        true
    }

    /// The pressed spot follows the pointer; past a few pixels it is a
    /// box, drawn as it is dragged. Whether a spot was pressed.
    pub(crate) fn spot_move(&mut self, session: SessionId, position: Vec2) -> bool {
        let Some(spotting) = self
            .replica_mut(session)
            .and_then(|r| r.panels_mut().timeline.spotting.as_mut())
        else {
            return false;
        };
        spotting.to = position;
        spotting.moved |= (position - spotting.from).length() >= BOX_DRAG;
        self.follow_spots();
        true
    }

    /// The pressed spot is let go at `position`: a point leaves a spot on
    /// the part under it, a box a spot round what it covers, and either
    /// opens the composer with it. A point on nothing selects nothing.
    /// `None` while no spot was pressed.
    pub(crate) fn spot_release(
        &mut self,
        session: SessionId,
        position: Vec2,
    ) -> Option<Result<(), Refusal>> {
        let mut spotting = self
            .replica_mut(session)?
            .panels_mut()
            .timeline
            .spotting
            .take()?;
        spotting.to = position;
        spotting.moved |= (position - spotting.from).length() >= BOX_DRAG;
        Some(self.leave_spot(session, spotting))
    }

    /// A press that was not let go leaves nothing, as Esc and losing the
    /// window do. Whether one was pressed.
    pub(crate) fn cancel_spot(&mut self, session: SessionId) -> bool {
        let pressed = self
            .replica_mut(session)
            .and_then(|r| r.panels_mut().timeline.spotting.take())
            .is_some();
        if pressed {
            self.follow_spots();
        }
        pressed
    }

    fn leave_spot(&mut self, session: SessionId, spotting: Spotting) -> Result<(), Refusal> {
        let shown = self.shown(session).ok_or_else(|| no_session(session))?;
        let at = shown
            .clip_at()
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, NO_CLIP_HELD))?;
        let spot = if spotting.moved {
            let (a, b) = (shown.world_at(spotting.from), shown.world_at(spotting.to));
            ReviewSpot {
                min: a.min(b).into(),
                max: a.max(b).into(),
                parts: shown.parts_in(a, b),
            }
        } else {
            let world = shown.world_at(spotting.from);
            places::spot_at(world.into(), shown.parts_at(world))
        };
        let mut place = self.place_now(session)?;
        let left = |spot: &ReviewSpot| {
            let replica = self.replica(session)?;
            let held = replica.panels.timeline.held.as_ref()?;
            let ClipRef::Review(clip) = held.clip else {
                return None;
            };
            Some(LeftSpot {
                clip,
                time: at.time,
                step: held.played.clip.timestep,
                spot: spot.clone(),
            })
        };
        if !spot.parts.is_empty() || spotting.moved {
            let left = left(&spot);
            if let Some(replica) = self.replica_mut(session) {
                replica.panels_mut().timeline.left = left;
            }
        }
        if spotting.moved {
            // A box is about a place rather than one part: the comment is on
            // the whole model, its spot keeping the parts under it. The
            // selection stays, whose outline would read as a second box.
            place.spot = Some(spot);
            return self.open_placed(session, ReviewTarget::Model, place);
        }
        let Some(front) = spot.parts.first().cloned() else {
            self.follow_spots();
            return self.select_shown(session, None);
        };
        place.spot = Some(spot);
        if let Some(shown) = self.shown_mut(session) {
            shown.set_selection(Some(front.clone()));
        }
        self.open_placed(session, ReviewTarget::Node { node: front }, place)
    }

    /// Plays the place a comment names: its clip, paused at its moment or
    /// looping its span, through its camera, with its spot drawn; and
    /// opens its thread. One naming a version to compare opens Compare
    /// first, that version as A against the comment's own, or Live, as B,
    /// so the clip plays on both at one time. One carrying a nudge puts it
    /// back on its frame, or on the thread's pose, under Nudge.
    pub fn show_place(
        &mut self,
        session: SessionId,
        thread: ThreadId,
        comment: u64,
    ) -> Result<(), Refusal> {
        let (place, version) = self
            .review_of(session)
            .threads
            .iter()
            .find(|t| t.thread == thread)
            .and_then(|t| t.comments.iter().find(|c| c.comment == comment))
            .and_then(|c| Some((c.place.clone()?, c.version)))
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, places::NO_PLACE))?;
        if let Some(compare) = place.compare
            && !self.room.manual
        {
            let a = Side::Version(compare);
            let b = version.map_or(Side::Live, Side::Version);
            if a != b {
                if let Some(camera) = place.camera
                    && let Some(shown) = self.shown_mut(session)
                {
                    // Before the compare starts, so the sides open on it.
                    shown.set_camera(camera);
                }
                let layout = self
                    .comparing_state(session)
                    .map_or_else(CompareLayout::default, |c| c.layout);
                self.compare(session, a, b, layout)?;
            }
        }
        if let Some(nudge) = &place.nudge
            && place.compare.is_none()
            && !self.room.manual
        {
            if place.moment.is_some() {
                self.play_place(session, &place)?;
            } else {
                self.restore_thread_pose(session, thread)?;
                if let Some(camera) = place.camera {
                    self.put_view_camera(session, camera);
                }
            }
            self.show_nudge(session, nudge);
        } else {
            self.play_place(session, &place)?;
        }
        self.focus_thread(session, Some(thread))
    }

    /// Holds the clip `place` names, paused at its moment or looping its
    /// span, through its camera; only the camera for a place with no
    /// moment.
    pub(crate) fn play_place(
        &mut self,
        session: SessionId,
        place: &ReviewPlace,
    ) -> Result<(), Refusal> {
        if let Some(moment) = place.moment {
            if !self
                .review_clips(session)
                .iter()
                .any(|c| c.clip == moment.clip)
            {
                return Err(self.refuse(session, places::CLIP_REMOVED));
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
            self.room.instrument = crate::room::Instrument::Clip;
        } else if place.compare.is_none() {
            return Err(Refusal::new(ErrorCode::BadRequest, places::NO_MOMENT));
        }
        if let Some(camera) = place.camera {
            self.put_view_camera(session, camera);
        }
        Ok(())
    }

    /// The spots to draw on every view the held clip plays on: the one
    /// being pressed; the one left, and the composer's, on their own
    /// moment alone; and those of the thread being read, on its clip or a
    /// replay of it, at its moment or inside its span. A spot left that no
    /// composer holds is dropped once the clip plays, moves or changes.
    pub(crate) fn follow_spots(&mut self) {
        let sessions: Vec<SessionId> = self.replicas.keys().copied().collect();
        for session in sessions {
            self.drop_spot_left_behind(session);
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
            let drawn = |spot: &ReviewSpot, at: Option<[f32; 2]>| Spot {
                corners: [Vec2::from(spot.min), Vec2::from(spot.max)],
                at,
            };
            let mut spots: Vec<Spot> = Vec::new();
            if let Some(held) = held {
                let review = &replica.panels.review;
                let timeline = &replica.panels.timeline;
                if let Some(spotting) = timeline.spotting
                    && spotting.moved
                    && let Some(shown) = self.shown(session)
                {
                    let (a, b) = (shown.world_at(spotting.from), shown.world_at(spotting.to));
                    spots.push(Spot {
                        corners: [a.min(b), a.max(b)],
                        at: None,
                    });
                }
                let left = timeline.left.as_ref().filter(|left| left.clip == held);
                if let Some(left) = left {
                    spots.push(drawn(&left.spot, Some([left.time; 2])));
                }
                if let Some(place) = &review.placing
                    && let Some(spot) = &place.spot
                    && left.is_none_or(|left| left.spot != *spot)
                    && let Some(moment) = place.moment.filter(|m| m.clip == held)
                {
                    spots.push(drawn(spot, moment.to.is_none().then_some([moment.from; 2])));
                }
                if let Some(focused) = review.focused {
                    let clips = self.review_clips(session);
                    let origin = places::replayed_from(&clips, held);
                    let read = self.review_of(session);
                    if let Some(thread) = read.threads.iter().find(|t| t.thread == focused) {
                        spots.extend(
                            thread
                                .comments
                                .iter()
                                .filter_map(|c| c.place.as_ref())
                                .filter_map(|p| Some((p.moment?, p.spot.as_ref()?)))
                                .filter(|(m, _)| places::replayed_from(&clips, m.clip) == origin)
                                .map(|(m, spot)| {
                                    drawn(spot, Some([m.from, m.to.unwrap_or(m.from)]))
                                }),
                        );
                    }
                }
            }
            let marks = self.check_boxes(session);
            let mut scenes = self.held_scenes(session);
            if let Some(shown) = self.shown(session)
                && !scenes.iter().any(|scene| scene.same(shown.scene()))
            {
                scenes.push(shown.scene().clone());
            }
            let shown = self.shown(session).map(|shown| shown.scene().clone());
            let mut stale = false;
            for scene in &scenes {
                // The checks' boxes are the view shown's alone.
                let marks = if shown.as_ref().is_some_and(|s| s.same(scene)) {
                    marks.clone()
                } else {
                    Vec::new()
                };
                let changed = {
                    let held = scene.lock();
                    held.kept_spots() != spots.as_slice() || held.marks() != marks.as_slice()
                };
                if changed {
                    let spots = spots.clone();
                    scene.change(|scene| {
                        scene.set_spots(spots);
                        scene.set_marks(marks);
                    });
                    stale = true;
                }
            }
            if let Some(live) = self.replica(session).map(|r| r.scene().clone())
                && !scenes.iter().any(|scene| scene.same(&live))
                && !live.lock().kept_spots().is_empty()
            {
                live.change(|scene| scene.set_spots(Vec::new()));
                stale = true;
            }
            if stale {
                self.changes.bump();
            }
        }
    }

    /// A chip naming where `place` is, with `names` for the parts under
    /// its spot and the version it is compared with.
    pub(crate) fn place_chip(
        &self,
        session: SessionId,
        place: &ReviewPlace,
        agent: bool,
        name: impl Fn(&NodeId) -> String,
    ) -> Option<PlaceChip> {
        let list = self.versions_of(session);
        let review = self.review_of(session);
        let clips = self.review_clips(session);
        places::chip(&self.room_facts(&list, &review, &clips), place, agent, name)
    }

    /// The frames Send draws: one for each unsent comment at a moment, a
    /// review sheet for each at a span, and a nudge beside its frame.
    pub(crate) fn frames_to_send(&self, session: SessionId) -> Vec<FrameAsk> {
        let viewport = self
            .shown(session)
            .map_or([0, 0], |shown| shown.scene().lock().viewport());
        let list = self.versions_of(session);
        let review = self.review_of(session);
        let clips = self.review_clips(session);
        places::frames_to_send(
            &self.room_facts(&list, &review, &clips),
            viewport,
            MAX_COMMENT_IMAGES,
        )
    }
}

/// Draws each ask's frames and attaches them to its comment, on a job
/// thread. What could not be attached, said for a notice.
pub(crate) fn attach_frames(host: &Editor, session: SessionId, asks: Vec<FrameAsk>) -> Vec<String> {
    asks.into_iter()
        .filter_map(|ask| {
            attach_frame(host, session, &ask)
                .err()
                .map(|why| ask.problem(&why))
        })
        .collect()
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
    let mut pngs = Vec::new();
    for draw in ask.draws(session) {
        let drawn = match draw.fallback {
            None => call(host, draw.command, Attachments::none()),
            Some(fallback) => call(host, draw.command, Attachments::none())
                .or_else(|_| call(host, fallback, Attachments::none())),
        };
        pngs.push(
            drawn?
                .1
                .ok_or_else(|| "the host drew no picture".to_owned())?,
        );
    }
    let mut images = Vec::new();
    for png in pngs {
        let mut image = Attachments::none();
        image.insert("image", png);
        match call(host, Command::ReviewImageAdd { session }, image)?.0 {
            ResponseBody::ReviewImage { image } => images.push(image.image),
            _ => return Err("the host did not hold the picture".to_owned()),
        }
    }
    call(
        host,
        Command::ReviewCommentEdit {
            session,
            thread: ask.thread,
            comment: ask.comment,
            body: ask.body.clone(),
            images,
        },
        Attachments::none(),
    )
    .map(drop)
}
