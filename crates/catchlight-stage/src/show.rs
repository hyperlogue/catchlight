//! The show: a thread that runs a performance at a steady rate, takes its
//! live inputs from whatever is tracking the performer, and reports to the
//! window.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use catchlight_core::{ModelFormat, load_model};
use catchlight_extension_animations::LiveInputs;

use crate::performance::Performance;
use crate::preview::Preview;

/// Frames drawn each second.
pub const RATE: u32 = 60;

/// The live inputs the next frame is posed from. Whatever tracks the
/// performer writes them; the show reads them once a frame.
pub type SharedInputs = Arc<Mutex<LiveInputs>>;

#[derive(Debug)]
enum Command {
    Open(PathBuf),
    /// The room the window has for the preview, in device pixels.
    PreviewRoom(u32, u32),
}

/// What the show tells the window.
#[derive(Debug)]
pub enum Report {
    Opened(PathBuf),
    Failed(String),
    Frame(PreviewFrame),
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
}

impl Show {
    /// Starts a show that draws `width` x `height` frames. It ends when the
    /// `Show` is dropped.
    #[must_use]
    pub fn start(width: u32, height: u32) -> Self {
        let (commands, received) = mpsc::channel();
        // Two frames deep: the window always finds the newest, and a slow
        // window costs the show nothing.
        let (reporter, reports) = async_channel::bounded(2);
        let inputs = SharedInputs::default();
        let stage = Stage {
            commands: received,
            reporter,
            inputs: Arc::clone(&inputs),
            size: (width, height),
            room: (width, height),
            running: None,
        };
        std::thread::Builder::new()
            .name("catchlight-show".into())
            .spawn(move || stage.run())
            .ok();
        Self {
            commands,
            reports,
            inputs,
        }
    }

    /// Performs the model file at `path` from the next frame on.
    pub fn open(&self, path: impl Into<PathBuf>) {
        self.commands.send(Command::Open(path.into())).ok();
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
}

struct Stage {
    commands: mpsc::Receiver<Command>,
    reporter: async_channel::Sender<Report>,
    inputs: SharedInputs,
    size: (u32, u32),
    room: (u32, u32),
    running: Option<(Performance, Preview)>,
}

impl Stage {
    fn run(mut self) {
        let frame = Duration::from_secs(1) / RATE;
        let mut inputs = LiveInputs::default();
        let mut last = Instant::now();
        let mut due = last;
        loop {
            loop {
                match self.commands.try_recv() {
                    Ok(Command::Open(path)) => self.open(&path),
                    Ok(Command::PreviewRoom(width, height)) => {
                        self.room = (width, height);
                        self.fit_preview();
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }

            let now = Instant::now();
            let dt = (now - last).as_secs_f32();
            last = now;
            if let Some((performance, preview)) = &mut self.running {
                inputs.clone_from(&self.inputs.lock().unwrap_or_else(PoisonError::into_inner));
                let drawn = performance.draw(dt, &inputs).and_then(|()| {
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

    fn open(&mut self, path: &Path) {
        let opened = std::fs::read(path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                load_model(&bytes, ModelFormat::Clm).map_err(|error| error.to_string())
            })
            .and_then(|model| {
                Performance::new(model, self.size.0, self.size.1).map_err(|error| error.to_string())
            });
        match opened {
            Ok(performance) => {
                let (device, queue) = performance.gpu();
                let preview = Preview::new(device, queue, 1, 1);
                self.running = Some((performance, preview));
                self.fit_preview();
                self.report(Report::Opened(path.to_owned()));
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
