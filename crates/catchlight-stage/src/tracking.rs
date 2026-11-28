//! Tracking: a thread that follows the performer's face through a source of
//! frames and writes what it sees as the show's live controls.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use catchlight_extension_humanoid::ControlValues;
use catchlight_tracking::{FaceTracker, Frame, OneEuro};

use crate::camera::{Frames, RgbFrame};
use crate::show::SharedInputs;

/// Head turns are steadied hard at rest; the face follows faster.
const HEAD: OneEuro = OneEuro::new(1.0, 0.6);
const FACE: OneEuro = OneEuro::new(1.5, 1.0);
/// The share of a pose kept each frame once the face is lost, so the puppet
/// settles to rest instead of snapping there.
const LOST_DECAY: f32 = 0.85;

/// How tracking is going, for the window to say.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Starting,
    Tracking,
    /// Frames are arriving with no face in them.
    NoFace,
    Stopped,
    Failed(String),
}

#[derive(Debug, Default)]
struct Shared {
    stop: AtomicBool,
    mirrored: AtomicBool,
    status: Mutex<Status>,
}

/// Tracking in progress. It stops when dropped.
#[derive(Debug)]
pub struct Tracking {
    shared: Arc<Shared>,
}

impl Tracking {
    /// Starts following the frames `open` yields, posing `inputs`. `open`
    /// runs on the tracking thread, as a camera must be used where it was
    /// opened.
    pub fn start<F: Frames>(
        open: impl FnOnce() -> Result<F, String> + Send + 'static,
        inputs: SharedInputs,
        mirrored: bool,
    ) -> Self {
        let shared = Arc::new(Shared {
            mirrored: AtomicBool::new(mirrored),
            ..Shared::default()
        });
        let thread = Arc::clone(&shared);
        let spawned = std::thread::Builder::new()
            .name("catchlight-tracking".into())
            .spawn(move || {
                let ended = follow(open, &inputs, &thread);
                clear(&inputs);
                thread.say(match ended {
                    Ok(()) => Status::Stopped,
                    Err(problem) => Status::Failed(problem),
                });
            });
        if let Err(error) = spawned {
            shared.say(Status::Failed(error.to_string()));
        }
        Self { shared }
    }

    /// Whether the puppet moves as the performer's reflection.
    pub fn set_mirrored(&self, mirrored: bool) {
        self.shared.mirrored.store(mirrored, Ordering::Relaxed);
    }

    #[must_use]
    pub fn status(&self) -> Status {
        self.shared
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Drop for Tracking {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

impl Shared {
    fn say(&self, status: Status) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
    }
}

fn clear(inputs: &SharedInputs) {
    inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .controls
        .clear();
}

fn follow<F: Frames>(
    open: impl FnOnce() -> Result<F, String>,
    inputs: &SharedInputs,
    shared: &Shared,
) -> Result<(), String> {
    let mut frames = open()?;
    let mut tracker = FaceTracker::new().map_err(|e| e.to_string())?;
    let mut frame = RgbFrame {
        width: 0,
        height: 0,
        pixels: Vec::new(),
    };
    let mut steady: BTreeMap<String, OneEuro> = BTreeMap::new();
    let mut pose = ControlValues::new();
    let started = Instant::now();
    let mut last = 0.0;

    while !shared.stop.load(Ordering::Relaxed) {
        if frames.next(&mut frame)?.is_none() {
            break;
        }
        let seconds = started.elapsed().as_secs_f64();
        let dt = (seconds - last) as f32;
        last = seconds;
        let seen = Frame::new(frame.width, frame.height, &frame.pixels)
            .and_then(|frame| tracker.track(&frame, seconds))
            .map_err(|e| e.to_string())?;

        if let Some(face) = seen {
            let mirrored = shared.mirrored.load(Ordering::Relaxed);
            let seen = face.controls(mirrored);
            pose.clear();
            for (name, value) in seen.iter() {
                // A blink is over in a few frames: any smoothing drags it.
                let value = if name.ends_with("_open") {
                    value
                } else {
                    let kind = if name.starts_with("head_") {
                        HEAD
                    } else {
                        FACE
                    };
                    steady
                        .entry(name.to_owned())
                        .or_insert(kind)
                        .filter(value, dt)
                };
                pose.set(name, value);
            }
            shared.say(Status::Tracking);
        } else {
            let fading: Vec<(String, f32)> = pose
                .iter()
                .map(|(name, value)| (name.to_owned(), value * LOST_DECAY))
                .collect();
            pose.clear();
            for (name, value) in fading.iter().filter(|(_, value)| value.abs() > 0.01) {
                pose.set(name, *value);
            }
            steady.clear();
            shared.say(Status::NoFace);
        }
        inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .controls
            .clone_from(&pose);
    }
    Ok(())
}
