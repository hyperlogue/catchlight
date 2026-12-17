//! The Clip instrument: the clip timeline. The round's review clips, grouped
//! by the version they were written for, then the model's own animations;
//! the one chosen holds the puppet on whichever view is shown, played,
//! paused, stepped a frame at a time, slowed or looped. Every frame is
//! seeked on the fixed clock, so a paused moment always shows the same
//! frame. Nothing here edits the model.

use std::cell::RefCell;
use std::sync::Arc;

use catchlight_editor_protocol::{
    Command, ResponseBody, ReviewAuthor, ReviewClipInfo, ReviewDelivery, SessionId, ThreadStatus,
};
use catchlight_editor_server::lanes_of;
use catchlight_extension_animations::{Animations, Clip};
pub use catchlight_player::Voice;
use catchlight_player::read_wav;

use crate::clip_play::{ClipAt, Played};
use crate::panels::official::no_session;
use crate::panels::review::is_unsent;
use crate::panels::versions::version_name;
use crate::replica::Replica;
use crate::room::view::Which;
use crate::scene::{SceneHandle, TimeLink};
use crate::workbench::{Refusal, Workbench};

/// What the timeline plays: a review clip by its Id, or one of the model's
/// animations by its name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ClipRef {
    Review(u64),
    Animation(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Speed {
    Quarter,
    Half,
    #[default]
    Full,
}

impl Speed {
    pub const ALL: [Self; 3] = [Self::Quarter, Self::Half, Self::Full];

    #[must_use]
    pub const fn factor(self) -> f32 {
        match self {
            Self::Quarter => 0.25,
            Self::Half => 0.5,
            Self::Full => 1.0,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Quarter => "0.25×",
            Self::Half => "0.5×",
            Self::Full => "1×",
        }
    }
}

/// What playing loops over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Looping {
    /// Played once to the end, as a review clip is meant to be.
    #[default]
    Off,
    Whole,
    /// The span selected on the timeline.
    Span,
}

/// Whose camera the viewport looks through while a clip with a camera of
/// its own is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClipCamera {
    #[default]
    Clip,
    Mine,
}

/// The timeline's working state on a session.
#[derive(Debug, Default)]
pub struct State {
    /// The review's clips as last listed, listed again when it changes.
    listed: RefCell<Option<Arc<Vec<ReviewClipInfo>>>>,
    pub(crate) held: Option<Held>,
    pub(crate) speed: Speed,
    pub(crate) looping: Looping,
    /// Seconds from the held clip's start, in order.
    pub(crate) span: Option<(f32, f32)>,
    pub(crate) camera: ClipCamera,
    /// Where a press on the timeline began, while it is held.
    drag: Option<f32>,
    holds: u64,
    /// Moves whenever playing starts, seeks or changes speed or loop, which
    /// the sound follows.
    epoch: u64,
    /// Where playing last started.
    sound_from: f32,
}

/// The clip held on the shown view.
#[derive(Debug, Clone)]
pub(crate) struct Held {
    pub clip: ClipRef,
    pub held: u64,
    pub title: String,
    pub note: Option<String>,
    /// The review clip's revision; `None` for an animation.
    pub revision: Option<u64>,
    pub played: Arc<Played>,
    /// The scenes it holds: the view shown, or both sides of a compare
    /// while clip time is linked.
    on: Vec<SceneHandle>,
}

/// A span shorter than this many frames is a press, not a span.
const SPAN_FRAMES: f32 = 2.0;

/// Said while the round has no clip and the model no animation.
pub const NO_CLIPS: &str =
    "No clips yet. Your agent writes review clips to show its work; they play here.";

/// Said while no clip is chosen.
pub const PICK_A_CLIP: &str = "Pick a clip to play it on the character.";

/// Why a clip plays without its sound.
pub const SILENT_SLOWED: &str = "Sound plays at 1× only.";

/// One clip in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipItem {
    pub clip: ClipRef,
    pub title: String,
    /// As in "4.00 s".
    pub length_text: String,
    pub sound: bool,
    /// The clip held now.
    pub selected: bool,
    /// Comments on it, for a review clip.
    pub comments: usize,
    /// What to look at, as the agent wrote it.
    pub note: Option<String>,
}

/// The review clips written for one version, in the order written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipGroup {
    pub version: Option<u64>,
    /// As in "v7 · tidier hair", or "No version".
    pub heading: String,
    pub clips: Vec<ClipItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipList {
    /// Newest round first; clips for no version last.
    pub groups: Vec<ClipGroup>,
    pub animations: Vec<ClipItem>,
    pub empty: Option<&'static str>,
}

