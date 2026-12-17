//! The animations panel: the model's clips, each played in this tab only.
//!
//! The React editor's `animations-panel.tsx` is the record of what it shows
//! and does.

use catchlight_core::extension::Extension;
use catchlight_editor_protocol::{ClipInfo, Command, LaneTargetInfo, ResponseBody, SessionId};
use catchlight_extension_animations::Animations;

use super::official::{EmptyState, ExtensionWarnings, Unread, Warned, plural, read_official};
use crate::notices::NoticeLevel;
use crate::replica::Replica;
use crate::workbench::Workbench;

const NO_CLIPS: EmptyState = EmptyState {
    icon: "film",
    title: "No animations",
    text: "Animations come from an import or the command line. Once the model has one, play it \
           here.",
};

/// The animations panel's working state on a replica: none, since what
/// plays is posing on the scene.
#[derive(Debug, Default)]
pub struct State {}

#[derive(Debug, Clone, PartialEq)]
pub enum AnimationsView {
    Unread(Unread),
    Read(AnimationsPanel),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnimationsPanel {
    pub warnings: ExtensionWarnings,
    pub clips: Vec<ClipRow>,
    /// While the model has no clip.
    pub empty: Option<EmptyState>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClipRow {
    pub name: String,
    pub playing: bool,
    /// The play button's label: "Play walk" or "Stop walk".
    pub action: String,
    /// What its lanes drive, as in "3 params, 2 controls, 1 viseme".
    pub lanes: String,
    /// In seconds.
    pub length: f32,
    /// As in "1.20 s"; a playing clip shows its [`Playhead`] instead.
    pub length_text: String,
    /// The warnings about the params its lanes drive, for the mark on the
    /// row.
    pub warnings: Vec<String>,
}

/// Where the playing clip is. It moves every frame without an edit.
#[derive(Debug, Clone, PartialEq)]
pub struct Playhead {
    pub name: String,
    /// Seconds from the clip's start.
    pub time: f32,
    /// In seconds.
    pub length: f32,
    /// Whole frames from the clip's start.
    pub frame: u32,
    /// As in "0.50 s / 1.20 s".
    pub text: String,
    /// As in "frame 12".
    pub frame_text: String,
}

fn seconds(s: f32) -> String {
    format!("{s:.2} s")
}

/// The clip's length in seconds.
#[must_use]
pub fn clip_seconds(clip: &ClipInfo) -> f32 {
    clip.length as f32 * clip.timestep
}

/// What a clip's lanes drive, by kind, as in "3 params, 2 controls, 1
/// viseme".
#[must_use]
pub fn describe_lanes(clip: &ClipInfo) -> String {
    let mut count = [0usize; 4];
    for lane in &clip.lanes {
        count[match lane.target {
            LaneTargetInfo::Param { .. } => 0,
            LaneTargetInfo::Control { .. } => 1,
            LaneTargetInfo::Expression { .. } => 2,
            LaneTargetInfo::Viseme { .. } => 3,
        }] += 1;
    }
    let parts: Vec<String> = count
        .iter()
        .zip(["param", "control", "expression", "viseme"])
        .filter(|(n, _)| **n > 0)
        .map(|(n, kind)| plural(*n, kind))
        .collect();
    if parts.is_empty() {
        "No lanes".to_owned()
    } else {
        parts.join(", ")
    }
}

fn clips(replica: &Replica) -> Result<Vec<ClipInfo>, Unread> {
    let session = replica.session();
    let body = read_official(replica, &Command::ClipList { session }, "animations")?;
    Ok(match body.as_deref() {
        Some(ResponseBody::Clips { clips }) => clips.clone(),
        _ => Vec::new(),
    })
}

impl Replica {
    /// What the animations panel shows now. The playing clip's place is
    /// [`Self::playhead`], read apart since it moves every frame.
    #[must_use]
    pub fn animations(&self) -> AnimationsView {
        let clips = match clips(self) {
            Ok(clips) => clips,
            Err(unread) => return AnimationsView::Unread(unread),
        };
        let warned = Warned::of(self, Animations::KEY);
        let playing = self.playing().map(|p| p.name);
        AnimationsView::Read(AnimationsPanel {
            empty: clips.is_empty().then_some(NO_CLIPS),
            clips: clips
                .iter()
                .map(|clip| {
                    let on = playing.as_deref() == Some(clip.name.as_str());
                    ClipRow {
                        name: clip.name.clone(),
                        playing: on,
                        action: format!("{} {}", if on { "Stop" } else { "Play" }, clip.name),
                        lanes: describe_lanes(clip),
                        length: clip_seconds(clip),
                        length_text: seconds(clip_seconds(clip)),
                        warnings: warned.on(clip.lanes.iter().filter_map(|l| match &l.target {
                            LaneTargetInfo::Param { param } => Some(param),
                            _ => None,
                        })),
                    }
                })
                .collect(),
            warnings: warned.list,
        })
    }

    /// Where the playing clip is now; `None` while none plays. The render
    /// thread moves it each frame it ticks the scene, which moves no
    /// [`Workbench::changes`].
    #[must_use]
    pub fn playhead(&self) -> Option<Playhead> {
        let at = self.playing()?;
        let length = clips(self)
            .ok()?
            .iter()
            .find(|c| c.name == at.name)
            .map(clip_seconds)?;
        let frame = at.frame.floor().max(0.0) as u32;
        Some(Playhead {
            text: format!("{} / {}", seconds(at.time), seconds(length)),
            frame_text: format!("frame {frame}"),
            name: at.name,
            time: at.time,
            length,
            frame,
        })
    }
}

impl Workbench {
    /// Stops the clip if it plays, else plays it from its start, on the
    /// model on show, or on both sides of a compare at once while their
    /// time is linked. Posing, never an edit. Returns whether it plays now.
    pub fn toggle_clip(&mut self, session: SessionId, name: &str) -> bool {
        let Some(replica) = self.shown(session) else {
            return false;
        };
        let stop = replica.playing().is_some_and(|p| p.name == name);
        let mut played = false;
        let stepped = self.in_step(session, |replica| {
            if stop {
                replica.stop();
            } else {
                played |= replica.play(name);
            }
        });
        if stop || stepped.is_err() {
            return false;
        }
        if played {
            return true;
        }
        self.notify(
            NoticeLevel::Error,
            Some(session),
            format!("The animation “{name}” could not be played."),
        );
        false
    }
}
