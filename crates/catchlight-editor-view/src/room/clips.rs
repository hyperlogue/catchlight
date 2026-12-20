//! The Clip instrument: the clip timeline. The round's review clips, grouped
//! by the version they were written for, then the model's own animations;
//! the one chosen holds the puppet on whichever view is shown, played,
//! paused, stepped a frame at a time, slowed or looped. Every frame is
//! seeked on the fixed clock, so a paused moment always shows the same
//! frame. Nothing here edits the model.

use catchlight_editor_protocol::{
    ReviewAuthor, ReviewClipInfo, ReviewDelivery, ReviewThread, ThreadId, ThreadStatus,
};
use serde::{Deserialize, Serialize};

use super::{Facts, cut, is_unsent, seconds, span_text};

/// What the timeline plays: a review clip by its Id, or one of the model's
/// animations by its name. `{"review": 3}` or `{"animation": "idle"}`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipRef {
    Review(u64),
    Animation(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipCamera {
    #[default]
    Clip,
    Mine,
}

/// A span shorter than this many frames is a press, not a span.
pub const SPAN_FRAMES: f32 = 2.0;

/// Said while the round has no clip and the model no animation.
pub const NO_CLIPS: &str =
    "No clips yet. Your agent writes review clips to show its work; they play here.";

/// Said while no clip is chosen.
pub const PICK_A_CLIP: &str = "Pick a clip to play it on the character.";

/// Why a clip plays without its sound.
pub const SILENT_SLOWED: &str = "Sound plays at 1× only.";

/// Why a span cannot loop yet.
pub const NO_SPAN: &str = "Drag on the timeline to choose a span first.";

/// One clip in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClipGroup {
    pub version: Option<u64>,
    /// As in "v7 · tidier hair", or "No version".
    pub heading: String,
    pub clips: Vec<ClipItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClipList {
    /// Newest round first; clips for no version last.
    pub groups: Vec<ClipGroup>,
    pub animations: Vec<ClipItem>,
    pub empty: Option<&'static str>,
}

/// A button of the transport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TransportButton {
    pub label: &'static str,
    /// The icon's name.
    pub icon: &'static str,
    /// With its key, as in "Play (K)".
    pub title: &'static str,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SpeedChip {
    pub speed: Speed,
    pub label: &'static str,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LoopChip {
    pub looping: Looping,
    pub label: &'static str,
    pub title: &'static str,
    pub active: bool,
    pub enabled: bool,
}

/// The span selected on the timeline.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpanView {
    pub from: f32,
    pub to: f32,
    /// As in "span 1.20–1.80 s".
    pub text: String,
    pub clear: &'static str,
}

/// "Clip camera / My camera", for a clip with a camera of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CameraToggle {
    pub camera: ClipCamera,
    pub clip_label: &'static str,
    pub mine_label: &'static str,
    pub title: &'static str,
}

/// How far a comment on the clip has gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerState {
    Unsent,
    Sent,
    Answered,
}

/// A comment of the person's on the held clip, on the timeline: a dot at
/// a moment, a bar over a span.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Marker {
    pub thread: ThreadId,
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
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tick {
    pub time: f32,
    pub label: String,
}

/// The held clip with its transport and timeline.
#[derive(Debug, Clone, PartialEq, Serialize)]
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
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Timeline {
    pub list: ClipList,
    /// The clip held, while one is.
    pub transport: Option<Transport>,
    /// Said while none is.
    pub pick: Option<&'static str>,
}

/// The timeline's settings, kept per tab while clips come and go.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Settings {
    pub speed: Speed,
    pub looping: Looping,
    /// Seconds from the held clip's start, in order.
    pub span: Option<(f32, f32)>,
    pub camera: ClipCamera,
}

impl Settings {
    /// The seconds playing loops over, for a clip ending at `end`.
    #[must_use]
    pub fn loop_range(&self, end: f32) -> Option<(f32, f32)> {
        match self.looping {
            Looping::Off => None,
            Looping::Whole => Some((0.0, end)),
            Looping::Span => self.span.or(Some((0.0, end))),
        }
    }
}

/// The clip held, as the timeline names it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeldClip {
    pub clip: ClipRef,
    pub title: String,
    pub note: Option<String>,
    /// Seconds from its start to its last frame.
    pub end: f32,
    pub timestep: f32,
    /// It has a camera of its own.
    pub camera: bool,
    /// It has a sound.
    pub voice: bool,
}

/// Where the held clip is, as the last frame left it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Playhead {
    pub frame: u32,
    /// Seconds from the clip's start.
    pub time: f32,
    pub playing: bool,
    /// The clip's camera drives the view's.
    pub clip_camera: bool,
}

/// Seconds from a review clip's start to its last frame.
#[must_use]
pub fn end_of(info: &ReviewClipInfo) -> f32 {
    info.length.saturating_sub(1) as f32 * info.timestep
}

/// One of the model's animations, as the list names it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Animation {
    pub name: String,
    pub length: u32,
    pub timestep: f32,
}