/// A button of the transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportButton {
    pub label: &'static str,
    /// The workbench's icon name.
    pub icon: &'static str,
    /// With its key, as in "Play (K)".
    pub title: &'static str,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeedChip {
    pub speed: Speed,
    pub label: &'static str,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopChip {
    pub looping: Looping,
    pub label: &'static str,
    pub title: &'static str,
    pub active: bool,
    pub enabled: bool,
}

/// The span selected on the timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct SpanView {
    pub from: f32,
    pub to: f32,
    /// As in "1.20–1.80 s".
    pub text: String,
    pub clear: &'static str,
}

/// "Clip camera / My camera", for a clip with a camera of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraToggle {
    pub camera: ClipCamera,
    pub clip_label: &'static str,
    pub mine_label: &'static str,
    pub title: &'static str,
}

/// How far a comment on the clip has gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerState {
    Unsent,
    Sent,
    Answered,
}

/// A comment of the person's on the held clip, on the timeline: a dot at
/// a moment, a bar over a span.
#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    pub thread: catchlight_editor_protocol::ThreadId,
    pub comment: u64,
    pub from: f32,
    /// Set for a span.
    pub to: Option<f32>,
    pub state: MarkerState,
    /// The comment's words, cut short.
    pub title: String,
    /// Its thread is the one being read.
    pub focused: bool,
}

/// A second's mark under the timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    pub time: f32,
    pub label: String,
}

/// The held clip with its transport and timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct Transport {
    pub clip: ClipRef,
    pub title: String,
    pub note: Option<String>,
    /// Seconds from the start to the last frame.
    pub length: f32,
    /// Seconds per frame.
    pub timestep: f32,
    pub time: f32,
    pub frame: u32,
    pub playing: bool,
    /// As in "1.40 / 4.00 s".
    pub time_text: String,
    /// As in "frame 84".
    pub frame_text: String,
    pub play: TransportButton,
    pub step_back: TransportButton,
    pub step_forward: TransportButton,
    pub speeds: [SpeedChip; 3],
    pub loops: [LoopChip; 3],
    pub span: Option<SpanView>,
    pub camera: Option<CameraToggle>,
    /// Why the sound is not heard, while it is not.
    pub silent: Option<&'static str>,
    pub markers: Vec<Marker>,
    pub ticks: Vec<Tick>,
    /// The button that comments where the timeline is: at the playhead, or
    /// on the span.
    pub comment: String,
    pub comment_title: &'static str,
}

/// The Clip instrument.
#[derive(Debug, Clone, PartialEq)]
pub struct Timeline {
    pub list: ClipList,
    /// The clip held, while one is.
    pub transport: Option<Transport>,
    /// Said while none is.
    pub pick: Option<&'static str>,
}

/// A clip read to play, with what the timeline says of it.
struct Loaded {
    played: Arc<Played>,
    title: String,
    note: Option<String>,
    /// A review clip's.
    revision: Option<u64>,
}

/// What the app plays through the sound output: `voice` from `from`
/// seconds, looping between the two of `looping`. A new `epoch` or `held`
/// starts it again.
#[derive(Debug, Clone)]
pub struct SoundCue {
    pub held: u64,
    pub epoch: u64,
    pub voice: Voice,
    pub from: f32,
    pub looping: Option<(f32, f32)>,
}

impl PartialEq for SoundCue {
    fn eq(&self, other: &Self) -> bool {
        self.held == other.held && self.epoch == other.epoch
    }
}

pub(crate) fn seconds(s: f32) -> String {
    format!("{s:.2} s")
}

/// As in "1.20–1.80 s".
pub(crate) fn span_text(from: f32, to: f32) -> String {
    format!("{from:.2}–{to:.2} s")
}

fn cut(text: &str, chars: usize) -> String {
    let mut out: String = text.chars().take(chars).collect();
    if text.chars().count() > chars {
        out.push('…');
    }
    out
}

impl State {
    /// The seconds playing loops over, for a clip ending at `end`.
    fn loop_range(&self, end: f32) -> Option<(f32, f32)> {
        match self.looping {
            Looping::Off => None,
            Looping::Whole => Some((0.0, end)),
            Looping::Span => self.span.or(Some((0.0, end))),
        }
    }

    /// Forgets the listed clips, so the next view lists them again.
    pub(crate) fn review_changed(&self) {
        self.listed.borrow_mut().take();
    }
}

impl Replica {
    /// Where the clip held on this replica's scene is, as of the last
    /// frame drawn or change made here.
    #[must_use]
    pub const fn clip_at(&self) -> Option<ClipAt> {
        self.frame_results().clip
    }

    fn change_clip<R>(
        &mut self,
        change: impl FnOnce(&mut crate::clip_play::ClipPlay) -> R,
    ) -> Option<R> {
        self.with_scene(|scene| scene.change_clip(change))
    }

