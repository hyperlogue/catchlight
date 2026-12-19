//! A clip held on a view: seeked on the fixed 60 Hz clock and put on the
//! view's puppet, so a paused moment always shows the same frame, whichever
//! frames came before it. The render thread moves a playing clip at each
//! frame's time; the UI thread pauses, seeks and loops it.

use std::sync::Arc;

use catchlight_core::Puppet;
use catchlight_editor_protocol::{Camera, CameraKey, camera_at};
use catchlight_editor_view::EditorView;
use catchlight_extension_animations::Clip;
use catchlight_player::{ClipSeek, Voice};

/// What a held clip plays: its lanes, its voice and its camera's keys.
#[derive(Debug)]
pub struct Played {
    pub clip: Clip,
    pub voice: Option<Voice>,
    /// In frame order; empty leaves the camera to the person.
    pub camera: Vec<CameraKey>,
}

impl Played {
    /// Seconds from the clip's start to its last frame.
    #[must_use]
    pub fn end(&self) -> f32 {
        time_of(&self.clip, self.clip.length.saturating_sub(1))
    }
}

/// Seconds from the clip's start to `frame`, to the microsecond, as
/// [`ClipSeek::time_of`] has it.
fn time_of(clip: &Clip, frame: u32) -> f32 {
    let micros = (f64::from(frame) * f64::from(clip.timestep) * 1e6).round();
    (micros / 1e6) as f32
}

/// Where the held clip is, as the last frame or change left it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipAt {
    /// Which hold this is; each clip held anew counts up.
    pub held: u64,
    pub frame: u32,
    /// Seconds from the clip's start.
    pub time: f32,
    pub playing: bool,
    /// The camera the clip put on the scene, while its camera drives it.
    pub camera: Option<Camera>,
    /// The clip's camera drives the scene's, as asked.
    pub clip_camera: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Motion {
    Paused {
        frame: u32,
    },
    /// From `from` seconds at `speed`; `since` is the render thread's time,
    /// in milliseconds, of the first frame drawn after it started.
    Playing {
        from: f32,
        speed: f32,
        since: Option<f64>,
    },
}

/// A [`Played`] clip held on an [`EditorView`]'s puppet, paused or playing.
pub struct ClipPlay {
    held: u64,
    played: Arc<Played>,
    seek: ClipSeek,
    /// The identity and generation of the model the seek plays on.
    made_for: (u64, u64),
    /// The view's own puppet, given back when the clip is let go.
    kept: Puppet,
    motion: Motion,
    /// Seconds it loops between while playing; `None` plays to the end and
    /// stops there.
    looping: Option<(f32, f32)>,
    camera: bool,
    /// The frame on the view's puppet.
    shown: Option<u32>,
    time: f32,
    put_camera: Option<Camera>,
}

impl std::fmt::Debug for ClipPlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClipPlay")
            .field("held", &self.held)
            .field("motion", &self.motion)
            .field("looping", &self.looping)
            .field("shown", &self.shown)
            .finish_non_exhaustive()
    }
}

impl ClipPlay {
    /// Holds `played` on `view` paused at the frame nearest `at`, keeping
    /// the view's own puppet to give back.
    pub fn new(held: u64, played: Arc<Played>, view: &EditorView, kept: Puppet, at: f32) -> Self {
        let model = view.model();
        let seek = ClipSeek::new(model, played.clip.clone(), played.voice.clone());
        let frame = seek.frame_at(at);
        Self {
            held,
            made_for: (model.identity(), model.generation()),
            played,
            seek,
            kept,
            motion: Motion::Paused { frame },
            looping: None,
            camera: false,
            shown: None,
            time: 0.0,
            put_camera: None,
        }
    }

    #[must_use]
    pub const fn played(&self) -> &Arc<Played> {
        &self.played
    }

    /// The view's own puppet, for the next clip held on the scene.
    #[must_use]
    pub fn into_kept(self) -> Puppet {
        self.kept
    }

