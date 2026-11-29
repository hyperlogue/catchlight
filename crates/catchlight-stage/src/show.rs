//! The show: a thread that runs a performance at a steady rate, takes its
//! live inputs from whatever is tracking the performer, and reports to the
//! window.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use catchlight_core::{ModelFormat, load_model};
use catchlight_extension_animations::LiveInputs;
use catchlight_extension_humanoid::BodyRegions;

use crate::obs::{Gpu, Obs, ObsStatus};
use crate::performance::Performance;
use crate::preview::Preview;
use crate::shot::Shot;

/// Frames drawn each second.
pub const RATE: u32 = 60;

/// The live inputs the next frame is posed from. Whatever tracks the
/// performer writes them; the show reads them once a frame.
pub type SharedInputs = Arc<Mutex<LiveInputs>>;

#[derive(Debug)]
enum Command {
    Stop,
    Open(PathBuf),
    /// The room the window has for the preview, in device pixels.
    PreviewRoom(u32, u32),
    /// The size of the frames handed on, in pixels.
    Output(u32, u32),
    Shot(Shot),
}

/// What the show tells the window.
#[derive(Debug)]
pub enum Report {
    /// With where the model's body lies, so the window can offer only the
    /// shots it can frame.
    Opened(PathBuf, BodyRegions),
    Failed(String),
    Frame(PreviewFrame),
    /// [`Show::obs_status`] changed.
    Obs,
}