    /// Gives the puppet back to posing. Whether a clip held it.
    pub(crate) fn release_clip(&mut self) -> bool {
        self.with_scene(crate::scene::Scene::release_clip)
    }
}

fn not_held() -> Refusal {
    Refusal::new(
        catchlight_editor_protocol::ErrorCode::BadRequest,
        PICK_A_CLIP,
    )
}

impl Workbench {
    fn timeline_state(&mut self, session: SessionId) -> Result<&mut State, Refusal> {
        Ok(&mut self
            .replica_mut(session)
            .ok_or_else(|| no_session(session))?
            .panels_mut()
            .timeline)
    }

    /// The session's review clips, listed from the host unless the last
    /// list still holds. Oldest first.
    pub(crate) fn review_clips(&self, session: SessionId) -> Arc<Vec<ReviewClipInfo>> {
        let Some(replica) = self.replica(session) else {
            return Arc::default();
        };
        let state = &replica.panels.timeline;
        if let Some(listed) = &*state.listed.borrow() {
            return listed.clone();
        }
        let listed = match self.host().handle(crate::host::by_person(
            0,
            Command::ReviewClipList { session },
        )) {
            catchlight_editor_protocol::Reply::Ok {
                body: ResponseBody::ReviewClips { clips },
                ..
            } => Arc::new(clips),
            other => {
                tracing::debug!(?other, "the host would not list the review clips");
                Arc::default()
            }
        };
        *state.listed.borrow_mut() = Some(listed.clone());
        listed
    }

    /// The clips the Clip instrument lists.
    #[must_use]
    pub fn clip_list(&self, session: SessionId) -> Option<ClipList> {
        let replica = self.replica(session)?;
        let shown = self.shown(session)?;
        let held = replica.panels.timeline.held.as_ref().map(|h| &h.clip);
        let review = self.review_of(session);
        let comments = |clip: u64| {
            review
                .threads
                .iter()
                .flat_map(|t| &t.comments)
                .filter(|c| {
                    c.place
                        .as_ref()
                        .and_then(|p| p.moment)
                        .is_some_and(|m| m.clip == clip)
                })
                .count()
        };
        let versions = self.versions_of(session);
        let mut groups: Vec<ClipGroup> = Vec::new();
        for info in self.review_clips(session).iter() {
            let item = ClipItem {
                clip: ClipRef::Review(info.clip),
                title: info.title.clone(),
                length_text: seconds(info.length.saturating_sub(1) as f32 * info.timestep),
                sound: info.sound.is_some(),
                selected: held == Some(&ClipRef::Review(info.clip)),
                comments: comments(info.clip),
                note: info.note.clone(),
            };
            match groups.iter_mut().find(|g| g.version == info.version) {
                Some(group) => group.clips.push(item),
                None => groups.push(ClipGroup {
                    version: info.version,
                    heading: info.version.map_or_else(
                        || "No version".to_owned(),
                        |v| {
                            versions
                                .versions
                                .iter()
                                .find(|saved| saved.version == v)
                                .map_or_else(|| format!("v{v}"), version_name)
                        },
                    ),
                    clips: vec![item],
                }),
            }
        }
        groups.sort_by_key(|g| std::cmp::Reverse(g.version.map_or(0, |v| v + 1)));
        let animations: Vec<ClipItem> =
            shown
                .model()
                .extension::<Animations>()
                .map_or_default(|animations| {
                    animations
                        .clips()
                        .filter(|c| c.length > 0 && c.timestep > 0.0)
                        .map(|clip| ClipItem {
                            selected: held == Some(&ClipRef::Animation(clip.name.clone())),
                            clip: ClipRef::Animation(clip.name.clone()),
                            title: clip.name.clone(),
                            length_text: seconds(
                                clip.length.saturating_sub(1) as f32 * clip.timestep,
                            ),
                            sound: false,
                            comments: 0,
                            note: None,
                        })
                        .collect()
                });
        Some(ClipList {
            empty: (groups.is_empty() && animations.is_empty()).then_some(NO_CLIPS),
            groups,
            animations,
        })
    }

