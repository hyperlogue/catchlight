//! The show: a thread that runs a performance at a steady rate, takes its
//! live inputs from whatever is tracking the performer, and reports to the
//! window.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use catchlight_extension_animations::LiveInputs;
use catchlight_player::Playback;
use catchlight_ui::viewport::ViewportTarget;
use catchlight_wgpu::CameraTransition;
use glam::Vec2;

use crate::obs::{Gpu, Obs, ObsStatus};
use crate::performance::Performance;
use crate::present::Presenter;
use crate::shot::{Shot, Subjects};

/// Frames drawn each second.
pub const RATE: u32 = 60;

/// The live inputs the next frame is posed from. Whatever tracks the
/// performer writes them; the show reads them once a frame.
pub type SharedInputs = Arc<Mutex<LiveInputs>>;

#[derive(Debug)]
enum Command {
    Stop,
    Open(PathBuf),
    /// sRGB-encoded.
    PreviewBackground([f32; 3]),
    /// The size of the frames handed on, in pixels.
    Output(u32, u32),
    Shot(Shot, CameraTransition),
    Pan(Vec2, CameraTransition),
    Zoom(f32, CameraTransition),
    Follow(bool, CameraTransition),
}

/// What the show tells the window.
#[derive(Debug)]
pub enum Report {
    /// With where the model's body lies, so the window can offer only the
    /// shots it can frame.
    Opened(PathBuf, Subjects),
    Failed(String),
    /// The viewport the show was given cannot be presented to, for this
    /// reason. The show runs on without a preview.
    PreviewUnavailable(String),
    /// [`Show::obs_status`] changed.
    Obs,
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
    /// Starts a show that draws `width` x `height` frames and presents them
    /// to `viewport`, if it has one. It ends when the `Show` is stopped or
    /// dropped.
    #[must_use]
    pub fn start(width: u32, height: u32, viewport: Option<ViewportTarget>) -> Self {
        let (commands, received) = mpsc::channel();
        // Reports are rare, so a slow window neither stalls the show nor
        // loses one.
        let (reporter, reports) = async_channel::unbounded();
        let inputs = SharedInputs::default();
        let obs = Arc::new(Mutex::new(ObsStatus::Waiting));
        let stage = Stage {
            commands: received,
            reporter,
            inputs: Arc::clone(&inputs),
            obs_status: Arc::clone(&obs),
            size: (width, height),
            shot: Shot::default(),
            running: None,
            viewport,
            presenter: None,
            background: [0.0; 3],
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
        self.move_to_shot(shot, CameraTransition::CUT);
    }

    pub fn move_to_shot(&self, shot: Shot, transition: CameraTransition) {
        self.commands.send(Command::Shot(shot, transition)).ok();
    }

    /// Move the puppet by a fraction of the frame's height, Y up.
    pub fn pan(&self, by: Vec2, transition: CameraTransition) {
        self.commands.send(Command::Pan(by, transition)).ok();
    }

    pub fn zoom(&self, factor: f32, transition: CameraTransition) {
        self.commands.send(Command::Zoom(factor, transition)).ok();
    }

    pub fn set_follow(&self, follow: bool, transition: CameraTransition) {
        self.commands.send(Command::Follow(follow, transition)).ok();
    }

    /// What shows around and through the frame in the viewport, in
    /// sRGB-encoded values.
    pub fn set_preview_background(&self, background: [f32; 3]) {
        self.commands
            .send(Command::PreviewBackground(background))
            .ok();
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
    shot: Shot,
    running: Option<Performance>,
    /// The viewport to present to, until the presenter takes it.
    viewport: Option<ViewportTarget>,
    presenter: Option<Presenter>,
    background: [f32; 3],
}

impl Stage {
    fn run(mut self) {
        // One device for the show's whole life, opened so OBS can read its
        // frames; a model opened later draws on it.
        let viewport = self.viewport.take();
        let (gpu, surface) = match pollster::block_on(Gpu::open(viewport.as_ref())) {
            Ok((gpu, surface)) => (Ok(gpu), surface),
            Err(error) => (Err(error), None),
        };
        let mut obs = match &gpu {
            Ok(gpu) => Some(Obs::listen(gpu)),
            Err(error) => {
                self.set_obs_status(ObsStatus::Unavailable(format!("no GPU: {error}")));
                None
            }
        };
        if viewport.is_some() {
            let started = match (&gpu, surface) {
                (Err(error), _) => Err(format!("no GPU: {error}")),
                (Ok(_), None) => Err("the viewport has no surface".to_owned()),
                (Ok(gpu), Some(surface)) => surface
                    .map_err(|error| error.to_string())
                    .and_then(|surface| Presenter::start(gpu, surface, self.background)),
            };
            match started {
                Ok(presenter) => self.presenter = Some(presenter),
                Err(why) => self.report(Report::PreviewUnavailable(why)),
            }
        }
        let frame = Duration::from_secs(1) / RATE;
        let mut inputs = LiveInputs::default();
        let mut last = Instant::now();
        let mut due = last;
        loop {
            loop {
                match self.commands.try_recv() {
                    Ok(Command::Stop) | Err(TryRecvError::Disconnected) => return,
                    Ok(Command::Open(path)) => self.open(&path, gpu.as_ref()),
                    Ok(Command::PreviewBackground(background)) => {
                        self.background = background;
                        if let Some(presenter) = &self.presenter {
                            presenter.set_background(background);
                        }
                    }
                    Ok(Command::Output(width, height)) => {
                        self.size = (width, height);
                        if let Some(performance) = &mut self.running {
                            performance.resize(width, height);
                            if !performance.uses_authored_camera() {
                                performance.frame(&self.shot);
                            }
                        }
                    }
                    Ok(Command::Shot(shot, transition)) => self.move_to(shot, transition),
                    Ok(Command::Pan(by, transition)) => {
                        self.move_to(self.adjustment_origin(transition).panned(by), transition);
                    }
                    Ok(Command::Zoom(factor, transition)) => {
                        self.move_to(
                            self.adjustment_origin(transition).zoomed(factor),
                            transition,
                        );
                    }
                    Ok(Command::Follow(follow, transition)) => {
                        self.move_to(
                            Shot {
                                follow,
                                ..self.shot.clone()
                            },
                            transition,
                        );
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }

            let now = Instant::now();
            let dt = (now - last).as_secs_f32();
            last = now;
            if let Some(performance) = &mut self.running {
                inputs.clone_from(&self.inputs.lock().unwrap_or_else(PoisonError::into_inner));
                performance.aim(&mut inputs.controls);
                match performance.draw(dt, &inputs) {
                    Ok(()) => {
                        if let Some(obs) = &mut obs {
                            obs.send(performance.gpu().1, performance.target());
                        }
                        if let Some(presenter) = &self.presenter {
                            presenter.show(performance.target());
                        }
                    }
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

    fn adjustment_origin(&self, transition: CameraTransition) -> Shot {
        // Direct gestures track the view. Repeated animated adjustments
        // accumulate on the requested destination.
        if transition.duration.is_zero()
            && let Some(performance) = &self.running
        {
            return performance.displayed_shot();
        }
        self.shot.clone()
    }

    fn move_to(&mut self, shot: Shot, transition: CameraTransition) {
        if self
            .running
            .as_mut()
            .is_none_or(|p| p.move_to_shot(&shot, transition))
        {
            self.shot = shot;
        }
    }

    fn report(&self, report: Report) {
        self.reporter.try_send(report).ok();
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
                if path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("json"))
                {
                    let recipe: catchlight_extension_scene::Recipe =
                        serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                    let root = path.canonicalize().map_err(|e| e.to_string())?;
                    let root = root.parent().ok_or("missing recipe directory")?;
                    let mut models = catchlight_core::SortedMap::new();
                    for (key, file) in &recipe.assets {
                        let local = Path::new(file);
                        if !local
                            .components()
                            .all(|c| matches!(c, std::path::Component::Normal(_)))
                            || !local
                                .extension()
                                .is_some_and(|s| s.eq_ignore_ascii_case("clm"))
                        {
                            return Err(format!("expected a relative CLM asset for {key}"));
                        }
                        let asset = root
                            .join(local)
                            .canonicalize()
                            .map_err(|e| format!("{file} {e}"))?;
                        if !asset.starts_with(root) {
                            return Err(format!("asset outside recipe folder {file}"));
                        }
                        let data = std::fs::read(asset).map_err(|e| e.to_string())?;
                        models.insert(
                            key.clone(),
                            Playback::from_clm(&data)
                                .map_err(|e| format!("{file} {e}"))?
                                .model()
                                .clone(),
                        );
                    }
                    return Performance::from_recipe(
                        &recipe,
                        &models,
                        &gpu.device,
                        &gpu.queue,
                        self.size.0,
                        self.size.1,
                    )
                    .map_err(|e| e.to_string());
                }
                let model = Playback::from_clm(&bytes)
                    .map_err(|e| e.to_string())?
                    .model()
                    .clone();
                Performance::new(model, &gpu.device, &gpu.queue, self.size.0, self.size.1)
                    .map_err(|error| error.to_string())
            });
        match opened {
            Ok(mut performance) => {
                if !performance.uses_authored_camera() {
                    performance.frame(&self.shot);
                }
                let subjects = performance.subjects().clone();
                self.running = Some(performance);
                self.report(Report::Opened(path.to_owned(), subjects));
            }
            Err(error) => self.report(Report::Failed(format!("{}: {error}", path.display()))),
        }
    }
}