/// One frame for the window: tightly packed BGRA with straight alpha.
#[derive(Debug)]
pub struct PreviewFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Debug)]
pub struct Show {
    commands: mpsc::Sender<Command>,
    reports: async_channel::Receiver<Report>,
    inputs: SharedInputs,
    obs: Arc<Mutex<ObsStatus>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Show {
    /// Starts a show that draws `width` x `height` frames. It ends when the
    /// `Show` is stopped or dropped.
    #[must_use]
    pub fn start(width: u32, height: u32) -> Self {
        let (commands, received) = mpsc::channel();
        // Two frames deep: the window always finds the newest, and a slow
        // window costs the show nothing.
        let (reporter, reports) = async_channel::bounded(2);
        let inputs = SharedInputs::default();
        let obs = Arc::new(Mutex::new(ObsStatus::Waiting));
        let stage = Stage {
            commands: received,
            reporter,
            inputs: Arc::clone(&inputs),
            obs_status: Arc::clone(&obs),
            size: (width, height),
            room: (width, height),
            shot: Shot::default(),
            running: None,
        };
        let thread = std::thread::Builder::new()
            .name("catchlight-show".into())
            .spawn(move || stage.run())
            .ok();
        Self {
            commands,
            reports,
            inputs,
            obs,
            thread,
        }
    }

    /// Ends the show and waits until it has let go of the GPU and stopped
    /// listening for OBS, which removes its socket file. A process that
    /// exits without this leaves the file for the next start to clear.
    pub fn stop(&mut self) {
        self.commands.send(Command::Stop).ok();
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }

    /// Performs the model file at `path` from the next frame on.
    pub fn open(&self, path: impl Into<PathBuf>) {
        self.commands.send(Command::Open(path.into())).ok();
    }

    /// Draws `width` x `height` frames from the next frame on. Each OBS
    /// source takes the new size as it arrives.
    pub fn set_output(&self, width: u32, height: u32) {
        self.commands
            .send(Command::Output(width.max(1), height.max(1)))
            .ok();
    }

    /// Frames the puppet with `shot` from the next frame on, and any model
    /// opened later too.
    pub fn set_shot(&self, shot: Shot) {
        self.commands.send(Command::Shot(shot)).ok();
    }

    /// Tells the show how large the window can display the preview, in
    /// device pixels; frames are scaled to fit inside.
    pub fn set_preview_room(&self, width: u32, height: u32) {
        self.commands.send(Command::PreviewRoom(width, height)).ok();
    }

    #[must_use]
    pub fn reports(&self) -> async_channel::Receiver<Report> {
        self.reports.clone()
    }

    #[must_use]
    pub fn inputs(&self) -> SharedInputs {
        Arc::clone(&self.inputs)
    }

    /// Whether the show's frames are reaching OBS.
    #[must_use]
    pub fn obs_status(&self) -> ObsStatus {
        self.obs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Drop for Show {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Stage {
    commands: mpsc::Receiver<Command>,
    reporter: async_channel::Sender<Report>,
    inputs: SharedInputs,
    obs_status: Arc<Mutex<ObsStatus>>,
    size: (u32, u32),
    room: (u32, u32),
    shot: Shot,
    running: Option<(Performance, Preview)>,
}

impl Stage {
    fn run(mut self) {
        // One device for the show's whole life, opened so OBS can read its
        // frames; a model opened later draws on it.
        let gpu = pollster::block_on(Gpu::open());
        let mut obs = match &gpu {
            Ok(gpu) => Some(Obs::listen(gpu)),
            Err(error) => {
                self.set_obs_status(ObsStatus::Unavailable(format!("no GPU: {error}")));
                None
            }
        };
        let frame = Duration::from_secs(1) / RATE;
        let mut inputs = LiveInputs::default();
        let mut last = Instant::now();
        let mut due = last;
        loop {
            loop {
                match self.commands.try_recv() {
                    Ok(Command::Stop) | Err(TryRecvError::Disconnected) => return,
                    Ok(Command::Open(path)) => self.open(&path, gpu.as_ref()),
                    Ok(Command::PreviewRoom(width, height)) => {
                        self.room = (width, height);
                        self.fit_preview();
                    }
                    Ok(Command::Output(width, height)) => {
                        self.size = (width, height);
                        if let Some((performance, _)) = &mut self.running {
                            performance.resize(width, height);
                            performance.frame(&self.shot);
                        }
                        self.fit_preview();
                    }
                    Ok(Command::Shot(shot)) => {
                        self.shot = shot;
                        if let Some((performance, _)) = &mut self.running {
                            performance.frame(&shot);
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }

            let now = Instant::now();
            let dt = (now - last).as_secs_f32();
            last = now;
            if let Some((performance, preview)) = &mut self.running {
                inputs.clone_from(&self.inputs.lock().unwrap_or_else(PoisonError::into_inner));
                let drawn = performance.draw(dt, &inputs).and_then(|()| {
                    if let Some(obs) = &mut obs {
                        obs.send(performance.gpu().1, performance.target());
                    }
                    let (width, height) = preview.size();
                    Ok(PreviewFrame {
                        width,
                        height,
                        bgra: preview.capture(performance.target())?,
                    })
                });
                match drawn {
                    Ok(frame) => self.report(Report::Frame(frame)),
                    Err(error) => {
                        self.running = None;
                        self.report(Report::Failed(error.to_string()));
                    }
                }
            } else if let Some(obs) = &mut obs {
                obs.idle();
            }
            if let Some(obs) = &obs {
                self.set_obs_status(obs.status());
            }

            due += frame;
            match due.checked_duration_since(Instant::now()) {
                Some(wait) => std::thread::sleep(wait),
                // Running late: start counting from here, not from a debt.
                None => due = Instant::now(),
            }
        }
    }

    fn report(&self, report: Report) {
        // A full channel drops its oldest report, which is a stale frame.
        self.reporter.force_send(report).ok();
    }

    fn set_obs_status(&self, status: ObsStatus) {
        let mut shown = self
            .obs_status
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *shown != status {
            *shown = status;
            drop(shown);
            self.report(Report::Obs);
        }
    }

    fn open(&mut self, path: &Path, gpu: Result<&Gpu, &String>) {
        let opened = gpu
            .map_err(|error| format!("no GPU: {error}"))
            .and_then(|gpu| {
                let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
                let model =
                    load_model(&bytes, ModelFormat::Clm).map_err(|error| error.to_string())?;
                Performance::new(model, &gpu.device, &gpu.queue, self.size.0, self.size.1)
                    .map_err(|error| error.to_string())
            });
        match opened {
            Ok(mut performance) => {
                performance.frame(&self.shot);
                let regions = *performance.regions();
                let (device, queue) = performance.gpu();
                let preview = Preview::new(device, queue, 1, 1);
                self.running = Some((performance, preview));
                self.fit_preview();
                self.report(Report::Opened(path.to_owned(), regions));
            }
            Err(error) => self.report(Report::Failed(format!("{}: {error}", path.display()))),
        }
    }

    /// Sizes the preview to the largest frame-shaped rectangle in the room.
    fn fit_preview(&mut self) {
        let Some((_, preview)) = &mut self.running else {
            return;
        };
        let (width, height) = (f64::from(self.size.0), f64::from(self.size.1));
        let scale = (f64::from(self.room.0) / width)
            .min(f64::from(self.room.1) / height)
            .min(1.0);
        preview.resize((width * scale) as u32, (height * scale) as u32);
    }
}