    /// What `clip` plays, read from the host or the shown model.
    fn played(&mut self, session: SessionId, clip: &ClipRef) -> Result<Loaded, Refusal> {
        match clip {
            ClipRef::Review(id) => {
                let (done, _) = self.send_with_quiet(
                    Command::ReviewClipGet {
                        session,
                        clip: *id,
                        revision: None,
                    },
                    catchlight_editor_server::Attachments::none(),
                )?;
                let ResponseBody::ReviewClip { clip: review } = done.body else {
                    return Err(self.refuse(session, "the host gave no review clip"));
                };
                let voice = match review.sound {
                    None => None,
                    Some(_) => {
                        let (_, payload) = self.send_with_quiet(
                            Command::ReviewClipSoundGet { session, clip: *id },
                            catchlight_editor_server::Attachments::none(),
                        )?;
                        payload.and_then(|payload| {
                            read_wav(&payload.bytes)
                                .inspect_err(|e| tracing::warn!(%e, "a review clip's sound"))
                                .ok()
                        })
                    }
                };
                let lanes = lanes_of(&review.lanes).map_err(|e| {
                    let message = format!("“{}” cannot be played: {e}", review.title);
                    self.refuse(session, &message)
                })?;
                let played = Played {
                    clip: Clip {
                        name: review.title.clone(),
                        timestep: review.timestep,
                        length: review.length,
                        lead_in: None,
                        lead_out: None,
                        lanes,
                    },
                    voice,
                    camera: review.camera,
                };
                Ok(Loaded {
                    played: Arc::new(played),
                    title: review.title,
                    note: review.note,
                    revision: Some(review.revision),
                })
            }
            ClipRef::Animation(name) => {
                let found = self
                    .shown(session)
                    .and_then(|shown| shown.model().extension::<Animations>().ok()?.clip(name))
                    .filter(|c| c.length > 0 && c.timestep > 0.0);
                let Some(clip) = found else {
                    let message = format!("The animation “{name}” could not be played.");
                    return Err(self.refuse(session, &message));
                };
                let played = Played {
                    clip,
                    voice: None,
                    camera: Vec::new(),
                };
                Ok(Loaded {
                    played: Arc::new(played),
                    title: name.clone(),
                    note: None,
                    revision: None,
                })
            }
        }
    }

    /// Holds `clip` on the shown view, paused at its start, and shows the
    /// Clip instrument. Never an edit.
    pub fn hold_clip(&mut self, session: SessionId, clip: ClipRef) -> Result<(), Refusal> {
        let Loaded {
            played,
            title,
            note,
            revision,
        } = self.played(session, &clip)?;
        let state = self.timeline_state(session)?;
        state.holds += 1;
        state.epoch += 1;
        state.span = None;
        state.drag = None;
        if state.looping == Looping::Span {
            state.looping = Looping::Off;
        }
        let held = state.holds;
        let camera = state.camera == ClipCamera::Clip && !played.camera.is_empty();
        let looping = state.loop_range(played.end());
        let was = state.held.take();
        let target = self.clip_scenes(session);
        for scene in was.iter().flat_map(|was| &was.on) {
            if !target.iter().any(|t| t.same(scene)) {
                scene.change(crate::scene::Scene::release_clip);
            }
        }
        let mut on = Vec::new();
        self.each_clip_side(session, |replica| {
            on.push(replica.scene().clone());
            // Before the hold keeps the puppet, scratch and all.
            replica.drop_nudge();
            replica.with_scene(|scene| {
                scene.hold_clip(held, played.clone(), 0.0);
                scene.change_clip(|c| {
                    c.set_camera(camera);
                    c.set_looping(looping);
                });
            });
        })?;
        let state = self.timeline_state(session)?;
        state.held = Some(Held {
            clip,
            held,
            title,
            note,
            revision,
            played,
            on,
        });
        self.room.instrument = crate::room::Instrument::Clip;
        self.changes.bump();
        Ok(())
    }

    /// Holds the review clip `clip` and plays it from its start, as a
    /// comment's link to it does.
    pub fn play_review_clip(&mut self, session: SessionId, clip: u64) -> Result<(), Refusal> {
        if !self.review_clips(session).iter().any(|c| c.clip == clip) {
            return Err(self.refuse(session, "That clip was removed."));
        }
        self.hold_clip(session, ClipRef::Review(clip))?;
        self.play_clip(session)
    }

    /// Lets the held clip go: the puppet goes back to posing.
    pub fn release_clip(&mut self, session: SessionId) -> Result<(), Refusal> {
        let state = self.timeline_state(session)?;
        let Some(held) = state.held.take() else {
            return Ok(());
        };
        state.epoch += 1;
        for scene in &held.on {
            scene.change(crate::scene::Scene::release_clip);
        }
        // Read back, so each side's frame results lose the clip too.
        self.each_clip_side(session, |replica| {
            replica.release_clip();
        })
        .ok();
        self.changes.bump();
        Ok(())
    }

    /// A clip is held on the session's shown view.
    #[must_use]
    pub fn holds_clip(&self, session: SessionId) -> bool {
        self.held_at(session).is_ok()
    }

    fn held(&self, session: SessionId) -> Result<(&Held, &State), Refusal> {
        let state = &self
            .replica(session)
            .ok_or_else(|| no_session(session))?
            .panels
            .timeline;
        Ok((state.held.as_ref().ok_or_else(not_held)?, state))
    }

