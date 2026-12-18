//! Comments that name where they are about: a moment or a span of a review
//! clip, the camera it was seen through, and a spot on the frame with the
//! parts under it. On Send each carries the frames the person saw, drawn
//! by the host: with a spot, framed close around it, and one whole frame
//! besides. "Show" on an agent's comment plays its place.

use catchlight_core::Vec2;
use catchlight_core::components::NodeIdx;
use catchlight_editor_protocol::{
    Camera, ClipFrames, ClipMoment, Command, ErrorCode, NodeId, Reply, ResponseBody, ReviewPlace,
    ReviewSpot, ReviewTarget, SessionId, ThreadId, ThreadStatus,
};
use catchlight_editor_server::{Attachments, Editor, MAX_COMMENT_IMAGES};

use super::clips::{ClipRef, seconds, span_text};
use super::view::{CompareLayout, Side};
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
/// A spot's frames show a view this many times as tall and as wide as its
/// region, so the region fills about a third of each.
const SPOT_FILLS: f32 = 3.0;
/// A point's region, as a share of the height of the view it was left on.
const POINT_REGION: f32 = 1.0 / 8.0;
/// The least a box's region is, as that share, so a sliver is not blown up
/// past what the frame can draw.
const LEAST_REGION: f32 = 1.0 / 16.0;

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
    /// `None` for a nudge made at the thread's pose.
    moment: Option<ClipMoment>,
    /// Drawn beside the frame it was made on, in place of that frame.
    nudged: bool,
    revision: u64,
    version: Option<u64>,
    camera: Option<Camera>,
    size: [u32; 2],
    /// The view close around the comment's spot, which its frames take;
    /// one whole frame through `camera` goes with them.
    close: Option<Camera>,
    /// The whole frame's size.
    whole: [u32; 2],
    /// Pictures the comment can still take.
    room: usize,
}

