//! What a replica plays when a clip holds its puppet: a review clip as the
//! host gives it, or one of the model's own animations, as the native
//! Editor builds them.

use catchlight_core::Model;
use catchlight_editor_protocol::{Camera, ReviewClip};
use catchlight_editor_server::lanes_of;
use catchlight_editor_view::room::clip_play::{ClipAt, Played};
use catchlight_extension_animations::{Animations, Clip};
use catchlight_player::read_wav;
use serde::Serialize;

/// `review_json` is a [`ReviewClip`] as `review_clip_get` answers it; `wav`
/// the bytes of its sound. A sound that does not read is dropped, as the
/// native Editor drops it, and [`ClipStatus::has_voice`] says so.
pub fn review_played(review_json: &str, wav: Option<&[u8]>) -> Result<Played, String> {
    let review: ReviewClip =
        serde_json::from_str(review_json).map_err(|e| format!("not a review clip: {e}"))?;
    let lanes =
        lanes_of(&review.lanes).map_err(|e| format!("“{}” cannot be played: {e}", review.title))?;
    Ok(Played {
        clip: Clip {
            name: review.title,
            timestep: review.timestep,
            length: review.length,
            lead_in: None,
            lead_out: None,
            lanes,
        },
        voice: wav.and_then(|bytes| read_wav(bytes).ok()),
        camera: review.camera,
    })
}

pub fn animation_played(model: &Model, name: &str) -> Result<Played, String> {
    let clip = model
        .extension::<Animations>()
        .ok()
        .and_then(|animations| animations.clip(name))
        .filter(|c| c.length > 0 && c.timestep > 0.0)
        .ok_or_else(|| format!("The animation “{name}” could not be played."))?;
    Ok(Played {
        clip,
        voice: None,
        camera: Vec::new(),
    })
}

/// A held clip's [`ClipAt`] with what the page needs of the clip itself,
/// as JSON.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipStatus {
    pub held: u64,
    pub frame: u32,
    /// Seconds from the clip's start.
    pub time: f32,
    pub playing: bool,
    /// The camera the clip puts on the scene, while its camera drives it.
    pub camera: Option<Camera>,
    pub clip_camera: bool,
    /// Seconds from the clip's start to its last frame.
    pub end: f32,
    /// Seconds per frame.
    pub timestep: f32,
    /// In frames.
    pub length: u32,
    pub has_camera: bool,
    pub has_voice: bool,
}

impl ClipStatus {
    pub(crate) fn of(played: &Played, at: ClipAt) -> Self {
        Self {
            held: at.held,
            frame: at.frame,
            time: at.time,
            playing: at.playing,
            camera: at.camera,
            clip_camera: at.clip_camera,
            end: played.end(),
            timestep: played.clip.timestep,
            length: played.clip.length,
            has_camera: !played.camera.is_empty(),
            has_voice: played.voice.is_some(),
        }
    }
}