    /// Where the held clip is on the shown view.
    fn held_at(&self, session: SessionId) -> Result<ClipAt, Refusal> {
        let (held, _) = self.held(session)?;
        self.shown(session)
            .and_then(Replica::clip_at)
            .filter(|at| at.held == held.held)
            .ok_or_else(not_held)
    }

    /// Changes the held clip on every scene it plays on, in one step.
    fn change_held(
        &mut self,
        session: SessionId,
        change: impl Fn(&mut crate::clip_play::ClipPlay),
    ) -> Result<(), Refusal> {
        let mut changed = false;
        self.each_clip_side(session, |replica| {
            changed |= replica.change_clip(&change).is_some();
        })?;
        if changed { Ok(()) } else { Err(not_held()) }
    }

    /// The sides a held clip plays on in a compare: both while clip time
    /// is linked, of those open. `None` outside a compare, unlinked, or
    /// while no side is open yet, when it plays on the view shown.
    fn clip_sides(&self, session: SessionId) -> Option<Vec<Which>> {
        let compare = self.comparing_state(session)?;
        if !compare.time {
            return None;
        }
        let open: Vec<Which> = [Which::A, Which::B]
            .into_iter()
            .filter(|&which| self.side_replica(session, which).is_some())
            .collect();
        (!open.is_empty()).then_some(open)
    }

    /// The scenes a clip held now plays on.
    fn clip_scenes(&self, session: SessionId) -> Vec<SceneHandle> {
        match self.clip_sides(session) {
            Some(sides) => sides
                .into_iter()
                .filter_map(|which| self.side_replica(session, which))
                .map(|replica| replica.scene().clone())
                .collect(),
            None => self
                .shown(session)
                .map(|shown| shown.scene().clone())
                .into_iter()
                .collect(),
        }
    }

    /// Changes each replica a held clip plays on, between the same two
    /// frames, so linked sides stay at one time.
    fn each_clip_side(
        &mut self,
        session: SessionId,
        mut change: impl FnMut(&mut Replica),
    ) -> Result<(), Refusal> {
        let Some(sides) = self.clip_sides(session) else {
            let shown = self.shown_mut(session).ok_or_else(|| no_session(session))?;
            change(shown);
            return Ok(());
        };
        let link = self
            .comparing_state(session)
            .map_or_else(TimeLink::default, |compare| compare.link.clone());
        let _step = link.hold();
        for which in sides {
            if let Some(replica) = self.side_replica_mut(session, which) {
                change(replica);
            }
        }
        Ok(())
    }

    /// Plays the held clip on from where it is at the chosen speed; from
    /// its start once it has played to the end, and from the span's start
    /// when looping a span it is outside of.
    pub fn play_clip(&mut self, session: SessionId) -> Result<(), Refusal> {
        let at = self.held_at(session)?;
        let (held, state) = self.held(session)?;
        let end = held.played.end();
        let looping = state.loop_range(end);
        let speed = state.speed.factor();
        let step = held.played.clip.timestep;
        let mut from = at.time;
        match looping {
            Some((a, b)) if from < a || from >= b - step * 0.5 => from = a,
            None if from >= end - step * 0.5 => from = 0.0,
            _ => {}
        }
        self.change_held(session, |clip| {
            clip.set_looping(looping);
            clip.play_from(from, speed);
        })?;
        let state = self.timeline_state(session)?;
        state.sound_from = from;
        state.epoch += 1;
        Ok(())
    }

    /// Pauses the held clip on the frame it shows.
    pub fn pause_clip(&mut self, session: SessionId) -> Result<(), Refusal> {
        let at = self.held_at(session)?;
        self.change_held(session, |clip| clip.pause_on(at.frame))?;
        self.timeline_state(session)?.epoch += 1;
        Ok(())
    }

    pub fn toggle_clip_play(&mut self, session: SessionId) -> Result<(), Refusal> {
        if self.held_at(session)?.playing {
            self.pause_clip(session)
        } else {
            self.play_clip(session)
        }
    }

    /// Pauses `frames` frames on from the one shown, back when negative.
    pub fn step_clip(&mut self, session: SessionId, frames: i32) -> Result<(), Refusal> {
        let at = self.held_at(session)?;
        let frame = at.frame.saturating_add_signed(frames);
        self.change_held(session, |clip| clip.pause_on(frame))?;
        self.timeline_state(session)?.epoch += 1;
        Ok(())
    }