    #[must_use]
    pub const fn at(&self) -> ClipAt {
        ClipAt {
            held: self.held,
            frame: match self.motion {
                Motion::Paused { frame } => frame,
                Motion::Playing { .. } => match self.shown {
                    Some(frame) => frame,
                    None => 0,
                },
            },
            time: self.time,
            playing: matches!(self.motion, Motion::Playing { .. }),
            camera: self.put_camera,
            clip_camera: self.camera,
        }
    }

    fn last(&self) -> u32 {
        self.played.clip.length.saturating_sub(1)
    }

    /// The frame showing at `seconds` while playing: the one begun last.
    fn frame_playing(&self, seconds: f32) -> u32 {
        let step = self.played.clip.timestep;
        if !(step > 0.0 && seconds.is_finite()) || seconds <= 0.0 {
            return 0;
        }
        // A frame's own time, given back, is that frame despite rounding.
        ((seconds / step + 1e-3).floor() as u32).min(self.last())
    }

    /// Pauses on the frame nearest `seconds`.
    pub fn seek_to(&mut self, seconds: f32) {
        self.motion = Motion::Paused {
            frame: self.seek.frame_at(seconds),
        };
    }

    pub fn pause_on(&mut self, frame: u32) {
        self.motion = Motion::Paused {
            frame: frame.min(self.last()),
        };
    }

    /// Plays on from `from` seconds at `speed`, from the next frame drawn.
    pub const fn play_from(&mut self, from: f32, speed: f32) {
        self.motion = Motion::Playing {
            from,
            speed,
            since: None,
        };
    }

    pub const fn set_looping(&mut self, looping: Option<(f32, f32)>) {
        self.looping = looping;
    }

    pub const fn set_camera(&mut self, camera: bool) {
        self.camera = camera;
        if !camera {
            self.put_camera = None;
        }
    }

    /// Puts the clip's frame for `now_ms`, a time on the render thread's
    /// clock, on the view's puppet; with no time a playing clip stays on
    /// the frame it shows. Answers whether it plays on, and the camera it
    /// puts on the scene.
    pub fn step(&mut self, view: &mut EditorView, now_ms: Option<f64>) -> bool {
        let model = view.model();
        let current = (model.identity(), model.generation());
        if current != self.made_for {
            // An edit landed: the clip plays on the model as it is now.
            self.seek = ClipSeek::new(model, self.played.clip.clone(), self.played.voice.clone());
            self.made_for = current;
            self.shown = None;
        }
        let end = self.played.end();
        let frame = match (&mut self.motion, now_ms) {
            (Motion::Paused { frame }, _) => {
                let frame = *frame;
                self.time = self.seek.time_of(frame);
                frame
            }
            // Not yet started on the render thread's clock: it shows where
            // it starts.
            (
                Motion::Playing {
                    from, since: None, ..
                },
                None,
            ) => {
                let from = *from;
                self.time = from;
                self.frame_playing(from)
            }
            (Motion::Playing { from, .. }, None) => match self.shown {
                Some(frame) => frame,
                None => {
                    let from = *from;
                    self.time = from;
                    self.frame_playing(from)
                }
            },
            (Motion::Playing { from, speed, since }, Some(now)) => {
                let since = *since.get_or_insert(now);
                let mut time = *from + ((now - since) / 1000.0) as f32 * *speed;
                match self.looping {
                    Some((a, b)) if b > a && time > b => time = a + (time - b) % (b - a),
                    None if time >= end => {
                        self.time = end;
                        self.motion = Motion::Paused { frame: self.last() };
                        return self.step(view, None);
                    }
                    _ => {}
                }
                self.time = time;
                self.frame_playing(time)
            }
        };
        if self.shown != Some(frame) {
            let model = view.model();
            let puppet = self.seek.seek(model, frame);
            view.puppet_mut().clone_from(puppet);
            self.shown = Some(frame);
        }
        self.put_camera = if self.camera {
            camera_at(&self.played.camera, frame as f32)
        } else {
            None
        };
        matches!(self.motion, Motion::Playing { .. })
    }
}
