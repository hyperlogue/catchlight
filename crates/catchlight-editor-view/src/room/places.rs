//! Comments that name where they are about: a moment or a span of a review
//! clip, the camera it was seen through, and a spot on the frame with the
//! parts under it. On Send each carries the frames the person saw, drawn
//! by the host: with a spot, framed close around it, and one whole frame
//! besides. "Show" on an agent's comment plays its place.

use catchlight_editor_protocol::{
    Camera, ClipFrames, ClipMoment, Command, NodeId, ReviewClipInfo, ReviewPlace, ReviewSpot,
    SessionId, ThreadId, ThreadStatus,
};
use serde::Serialize;

use super::{Facts, is_unsent, seconds, span_text};

/// A review sheet of a span draws this many frames.
pub const SHEET_FRAMES: u32 = 8;
/// Frames per row of a review sheet.
pub const SHEET_COLUMNS: u32 = 4;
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

/// Why "Show" does nothing.
pub const NO_PLACE: &str = "That comment names no place.";
pub const NO_MOMENT: &str = "That comment names no moment of a clip.";
pub const CLIP_REMOVED: &str = "The clip that comment is about was removed.";

/// Where a comment is about, as a chip on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlaceChip {
    /// As in "Hair in motion · 1.20–1.80 s · spot on Fringe".
    pub label: String,
    pub title: &'static str,
    /// "Show" on an agent's comment, which plays its place.
    pub show: Option<&'static str>,
}

/// The most parts a chip names.
const MOST_NAMED: usize = 2;

/// The first [`MOST_NAMED`] of `parts` by `name`, each name once, so a
/// part's copies read as the part.
fn named<'a>(
    parts: impl IntoIterator<Item = &'a NodeId>,
    name: impl Fn(&NodeId) -> String,
) -> String {
    let mut said: Vec<String> = Vec::new();
    for part in parts {
        let part = name(part);
        if !said.contains(&part) {
            said.push(part);
        }
        if said.len() == MOST_NAMED {
            break;
        }
    }
    said.join(", ")
}