    /// Goes to the frame nearest `seconds`, playing on from there if the
    /// clip plays.
    pub fn seek_clip(&mut self, session: SessionId, seconds: f32) -> Result<(), Refusal> {
        let at = self.held_at(session)?;
        let (held, state) = self.held(session)?;
        let seconds = seconds.clamp(0.0, held.played.end());
        let speed = state.speed.factor();
        if at.playing {
            self.change_held(session, |clip| clip.play_from(seconds, speed))?;
            self.timeline_state(session)?.sound_from = seconds;
        } else {
            self.change_held(session, |clip| clip.seek_to(seconds))?;
        }
        self.timeline_state(session)?.epoch += 1;
        Ok(())
    }

    pub fn set_clip_speed(&mut self, session: SessionId, speed: Speed) -> Result<(), Refusal> {
        self.timeline_state(session)?.speed = speed;
        if let Ok(at) = self.held_at(session)
            && at.playing
        {
            self.change_held(session, |clip| clip.play_from(at.time, speed.factor()))?;
            self.timeline_state(session)?.sound_from = at.time;
        }
        self.timeline_state(session)?.epoch += 1;
        self.changes.bump();
        Ok(())
    }

    /// Loops the whole clip, the span, or nothing; looping a span plays it.
    pub fn set_clip_loop(&mut self, session: SessionId, looping: Looping) -> Result<(), Refusal> {
        let state = self.timeline_state(session)?;
        if looping == Looping::Span && state.span.is_none() {
            return Err(Refusal::new(
                catchlight_editor_protocol::ErrorCode::BadRequest,
                "Drag on the timeline to choose a span first.",
            ));
        }
        state.looping = looping;
        let Ok(at) = self.held_at(session) else {
            self.changes.bump();
            return Ok(());
        };
        let (held, state) = self.held(session)?;
        let range = state.loop_range(held.played.end());
        self.change_held(session, |clip| clip.set_looping(range))?;
        if at.playing || looping == Looping::Span {
            self.play_clip(session)?;
        }
        self.changes.bump();
        Ok(())
    }

    /// Looks through the clip's own camera, or the person's.
    pub fn set_clip_camera(
        &mut self,
        session: SessionId,
        camera: ClipCamera,
    ) -> Result<(), Refusal> {
        self.timeline_state(session)?.camera = camera;
        if let Ok((held, _)) = self.held(session) {
            let drives = camera == ClipCamera::Clip && !held.played.camera.is_empty();
            self.change_held(session, |clip| clip.set_camera(drives))?;
        }
        self.changes.bump();
        Ok(())
    }

    /// A press on the timeline at `seconds`: it goes there, and a drag
    /// from it chooses a span.
    pub fn timeline_press(&mut self, session: SessionId, seconds: f32) -> Result<(), Refusal> {
        let (held, _) = self.held(session)?;
        let seconds = seconds.clamp(0.0, held.played.end());
        self.timeline_state(session)?.drag = Some(seconds);
        self.seek_clip(session, seconds)
    }

    /// The pointer held on the timeline moved to `seconds`.
    pub fn timeline_drag(&mut self, session: SessionId, seconds: f32) -> Result<(), Refusal> {
        let (held, state) = self.held(session)?;
        let Some(start) = state.drag else {
            return Ok(());
        };
        let end = held.played.end();
        let shortest = held.played.clip.timestep * SPAN_FRAMES;
        let seconds = seconds.clamp(0.0, end);
        if (seconds - start).abs() < shortest {
            return Ok(());
        }
        let span = (start.min(seconds), start.max(seconds));
        let state = self.timeline_state(session)?;
        state.span = Some(span);
        state.looping = Looping::Span;
        self.change_held(session, |clip| clip.seek_to(seconds))?;
        self.changes.bump();
        Ok(())
    }

    /// The press on the timeline ended; a span chosen loops.
    pub fn timeline_release(&mut self, session: SessionId) -> Result<(), Refusal> {
        let state = self.timeline_state(session)?;
        let Some(start) = state.drag.take() else {
            return Ok(());
        };
        if state.span.is_some_and(|(a, b)| a == start || b == start)
            && state.looping == Looping::Span
        {
            self.set_clip_loop(session, Looping::Span)?;
        }
        Ok(())
    }

    /// Lets the span go; looping it stops.
    pub fn clear_span(&mut self, session: SessionId) -> Result<(), Refusal> {
        let state = self.timeline_state(session)?;
        state.span = None;
        if state.looping == Looping::Span {
            state.looping = Looping::Off;
        }
        if let Ok((held, state)) = self.held(session) {
            let range = state.loop_range(held.played.end());
            self.change_held(session, |clip| clip.set_looping(range))?;
        }
        self.changes.bump();
        Ok(())
    }