/// The view that frames `spot` so its region fills about a third of a
/// frame shaped `size`, from `seen`, the view it was left on. `None` for a
/// point left on no known view.
fn spot_camera(spot: &ReviewSpot, seen: Option<Camera>, size: [u32; 2]) -> Option<Camera> {
    let aspect = if size[0] > 0 && size[1] > 0 {
        size[0] as f32 / size[1] as f32
    } else {
        1.0
    };
    let (width, height) = (spot.max[0] - spot.min[0], spot.max[1] - spot.min[1]);
    let point = width <= f32::EPSILON && height <= f32::EPSILON;
    let region = match (point, seen) {
        (true, Some(seen)) => seen.height * POINT_REGION,
        (true, None) => return None,
        (false, seen) => {
            let least = seen.map_or(0.0, |seen| seen.height * LEAST_REGION);
            height.max(width / aspect).max(least)
        }
    };
    (region.is_finite() && region > 0.0).then(|| Camera {
        center: [
            (spot.min[0] + spot.max[0]) / 2.0,
            (spot.min[1] + spot.max[1]) / 2.0,
        ],
        height: region * SPOT_FILLS,
    })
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
        let place = self.place_now(session)?;
        let target = self.shown_target(session);
        self.open_placed(session, target, place)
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
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, "That comment names no place."))?;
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
            self.room.instrument = crate::room::Instrument::Clip;
        } else if place.compare.is_none() {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "That comment names no moment of a clip.",
            ));
        }
        if let Some(camera) = place.camera {
            self.put_view_camera(session, camera);
        }
        Ok(())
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
            let marks = self.check_boxes(session);
            if let Some(shown) = self.shown(session) {
                let scene = shown.scene();
                let (stale_spots, stale_marks) = {
                    let scene = scene.lock();
                    (
                        scene.spots() != spots.as_slice(),
                        scene.marks() != marks.as_slice(),
                    )
                };
                if stale_spots || stale_marks {
                    scene.change(|scene| {
                        scene.set_spots(spots);
                        scene.set_marks(marks);
                    });
                    self.changes.bump();
                }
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
        // The compared version leads, so a narrow chip cuts the clip's
        // name rather than it.
        let mut label = place
            .compare
            .map_or_else(String::new, |compare| format!("Beside v{compare}"));
        if let Some(moment) = place.moment {
            let clips = self.review_clips(session);
            let title = clips
                .iter()
                .find(|c| c.clip == moment.clip)
                .map_or_else(|| "A removed clip".to_owned(), |c| c.title.clone());
            let when = match moment.to {
                Some(to) => span_text(moment.from, to),
                None => seconds(moment.from),
            };
            if !label.is_empty() {
                label.push_str(" · ");
            }
            label.push_str(&format!("{title} · {when}"));
        }
        if let Some(nudge) = &place.nudge {
            let said = match nudge.nodes.as_slice() {
                [one] => format!("nudged {}", name(&one.node)),
                many => format!("nudged {} parts", many.len()),
            };
            if label.is_empty() {
                label = format!("N{}", &said[1..]);
            } else {
                label.push_str(&format!(" · {said}"));
            }
        }
        if label.is_empty() {
            return None;
        }
        // A nudge's parts are the ones it nudged, named already.
        let spot = place.spot.as_ref().filter(|_| place.nudge.is_none());
        if let Some(spot) = spot {
            let parts: Vec<String> = spot.parts.iter().take(2).map(&name).collect();
            if parts.is_empty() {
                label.push_str(" · spot");
            } else {
                label.push_str(&format!(" · spot on {}", parts.join(", ")));
            }
        } else if !place.parts.is_empty() && place.nudge.is_none() {
            let parts: Vec<String> = place.parts.iter().take(2).map(&name).collect();
            label.push_str(&format!(" · on {}", parts.join(", ")));
        }
        Some(PlaceChip {
            label,
            title: if place.compare.is_some() {
                "Play this place on both versions, side by side"
            } else if place.nudge.is_some() {
                "Show this nudge where it was made"
            } else {
                "Play this place in the clip"
            },
            // A nudge shows again for whoever made it.
            show: (agent || place.nudge.is_some()).then_some("Show"),
        })
    }

    /// The frames Send draws: one for each unsent comment at a moment, a
    /// review sheet for each at a span, and a nudge beside its frame.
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
                let nudged = place.nudge.is_some();
                if place.moment.is_none() && !nudged {
                    continue;
                }
                let room = MAX_COMMENT_IMAGES.saturating_sub(comment.images.len());
                if room == 0 {
                    continue;
                }
                let span = place.moment.is_some_and(|m| m.to.is_some());
                let size = frame_size(
                    viewport,
                    if span && !nudged {
                        CELL_SIDE
                    } else {
                        FRAME_SIDE
                    },
                );
                asks.push(FrameAsk {
                    thread: thread.thread,
                    comment: comment.comment,
                    body: comment.body.clone(),
                    moment: place.moment,
                    nudged,
                    revision: comment.rev,
                    version: comment.version,
                    camera: place.camera,
                    size,
                    close: place
                        .spot
                        .as_ref()
                        .filter(|_| !nudged)
                        .and_then(|spot| spot_camera(spot, place.camera, size)),
                    whole: frame_size(viewport, FRAME_SIDE),
                    room,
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
            let at = ask.moment.map_or_else(
                || "the pose".to_owned(),
                |m| {
                    m.to.map_or_else(|| seconds(m.from), |to| span_text(m.from, to))
                },
            );
            let what = if ask.nudged { "nudge" } else { "frames" };
            problems.push(format!(
                "The {what} for your comment at {at} could not be attached: {why}"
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

/// Draws `frames` of the comment's clip through `camera` at `size`.
fn draw(
    host: &Editor,
    session: SessionId,
    ask: &FrameAsk,
    clip: u64,
    frames: &ClipFrames,
    camera: Option<Camera>,
    size: [u32; 2],
) -> Result<Vec<u8>, String> {
    let render = |revision: Option<u64>| Command::ClipRender {
        session,
        clip: Some(clip),
        animation: None,
        frames: frames.clone(),
        version: ask.version,
        revision,
        camera,
        size: Some(size),
        columns: matches!(frames, ClipFrames::Span { .. }).then_some(SHEET_COLUMNS),
        transparent: false,
        clip_revision: None,
        focus: None,
        still: false,
        labels: false,
    };
    // A comment on a version names it; one on the live model, its revision,
    // drawn live once the history no longer keeps it.
    let drawn = match ask.version {
        Some(_) => call(host, render(None), Attachments::none()),
        None => call(host, render(Some(ask.revision)), Attachments::none())
            .or_else(|_| call(host, render(None), Attachments::none())),
    };
    drawn?
        .1
        .ok_or_else(|| "the host drew no picture".to_owned())
}

/// The nudge drawn beside the frame it was made on, through the
/// comment's camera.
fn draw_nudge(host: &Editor, session: SessionId, ask: &FrameAsk) -> Result<Vec<u8>, String> {
    let command = Command::ReviewNudgeRender {
        session,
        thread: ask.thread,
        comment: Some(ask.comment),
        camera: None,
        size: Some(ask.size),
    };
    call(host, command, Attachments::none())?
        .1
        .ok_or_else(|| "the host drew no picture".to_owned())
}

fn attach_frame(host: &Editor, session: SessionId, ask: &FrameAsk) -> Result<(), String> {
    let pngs = match ask.moment {
        _ if ask.nudged => vec![draw_nudge(host, session, ask)?],
        None => return Ok(()),
        Some(moment) => {
            let frames = match moment.to {
                None => ClipFrames::At { time: moment.from },
                Some(to) => ClipFrames::Span {
                    from: Some(moment.from),
                    to: Some(to),
                    count: SHEET_FRAMES,
                },
            };
            let mut pngs = vec![draw(
                host,
                session,
                ask,
                moment.clip,
                &frames,
                ask.close.or(ask.camera),
                ask.size,
            )?];
            if ask.close.is_some() && ask.room > 1 {
                let whole = ClipFrames::At { time: moment.from };
                pngs.push(draw(
                    host,
                    session,
                    ask,
                    moment.clip,
                    &whole,
                    ask.camera,
                    ask.whole,
                )?);
            }
            pngs
        }
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    fn spot(min: [f32; 2], max: [f32; 2]) -> ReviewSpot {
        ReviewSpot {
            min,
            max,
            parts: Vec::new(),
        }
    }

    const SEEN: Camera = Camera {
        center: [0.0, 1000.0],
        height: 2000.0,
    };

    #[test]
    fn a_spots_region_fills_a_third_of_its_frame() {
        let close =
            spot_camera(&spot([90.0, 500.0], [110.0, 700.0]), Some(SEEN), [800, 600]).unwrap();
        assert_eq!(close.center, [100.0, 600.0]);
        assert_eq!(close.height, 600.0, "the box's height, three times over");

        let wide = spot_camera(&spot([0.0, 0.0], [800.0, 10.0]), Some(SEEN), [800, 600]).unwrap();
        assert_eq!(
            wide.height, 1800.0,
            "a wide box by its width, in a frame 4:3"
        );
    }

    #[test]
    fn a_point_takes_its_region_from_the_view_it_was_left_on() {
        let close = spot_camera(&spot([5.0, 6.0], [5.0, 6.0]), Some(SEEN), [800, 600]).unwrap();
        assert_eq!(close.center, [5.0, 6.0]);
        assert_eq!(close.height, 2000.0 / 8.0 * 3.0);
        assert!(spot_camera(&spot([5.0, 6.0], [5.0, 6.0]), None, [800, 600]).is_none());

        let sliver = spot_camera(&spot([0.0, 0.0], [1.0, 1.0]), Some(SEEN), [800, 600]).unwrap();
        assert_eq!(
            sliver.height,
            2000.0 / 16.0 * 3.0,
            "no closer than the least region"
        );
    }
}
