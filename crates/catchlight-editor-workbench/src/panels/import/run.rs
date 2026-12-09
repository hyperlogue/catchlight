//! Creating a character on a job: split, draw in parallel, rig. Each task
//! records when it ran and how it ended, for the Create stage to list.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use catchlight_editor_protocol::{
    Command, ErrorCode, ExpressionArtKind, ImageService, Reply, Request, ResponseBody, RigOptions,
    SessionId, SessionSource,
};
use catchlight_editor_server::{Attachments, Editor, SplitBody, SplitStep};

use super::{ArtDrawer, Drawing, Layers, art_attachment, attachments, file_key};
use crate::clock::Clock;
use crate::inbox::{Inbox, Message};
use crate::workbench::Refusal;

/// A step of creating a character, as the Create stage lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Body,
    /// The face's layers, and putting all the layers together.
    Face,
    Picture(ExpressionArtKind),
    Rig,
}

impl Task {
    /// How long the task usually takes. Pictures are drawn in parallel.
    #[must_use]
    pub const fn expected(self) -> Duration {
        Duration::from_secs(match self {
            Self::Body => 135,
            Self::Face => 70,
            Self::Picture(_) => 45,
            Self::Rig => 45,
        })
    }
}

/// What went wrong with a task, in plain words, with the service's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub title: String,
    /// A page that fixes it, as its label and address.
    pub link: Option<(&'static str, &'static str)>,
    /// What the service or the host said.
    pub said: String,
    pub code: ErrorCode,
}

pub(super) const fn service_name(service: ImageService) -> &'static str {
    match service {
        ImageService::OpenAi => "OpenAI",
        ImageService::Gemini => "Gemini",
    }
}

/// The server keeps this before a reason an image service gave that is
/// none of the kinds it has a code for.
const SERVICE_SAID: &str = "the image edit failed: ";

impl Problem {
    pub(super) fn of(task: Task, service: ImageService, refusal: &Refusal) -> Self {
        let name = service_name(service);
        let from_service = matches!(
            refusal.code,
            ErrorCode::ImageKey | ErrorCode::ImageCredit | ErrorCode::ImageBusy
        );
        let (title, link) = match refusal.code {
            ErrorCode::ImageKey => (format!("{name} did not accept the key."), None),
            ErrorCode::ImageCredit => (
                format!("Your {name} account is out of credit."),
                Some(match service {
                    ImageService::Gemini => (
                        "Open billing in Google AI Studio ↗",
                        "https://aistudio.google.com/",
                    ),
                    ImageService::OpenAi => (
                        "Open billing at OpenAI ↗",
                        "https://platform.openai.com/settings/organization/billing",
                    ),
                }),
            ),
            ErrorCode::ImageBusy => (format!("{name} is busy right now."), None),
            _ => (format!("{} did not finish.", task_doing(task)), None),
        };
        let message = refusal.message.trim();
        let said = match message.strip_prefix(SERVICE_SAID) {
            Some(said) => Some(said),
            None if from_service => Some(message),
            None => None,
        };
        let said = said.map_or_else(
            || message.to_owned(),
            |said| {
                let (said, status) = split_status(said);
                let status = status.map_or_else(String::new, |s| format!(" ({s})"));
                format!("{name} said: “{said}”{status}")
            },
        );
        Self {
            title,
            link,
            said,
            code: refusal.code,
        }
    }
}

/// `text` without the " (status 402)" the server ends a refusal with.
fn split_status(text: &str) -> (&str, Option<&str>) {
    if let Some(open) = text.rfind(" (status ")
        && let Some(status) = text[open + 9..].strip_suffix(')')
        && !status.is_empty()
        && status.bytes().all(|b| b.is_ascii_digit())
    {
        return (&text[..open], Some(status));
    }
    (text, None)
}

pub(super) const fn task_title(task: Task) -> &'static str {
    match task {
        Task::Body => "Body layers",
        Task::Face => "Face layers",
        Task::Picture(kind) => picture_title(kind),
        Task::Rig => "Build the rig",
    }
}

/// The task as the subject of a sentence.
const fn task_doing(task: Task) -> &'static str {
    match task {
        Task::Rig => "Building the rig",
        task => task_title(task),
    }
}