/// A chip naming where `place` is, with `name` for the parts under its
/// spot or its nudge; `agent` comments offer "Show".
#[must_use]
pub fn chip(
    facts: &Facts<'_>,
    place: &ReviewPlace,
    agent: bool,
    name: impl Fn(&NodeId) -> String,
) -> Option<PlaceChip> {
    // The compared version leads, so a narrow chip cuts the clip's name
    // rather than it.
    let mut label = place
        .compare
        .map_or_else(String::new, |compare| format!("Beside v{compare}"));
    if let Some(moment) = place.moment {
        let title = facts
            .clip(moment.clip)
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
        let said = format!(
            "nudged {}",
            named(nudge.nodes.iter().map(|n| &n.node), &name)
        );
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
    if spot.is_some_and(|spot| spot.min != spot.max) {
        label.push_str(" · box");
    } else if let Some(spot) = spot {
        if spot.parts.is_empty() {
            label.push_str(" · spot");
        } else {
            label.push_str(&format!(" · spot on {}", named(&spot.parts, &name)));
        }
    } else if !place.parts.is_empty() && place.nudge.is_none() {
        label.push_str(&format!(" · on {}", named(&place.parts, &name)));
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

/// The clip `clip` replays, followed back to the first. A replay plays
/// the same moments on another version, so a place on one is a place on
/// each.
#[must_use]
pub fn replayed_from(clips: &[ReviewClipInfo], clip: u64) -> u64 {
    let mut at = clip;
    // Bounded, so a cycle in a broken project cannot hang.
    for _ in 0..clips.len() {
        match clips.iter().find(|c| c.clip == at).and_then(|c| c.replays) {
            Some(replay) if replay.clip != at => at = replay.clip,
            _ => break,
        }
    }
    at
}

/// A spot left at `world` with the parts under it, front to back.
#[must_use]
pub const fn spot_at(world: [f32; 2], parts: Vec<NodeId>) -> ReviewSpot {
    ReviewSpot {
        min: world,
        max: world,
        parts,
    }
}

/// The view that frames `spot` so its region fills about a third of a
/// frame shaped `size`, from `seen`, the view it was left on. `None` for a
/// point left on no known view.
#[must_use]
pub fn spot_camera(spot: &ReviewSpot, seen: Option<Camera>, size: [u32; 2]) -> Option<Camera> {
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

/// The size of a frame `side` pixels along its longer side, shaped as the
/// viewport is.
#[must_use]
pub fn frame_size(viewport: [u32; 2], side: f32) -> [u32; 2] {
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

/// One comment's frames to draw on Send.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FrameAsk {
    pub thread: ThreadId,
    pub comment: u64,
    pub body: String,
    /// `None` for a nudge made at the thread's pose.
    pub moment: Option<ClipMoment>,
    /// Drawn beside the frame it was made on, in place of that frame.
    pub nudged: bool,
    /// The live revision the comment was written on.
    pub revision: u64,
    pub version: Option<u64>,
    pub camera: Option<Camera>,
    pub size: [u32; 2],
    /// The view close around the comment's spot, which its frames take;
    /// one whole frame through `camera` goes with them.
    pub close: Option<Camera>,
    /// The whole frame's size.
    pub whole: [u32; 2],
    /// Pictures the comment can still take.
    pub room: usize,
}

/// One picture of a [`FrameAsk`]: what to draw it with, and what to draw
/// it with instead when the first is refused.
#[derive(Debug, Clone, Serialize)]
pub struct FrameDraw {
    pub command: Command,
    pub fallback: Option<Command>,
}

impl FrameAsk {
    /// What a frame of this comment's clip is drawn with: its version, or
    /// the revision it was written on, drawn live once the history no
    /// longer keeps it.
    fn draw(
        &self,
        session: SessionId,
        clip: u64,
        frames: ClipFrames,
        camera: Option<Camera>,
        size: [u32; 2],
    ) -> FrameDraw {
        let render = |revision: Option<u64>| Command::ClipRender {
            session,
            clip: Some(clip),
            animation: None,
            frames: frames.clone(),
            version: self.version,
            revision,
            camera,
            size: Some(size),
            columns: matches!(frames, ClipFrames::Span { .. }).then_some(SHEET_COLUMNS),
            transparent: false,
            clip_revision: None,
            focus: None,
            still: false,
            labels: false,
            beside: None,
            keep: None,
        };
        match self.version {
            Some(_) => FrameDraw {
                command: render(None),
                fallback: None,
            },
            None => FrameDraw {
                command: render(Some(self.revision)),
                fallback: Some(render(None)),
            },
        }
    }

    /// The pictures to draw, in order: a nudge beside the frame it was
    /// made on; else the moment's frame or the span's sheet, close around
    /// the spot when there is one, then the whole frame while the comment
    /// has room for it.
    #[must_use]
    pub fn draws(&self, session: SessionId) -> Vec<FrameDraw> {
        if self.nudged {
            return vec![FrameDraw {
                command: Command::ReviewNudgeRender {
                    session,
                    thread: self.thread,
                    comment: Some(self.comment),
                    camera: None,
                    size: Some(self.size),
                },
                fallback: None,
            }];
        }
        let Some(moment) = self.moment else {
            return Vec::new();
        };
        let frames = match moment.to {
            None => ClipFrames::At { time: moment.from },
            Some(to) => ClipFrames::Span {
                from: Some(moment.from),
                to: Some(to),
                count: SHEET_FRAMES,
            },
        };
        let mut draws = vec![self.draw(
            session,
            moment.clip,
            frames,
            self.close.or(self.camera),
            self.size,
        )];
        if self.close.is_some() && self.room > 1 {
            let whole = ClipFrames::At { time: moment.from };
            draws.push(self.draw(session, moment.clip, whole, self.camera, self.whole));
        }
        draws
    }

    /// What says, for a notice, that this comment's frames went without.
    #[must_use]
    pub fn problem(&self, why: &str) -> String {
        format!("{}: {why}", self.problem_lead())
    }

    /// [`Self::problem`] before its reason.
    #[must_use]
    pub fn problem_lead(&self) -> String {
        let at = self.moment.map_or_else(
            || "the pose".to_owned(),
            |m| {
                m.to.map_or_else(|| seconds(m.from), |to| span_text(m.from, to))
            },
        );
        let what = if self.nudged { "nudge" } else { "frames" };
        format!("The {what} for your comment at {at} could not be attached")
    }
}

/// The frames Send draws: one for each unsent comment at a moment, a review
/// sheet for each at a span, and a nudge beside its frame, in a viewport
/// of `viewport` pixels. A comment takes at most `max_images` pictures.
#[must_use]
pub fn frames_to_send(facts: &Facts<'_>, viewport: [u32; 2], max_images: usize) -> Vec<FrameAsk> {
    let mut asks = Vec::new();
    for thread in facts
        .review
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
            let room = max_images.saturating_sub(comment.images.len());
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
    fn a_chip_names_each_part_once_and_two_at_most() {
        let ids: Vec<NodeId> = ["arm-front", "arm-reach", "hand", "face"]
            .into_iter()
            .map(|id| NodeId::new(id).unwrap())
            .collect();
        let name = |id: &NodeId| id.as_str().split('-').next().unwrap().to_owned();
        assert_eq!(named(&ids, name), "arm, hand");
        assert_eq!(named(&ids[..2], name), "arm");
    }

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