    /// Selects `span` on the held clip and loops it, as a drag over it
    /// would.
    pub fn loop_span(&mut self, session: SessionId, from: f32, to: f32) -> Result<(), Refusal> {
        let (held, _) = self.held(session)?;
        let end = held.played.end();
        let state = self.timeline_state(session)?;
        state.span = Some((from.clamp(0.0, end), to.clamp(0.0, end)));
        self.set_clip_loop(session, Looping::Span)
    }

    /// What the sound output plays now; `None` while the held clip is
    /// silent, paused, or slowed.
    #[must_use]
    pub fn clip_sound(&self, session: SessionId) -> Option<SoundCue> {
        let at = self.held_at(session).ok()?;
        let (held, state) = self.held(session).ok()?;
        if !at.playing || state.speed != Speed::Full {
            return None;
        }
        Some(SoundCue {
            held: held.held,
            epoch: state.epoch,
            voice: held.played.voice.clone()?,
            from: state.sound_from,
            looping: state.loop_range(held.played.end()),
        })
    }

    /// The person's comments on the held review clip, as the timeline
    /// marks them.
    fn markers(&self, session: SessionId, clip: u64) -> Vec<Marker> {
        let review = self.review_of(session);
        let end = self
            .held(session)
            .map_or(f32::INFINITY, |(held, _)| held.played.end());
        let focused = self.replica(session).and_then(|r| r.panels.review.focused);
        let mut markers = Vec::new();
        for thread in &review.threads {
            if thread.status == ThreadStatus::Resolved {
                continue;
            }
            for (at, comment) in thread.comments.iter().enumerate() {
                if !matches!(comment.author, ReviewAuthor::Human { .. }) {
                    continue;
                }
                let Some(moment) = comment.place.as_ref().and_then(|p| p.moment) else {
                    continue;
                };
                // Over the whole clip is a verdict, which the round card shows.
                let whole =
                    moment.from.abs() < 1e-3 && moment.to.is_some_and(|to| (to - end).abs() < 1e-3);
                if moment.clip != clip || whole {
                    continue;
                }
                let answered = thread.comments[at + 1..]
                    .iter()
                    .any(|c| matches!(c.author, ReviewAuthor::Agent { .. }));
                markers.push(Marker {
                    thread: thread.thread,
                    comment: comment.comment,
                    from: moment.from,
                    to: moment.to,
                    state: if answered {
                        MarkerState::Answered
                    } else if is_unsent(comment) || comment.delivery == ReviewDelivery::Unsent {
                        MarkerState::Unsent
                    } else {
                        MarkerState::Sent
                    },
                    title: cut(&comment.body, 60),
                    focused: focused == Some(thread.thread),
                });
            }
        }
        markers
    }

    /// Goes to a marker's moment, looping its span, and opens its thread.
    pub fn open_marker(
        &mut self,
        session: SessionId,
        thread: catchlight_editor_protocol::ThreadId,
        comment: u64,
    ) -> Result<(), Refusal> {
        let (held, _) = self.held(session)?;
        let ClipRef::Review(clip) = held.clip else {
            return Err(not_held());
        };
        let marker = self
            .markers(session, clip)
            .into_iter()
            .find(|m| m.thread == thread && m.comment == comment)
            .ok_or_else(not_held)?;
        match marker.to {
            Some(to) => self.loop_span(session, marker.from, to)?,
            None => {
                self.pause_clip(session)?;
                self.seek_clip(session, marker.from)?;
            }
        }
        self.focus_thread(session, Some(thread))
    }

    /// The Clip instrument as it shows now.
    #[must_use]
    pub fn clip_timeline(&self, session: SessionId) -> Option<Timeline> {
        let list = self.clip_list(session)?;
        let transport = self.transport(session);
        Some(Timeline {
            pick: transport.is_none().then_some(PICK_A_CLIP),
            list,
            transport,
        })
    }