pub(super) const fn picture_title(kind: ExpressionArtKind) -> &'static str {
    match kind {
        ExpressionArtKind::MouthSheet => "Mouth shapes",
        ExpressionArtKind::ClosedEyes => "Closed eyes",
        ExpressionArtKind::HeadGraph => "Head turns",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskState {
    Waiting,
    Running { since: Instant },
    Done { took: Duration },
    Failed(Problem),
}

/// Every task of the latest run, in order, shared with its job.
pub(super) type Tasks = Arc<Mutex<Vec<(Task, TaskState)>>>;

pub(super) fn tasks_of(tasks: &Tasks) -> Vec<(Task, TaskState)> {
    tasks.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// What each picture comes to before rigging.
#[derive(Debug, Clone)]
pub(super) enum Plan {
    Without,
    Have(Arc<[u8]>),
    Draw,
}

/// What a run rigs from.
#[derive(Debug, Clone)]
pub(super) enum Source {
    Layers(Layers),
    /// Split first.
    Drawing(Drawing),
}

#[derive(Debug)]
pub(super) enum Rigged {
    /// With the warnings the host gave.
    Session(SessionId, Vec<String>),
    Cancelled,
    /// A task failed; its record says why.
    Failed,
}

#[derive(Debug)]
pub(super) struct Outcome {
    /// The drawing's layers, when this run split it.
    pub split: Option<Layers>,
    /// What was drawn, or why not.
    pub drawn: Vec<(ExpressionArtKind, Result<Vec<u8>, Refusal>)>,
    pub rigged: Rigged,
}

impl Outcome {
    const fn stopped(split: Option<Layers>, rigged: Rigged) -> Self {
        Self {
            split,
            drawn: Vec::new(),
            rigged,
        }
    }
}

/// The run's job.
pub(super) struct Running<'a> {
    pub host: &'a Editor,
    pub drawer: &'a dyn ArtDrawer,
    pub service: ImageService,
    pub body: &'a Mutex<Option<SplitBody>>,
    pub inbox: &'a Inbox,
    pub tasks: &'a Tasks,
    pub clock: &'a dyn Clock,
    pub cancel: &'a AtomicBool,
}

impl Running<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn set(&self, task: Task, state: impl FnOnce(&TaskState) -> TaskState) {
        let mut tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, at)) = tasks.iter_mut().find(|(t, _)| *t == task) {
            *at = state(at);
        }
        drop(tasks);
        self.inbox.push(Message::Progress);
    }

    fn start(&self, task: Task) {
        let since = self.clock.now();
        self.set(task, |_| TaskState::Running { since });
    }

    fn finish(&self, task: Task) {
        let now = self.clock.now();
        self.set(task, |at| match at {
            TaskState::Running { since } => TaskState::Done {
                took: now.saturating_duration_since(*since),
            },
            other => other.clone(),
        });
    }

    fn fail(&self, task: Task, refusal: &Refusal) {
        let problem = Problem::of(task, self.service, refusal);
        self.set(task, |_| TaskState::Failed(problem));
    }

    /// A task stopped part way is to run again.
    fn stop(&self, task: Task) {
        self.set(task, |at| match at {
            TaskState::Running { .. } => TaskState::Waiting,
            other => other.clone(),
        });
    }

    fn running(&self) -> Option<Task> {
        let tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        tasks
            .iter()
            .find(|(_, at)| matches!(at, TaskState::Running { .. }))
            .map(|(task, _)| *task)
    }

    pub fn import(
        &self,
        source: Source,
        title: &str,
        plan: Vec<(ExpressionArtKind, Plan)>,
        options: RigOptions,
    ) -> Outcome {
        let (layers, split) = match source {
            Source::Layers(layers) => (layers, None),
            Source::Drawing(drawing) => match self.split(drawing) {
                Ok(Some(layers)) => (layers.clone(), Some(layers)),
                Ok(None) => return Outcome::stopped(None, Rigged::Cancelled),
                Err(()) => return Outcome::stopped(None, Rigged::Failed),
            },
        };
        if self.cancelled() {
            return Outcome::stopped(split, Rigged::Cancelled);
        }
        let drawn = self.draw(&layers, &plan);
        let mut artwork = attachments(&layers.artwork);
        let mut missing = false;
        for (kind, plan) in plan {
            let bytes = match plan {
                Plan::Without => continue,
                Plan::Have(bytes) => Some(bytes.to_vec()),
                Plan::Draw => drawn
                    .iter()
                    .find(|(k, _)| *k == kind)
                    .and_then(|(_, d)| d.as_ref().ok().cloned()),
            };
            match bytes {
                Some(bytes) => artwork.insert(art_attachment(kind), bytes),
                None => missing = true,
            }
        }
        let rigged = if self.cancelled() {
            Rigged::Cancelled
        } else if missing {
            Rigged::Failed
        } else {
            self.start(Task::Rig);
            let rigged = self.rig(title, artwork, options);
            if !matches!(rigged, Rigged::Failed) {
                self.finish(Task::Rig);
            }
            rigged
        };
        Outcome {
            split,
            drawn,
            rigged,
        }
    }

    /// The drawing's layers; `Ok(None)` when stopped, `Err` when a task
    /// failed and its record says why.
    fn split(&self, drawing: Drawing) -> Result<Option<Layers>, ()> {
        let mut step = |at| {
            if self.cancelled() {
                return false;
            }
            match at {
                SplitStep::Body => self.start(Task::Body),
                SplitStep::Face => {
                    self.finish(Task::Body);
                    self.start(Task::Face);
                }
                SplitStep::Assembling => {}
            }
            true
        };
        let mut body = self.body.lock().unwrap_or_else(PoisonError::into_inner);
        let split = self
            .drawer
            .split(self.host, &drawing.bytes, &mut body, &mut step);
        drop(body);
        let running = self.running();
        match split {
            Ok(Some(found)) => {
                self.finish(Task::Face);
                Ok(Some(Layers {
                    title: drawing.title,
                    artwork: found
                        .into_iter()
                        .map(|(name, bytes)| (name, bytes.into()))
                        .collect(),
                }))
            }
            Ok(None) => {
                if let Some(task) = running {
                    self.stop(task);
                }
                Ok(None)
            }
            Err(refusal) => {
                self.fail(running.unwrap_or(Task::Body), &refusal);
                Err(())
            }
        }
    }

    fn draw(
        &self,
        layers: &Layers,
        plan: &[(ExpressionArtKind, Plan)],
    ) -> Vec<(ExpressionArtKind, Result<Vec<u8>, Refusal>)> {
        std::thread::scope(|scope| {
            let drawing: Vec<_> = plan
                .iter()
                .filter(|(_, plan)| matches!(plan, Plan::Draw))
                .map(|(kind, _)| {
                    let kind = *kind;
                    let artwork = attachments(&layers.artwork);
                    let task = Task::Picture(kind);
                    self.start(task);
                    let drawn = scope.spawn(move || {
                        let drawn = self.drawer.draw(self.host, kind, self.service, artwork);
                        match &drawn {
                            Ok(_) => self.finish(task),
                            Err(refusal) => self.fail(task, refusal),
                        }
                        drawn
                    });
                    (kind, drawn)
                })
                .collect();
            drawing
                .into_iter()
                .map(|(kind, handle)| {
                    let drawn = handle.join().unwrap_or_else(|_| {
                        let refusal =
                            Refusal::new(ErrorCode::BadRequest, "the drawing stopped unexpectedly");
                        self.fail(Task::Picture(kind), &refusal);
                        Err(refusal)
                    });
                    (kind, drawn)
                })
                .collect()
        })
    }

    fn rig(&self, title: &str, artwork: Attachments, options: RigOptions) -> Rigged {
        let request = Request {
            id: 0,
            command: Command::SessionNew {
                name: Some(file_key(&format!("{title}.clm"))),
                source: Some(SessionSource::SeeThrough {
                    options: Some(options),
                }),
            },
        };
        let refusal = match self.host.handle_with(request, artwork).0 {
            Reply::Ok {
                body: ResponseBody::Session { session, warnings },
                ..
            } => return Rigged::Session(session, warnings),
            Reply::Err { code, message, .. } => Refusal::new(code, message),
            _ => Refusal::new(
                ErrorCode::BadRequest,
                "the host did not answer with a session",
            ),
        };
        self.fail(Task::Rig, &refusal);
        Rigged::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_names_what_failed_in_plain_words() {
        let credit = Refusal::new(
            ErrorCode::ImageCredit,
            "Your prepayment credits are depleted. (status 402)",
        );
        let problem = Problem::of(Task::Face, ImageService::Gemini, &credit);
        assert_eq!(problem.title, "Your Gemini account is out of credit.");
        assert_eq!(
            problem.said,
            "Gemini said: “Your prepayment credits are depleted.” (402)"
        );
        assert_eq!(problem.link.unwrap().1, "https://aistudio.google.com/");

        let key = Refusal::new(ErrorCode::ImageKey, "OpenAI did not accept the API key");
        let problem = Problem::of(
            Task::Picture(ExpressionArtKind::MouthSheet),
            ImageService::OpenAi,
            &key,
        );
        assert_eq!(problem.title, "OpenAI did not accept the key.");
        assert!(problem.link.is_none());

        let busy = Refusal::new(ErrorCode::ImageBusy, "overloaded (status 503)");
        let problem = Problem::of(Task::Body, ImageService::Gemini, &busy);
        assert_eq!(problem.title, "Gemini is busy right now.");
        assert_eq!(problem.said, "Gemini said: “overloaded” (503)");

        let other = Refusal::new(
            ErrorCode::BadRequest,
            "the image edit failed: no drawing (status 400)",
        );
        let problem = Problem::of(Task::Face, ImageService::Gemini, &other);
        assert_eq!(problem.title, "Face layers did not finish.");
        assert_eq!(problem.said, "Gemini said: “no drawing” (400)");

        let rig = Refusal::new(ErrorCode::BadRequest, "the layers have no face");
        let problem = Problem::of(Task::Rig, ImageService::Gemini, &rig);
        assert_eq!(problem.title, "Building the rig did not finish.");
        assert_eq!(problem.said, "the layers have no face");
    }
}