/// The clips the Clip instrument lists, `held` selected.
#[must_use]
pub fn list(facts: &Facts<'_>, held: Option<&ClipRef>, animations: &[Animation]) -> ClipList {
    let comments = |clip: u64| {
        facts
            .review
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
    let mut groups: Vec<ClipGroup> = Vec::new();
    for info in facts.clips {
        let item = ClipItem {
            clip: ClipRef::Review(info.clip),
            title: info.title.clone(),
            length_text: seconds(end_of(info)),
            sound: info.sound.is_some(),
            selected: held == Some(&ClipRef::Review(info.clip)),
            comments: comments(info.clip),
            note: info.note.clone(),
        };
        match groups.iter_mut().find(|g| g.version == info.version) {
            Some(group) => group.clips.push(item),
            None => groups.push(ClipGroup {
                version: info.version,
                heading: info
                    .version
                    .map_or_else(|| "No version".to_owned(), |v| facts.named(v)),
                clips: vec![item],
            }),
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.version.map_or(0, |v| v + 1)));
    let animations: Vec<ClipItem> = animations
        .iter()
        .filter(|a| a.length > 0 && a.timestep > 0.0)
        .map(|a| {
            let clip = ClipRef::Animation(a.name.clone());
            ClipItem {
                selected: held == Some(&clip),
                clip,
                title: a.name.clone(),
                length_text: seconds(a.length.saturating_sub(1) as f32 * a.timestep),
                sound: false,
                comments: 0,
                note: None,
            }
        })
        .collect();
    ClipList {
        empty: (groups.is_empty() && animations.is_empty()).then_some(NO_CLIPS),
        groups,
        animations,
    }
}

/// The person's comments on review clip `clip`, ending at `end`, as the
/// timeline marks them; `focused` is the thread being read.
#[must_use]
pub fn markers(
    threads: &[ReviewThread],
    clip: u64,
    end: f32,
    focused: Option<ThreadId>,
) -> Vec<Marker> {
    let mut markers = Vec::new();
    for thread in threads {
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

/// Where playing starts from `time`: from the start once played to the
/// end, and from the span's start when looping a span it is outside of.
#[must_use]
pub fn play_from(time: f32, looping: Option<(f32, f32)>, end: f32, timestep: f32) -> f32 {
    match looping {
        Some((a, b)) if time < a || time >= b - timestep * 0.5 => a,
        None if time >= end - timestep * 0.5 => 0.0,
        _ => time,
    }
}

/// The span a drag from `start` to `seconds` chooses on a clip ending at
/// `end`; `None` while it is still a press.
#[must_use]
pub fn dragged_span(start: f32, seconds: f32, end: f32, timestep: f32) -> Option<(f32, f32)> {
    let seconds = seconds.clamp(0.0, end);
    if (seconds - start).abs() < timestep * SPAN_FRAMES {
        return None;
    }
    Some((start.min(seconds), start.max(seconds)))
}

/// The transport for `held`, at `at`, with `markers` on its timeline.
#[must_use]
pub fn transport(
    held: &HeldClip,
    at: &Playhead,
    settings: &Settings,
    markers: Vec<Marker>,
) -> Transport {
    let length = held.end;
    let span = settings.span.map(|(from, to)| SpanView {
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
        active: settings.looping == looping,
        enabled,
    };
    let whole = length.ceil() as u32;
    let every = if whole > 12 { (whole / 6).max(1) } else { 1 };
    Transport {
        clip: held.clip.clone(),
        title: held.title.clone(),
        note: held.note.clone(),
        length,
        timestep: held.timestep,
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
            active: settings.speed == speed,
        }),
        loops: [
            loop_chip(Looping::Off, "Once", "Play once to the end", true),
            loop_chip(Looping::Whole, "Loop", "Loop the whole clip", true),
            loop_chip(
                Looping::Span,
                "Loop span",
                "Loop the span; drag on the timeline to choose one",
                settings.span.is_some(),
            ),
        ],
        span,
        camera: held.camera.then_some(CameraToggle {
            camera: if at.clip_camera {
                ClipCamera::Clip
            } else {
                ClipCamera::Mine
            },
            clip_label: "Clip camera",
            mine_label: "My camera",
            title: "Look through the clip's camera, or move your own",
        }),
        silent: (held.voice && settings.speed != Speed::Full).then_some(SILENT_SLOWED),
        markers,
        ticks: (0..=whole)
            .step_by(every as usize)
            .map(|s| Tick {
                time: s as f32,
                label: format!("{s} s"),
            })
            .filter(|tick| tick.time <= length + 1e-3)
            .collect(),
        comment: match (&held.clip, settings.span) {
            (ClipRef::Review(_), Some((from, to))) => format!("Comment on {}", span_text(from, to)),
            (ClipRef::Review(_), None) => format!("Comment at {}", seconds(at.time)),
            (ClipRef::Animation(_), _) => "Comment".to_owned(),
        },
        comment_title: "Comment where the timeline is (C)",
    }
}