    fn transport(&self, session: SessionId) -> Option<Transport> {
        let at = self.held_at(session).ok()?;
        let (held, state) = self.held(session).ok()?;
        let played = &held.played;
        let length = played.end();
        let span = state.span.map(|(from, to)| SpanView {
            from,
            to,
            text: format!("span {}", span_text(from, to)),
            clear: "Clear the span",
        });
        let button = |label, icon, title, active| TransportButton {
            label,
            icon,
            title,
            active,
        };
        let loop_chip = |looping, label, title, enabled| LoopChip {
            looping,
            label,
            title,
            active: state.looping == looping,
            enabled,
        };
        let whole = length.ceil() as u32;
        let every = if whole > 12 { (whole / 6).max(1) } else { 1 };
        Some(Transport {
            clip: held.clip.clone(),
            title: held.title.clone(),
            note: held.note.clone(),
            length,
            timestep: played.clip.timestep,
            time: at.time,
            frame: at.frame,
            playing: at.playing,
            time_text: format!("{:.2} / {}", at.time, seconds(length)),
            frame_text: format!("frame {}", at.frame),
            play: if at.playing {
                button("Pause", "pause", "Pause (K)", true)
            } else {
                button("Play", "play", "Play (K)", false)
            },
            step_back: button("Back a frame", "step-back", "Back a frame (,)", false),
            step_forward: button("On a frame", "step-forward", "On a frame (.)", false),
            speeds: Speed::ALL.map(|speed| SpeedChip {
                speed,
                label: speed.label(),
                active: state.speed == speed,
            }),
            loops: [
                loop_chip(Looping::Off, "Once", "Play once to the end", true),
                loop_chip(Looping::Whole, "Loop", "Loop the whole clip", true),
                loop_chip(
                    Looping::Span,
                    "Loop span",
                    "Loop the span; drag on the timeline to choose one",
                    state.span.is_some(),
                ),
            ],
            span,
            camera: (!played.camera.is_empty()).then_some(CameraToggle {
                camera: if at.clip_camera {
                    ClipCamera::Clip
                } else {
                    ClipCamera::Mine
                },
                clip_label: "Clip camera",
                mine_label: "My camera",
                title: "Look through the clip's camera, or move your own",
            }),
            silent: (played.voice.is_some() && state.speed != Speed::Full).then_some(SILENT_SLOWED),
            markers: match held.clip {
                ClipRef::Review(clip) => self.markers(session, clip),
                ClipRef::Animation(_) => Vec::new(),
            },
            ticks: (0..=whole)
                .step_by(every as usize)
                .map(|s| Tick {
                    time: s as f32,
                    label: format!("{s} s"),
                })
                .filter(|tick| tick.time <= length + 1e-3)
                .collect(),
            comment: match (&held.clip, state.span) {
                (ClipRef::Review(_), Some((from, to))) => {
                    format!("Comment on {}", span_text(from, to))
                }
                (ClipRef::Review(_), None) => format!("Comment at {}", seconds(at.time)),
                (ClipRef::Animation(_), _) => "Comment".to_owned(),
            },
            comment_title: "Comment where the timeline is (C)",
        })
    }

    /// Keeps each held clip on the views shown: a version held, the live
    /// model back, or a compare's sides as they open take the clip where
    /// it was, playing on if it played. A clip that posing let go is
    /// forgotten.
    pub(crate) fn follow_clips(&mut self) {
        let sessions: Vec<SessionId> = self
            .replicas
            .iter()
            .filter(|(_, r)| r.panels.timeline.held.is_some())
            .map(|(&s, _)| s)
            .collect();
        for session in sessions {
            let Some(held) = self
                .replica(session)
                .and_then(|r| r.panels.timeline.held.clone())
            else {
                continue;
            };
            let target = self.clip_scenes(session);
            let same = target.len() == held.on.len()
                && target.iter().all(|t| held.on.iter().any(|on| on.same(t)));
            if same {
                let holding = self
                    .shown(session)
                    .and_then(Replica::clip_at)
                    .is_some_and(|at| at.held == held.held);
                if !holding && let Some(replica) = self.replica_mut(session) {
                    replica.panels.timeline.held = None;
                    for scene in &held.on {
                        scene.change(crate::scene::Scene::release_clip);
                    }
                    self.changes.bump();
                }
                continue;
            }
            let was = held.on.iter().find_map(|scene| {
                let scene = scene.lock();
                scene
                    .clip()
                    .map(|(_, at)| at)
                    .filter(|at| at.held == held.held)
            });
            let (time, camera, playing) = was.map_or((0.0, false, false), |at| {
                (at.time, at.clip_camera, at.playing)
            });
            for scene in &held.on {
                scene.change(crate::scene::Scene::release_clip);
            }
            let Some((looping, speed)) = self.replica(session).map(|r| {
                let state = &r.panels.timeline;
                (state.loop_range(held.played.end()), state.speed.factor())
            }) else {
                continue;
            };
            let mut on = Vec::new();
            let followed = self.each_clip_side(session, |replica| {
                on.push(replica.scene().clone());
                replica.drop_nudge();
                replica.with_scene(|scene| {
                    scene.hold_clip(held.held, held.played.clone(), time);
                    scene.change_clip(|c| {
                        c.set_camera(camera);
                        c.set_looping(looping);
                        if playing {
                            c.play_from(time, speed);
                        }
                    });
                });
            });
            if followed.is_err() {
                continue;
            }
            if let Some(replica) = self.replica_mut(session) {
                let state = &mut replica.panels_mut().timeline;
                if playing {
                    state.sound_from = time;
                    state.epoch += 1;
                }
                if let Some(kept) = state.held.as_mut() {
                    kept.on = on;
                }
            }
            self.changes.bump();
        }
    }
}
