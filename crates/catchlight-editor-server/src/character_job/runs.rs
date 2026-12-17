//! Runs the editor carries on by itself: a run of a job's units starts on
//! a thread of its own and is answered at once, then tells how it goes to
//! whoever asks, the Editor's panel and the protocol alike. One run goes at
//! a time; the latest run of each session is remembered while the editor
//! lives.

use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use catchlight_editor_protocol::{
    Event, ImageService, JobRunInfo, JobRunUnitInfo, JobUnitState, SessionId,
};

use super::estimate::{Progress, seconds_left};
use super::run::{ImageServices, RunOutcome, RunPlan, UnitEnd, UnitEvent, UnitFailure};
use super::{CharacterJobs, Unit, bad};
use crate::{Editor, EditorError};

/// How a unit of a run goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnitState {
    Waiting,
    Running {
        since: Instant,
        /// Milliseconds since the Unix epoch.
        at: u64,
    },
    Done {
        took: Duration,
    },
    Failed(UnitFailure),
    /// Stopped before it started.
    Stopped,
    /// Not started, because a unit it needed failed.
    Skipped,
}

impl UnitState {
    #[must_use]
    pub fn progress(&self, now: Instant) -> Progress {
        match self {
            Self::Waiting => Progress::Waiting,
            Self::Running { since, .. } => Progress::Running(now.saturating_duration_since(*since)),
            _ => Progress::Ended,
        }
    }
}

/// One run, as it goes and once it ended.
#[derive(Debug, Clone)]
pub struct RunState {
    pub id: u64,
    pub session: SessionId,
    /// The job's name as the run started.
    pub name: String,
    /// Milliseconds since the Unix epoch.
    pub started: u64,
    /// In run order, each with the service it asks.
    pub units: Vec<(Unit, ImageService, UnitState)>,
    pub going: bool,
    /// Why the run as a whole stopped, when it did.
    pub error: Option<String>,
}

impl UnitState {
    /// As the protocol tells it, as of `now`.
    #[must_use]
    pub fn info(&self, unit: Unit, now: Instant) -> JobUnitState {
        match self {
            Self::Waiting => JobUnitState::Waiting,
            Self::Running { since, at } => JobUnitState::Running {
                since: *at,
                seconds: now.saturating_duration_since(*since).as_secs(),
                expected: super::estimate::expected(unit).as_secs(),
            },
            Self::Done { took } => JobUnitState::Done {
                seconds: took.as_secs(),
            },
            Self::Failed(failure) => JobUnitState::Failed {
                code: failure.code,
                message: failure.message.clone(),
                kept: failure.kept,
            },
            Self::Stopped => JobUnitState::Stopped,
            Self::Skipped => JobUnitState::Skipped,
        }
    }
}

impl RunState {
    /// Roughly how many seconds are left, as of `now`.
    #[must_use]
    pub fn seconds_left(&self, now: Instant) -> u64 {
        seconds_left(
            self.units
                .iter()
                .map(|(unit, _, state)| (*unit, state.progress(now))),
        )
    }
}

/// A run's state, shared by the thread doing it and whoever watches it.
#[derive(Debug)]
pub struct RunRecord {
    state: Mutex<RunState>,
    ended: Condvar,
    cancel: AtomicBool,
}

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl RunRecord {
    /// As the protocol tells it.
    #[must_use]
    pub fn info(&self) -> JobRunInfo {
        let state = self.state();
        let now = Instant::now();
        JobRunInfo {
            run: state.id,
            going: state.going,
            stopping: state.going && self.stopping(),
            time: state.started,
            units: state
                .units
                .iter()
                .map(|(unit, service, at)| JobRunUnitInfo {
                    unit: (*unit).into(),
                    service: *service,
                    state: at.info(*unit, now),
                })
                .collect(),
            seconds_left: state.going.then(|| state.seconds_left(now)),
            error: state.error,
        }
    }

    #[must_use]
    pub fn state(&self) -> RunState {
        guard(&self.state).clone()
    }

    #[must_use]
    pub fn going(&self) -> bool {
        guard(&self.state).going
    }

    /// Asked to stop before its next request.
    #[must_use]
    pub fn stopping(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Waits for the run to end, then gives how it ended.
    #[must_use]
    pub fn wait(&self) -> RunState {
        let state = self
            .ended
            .wait_while(guard(&self.state), |state| state.going)
            .unwrap_or_else(PoisonError::into_inner);
        state.clone()
    }

    fn heard(&self, event: UnitEvent, at: u64) {
        let mut state = guard(&self.state);
        let (unit, ended) = match event {
            UnitEvent::Started(unit) => (unit, None),
            UnitEvent::Finished(unit) => (unit, Some(None)),
            UnitEvent::Failed(unit, failure) => (unit, Some(Some(failure))),
        };
        let now = Instant::now();
        if let Some((_, _, was)) = state.units.iter_mut().find(|(u, _, _)| *u == unit) {
            *was = match (ended, &*was) {
                (None, _) => UnitState::Running { since: now, at },
                (Some(None), UnitState::Running { since, .. }) => UnitState::Done {
                    took: now.saturating_duration_since(*since),
                },
                (Some(None), _) => UnitState::Done {
                    took: Duration::ZERO,
                },
                (Some(Some(failure)), _) => UnitState::Failed(failure),
            };
        }
    }

    fn end(&self, ended: Result<RunOutcome, String>) {
        let mut state = guard(&self.state);
        match ended {
            Ok(outcome) => {
                for (unit, _, was) in &mut state.units {
                    let Some(end) = outcome.end(*unit) else {
                        continue;
                    };
                    *was = match (end, &*was) {
                        (UnitEnd::Done, UnitState::Done { took }) => {
                            UnitState::Done { took: *took }
                        }
                        (UnitEnd::Done, _) => UnitState::Done {
                            took: Duration::ZERO,
                        },
                        (UnitEnd::Failed(_), UnitState::Failed(failure)) => {
                            UnitState::Failed(failure.clone())
                        }
                        (UnitEnd::Failed(failure), _) => UnitState::Failed(failure.clone()),
                        (UnitEnd::Stopped, _) => UnitState::Stopped,
                        (UnitEnd::Skipped, _) => UnitState::Skipped,
                    };
                }
            }
            Err(error) => state.error = Some(error),
        }
        state.going = false;
        drop(state);
        self.ended.notify_all();
    }
}

/// The runs of an editor's jobs: the latest of each session.
#[derive(Debug, Default)]
pub struct Runs {
    next: AtomicU64,
    latest: Mutex<HashMap<SessionId, Arc<RunRecord>>>,
    /// Stand-ins for the paid image models; see [`Editor::set_image_services`].
    services: Mutex<Option<Arc<dyn ImageServices>>>,
}

fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no reason was given".to_owned())
}

impl Editor {
    /// Puts something else in front of the paid image models a job's run
    /// asks; tests stand in for them here. Unset, runs ask this editor's
    /// image model with the person's keys.
    pub fn set_image_services(&self, services: Arc<dyn ImageServices>) {
        *guard(&self.job_caches.runs.services) = Some(services);
    }
}

impl CharacterJobs<'_> {
    const fn runs(&self) -> &Runs {
        &self.editor.job_caches.runs
    }

    /// The session's latest run since the editor started, going or ended.
    #[must_use]
    pub fn run_of(&self, session: SessionId) -> Option<Arc<RunRecord>> {
        guard(&self.runs().latest).get(&session).cloned()
    }

    /// The run going in this editor, if one does.
    #[must_use]
    pub fn going(&self) -> Option<Arc<RunRecord>> {
        guard(&self.runs().latest)
            .values()
            .find(|run| run.going())
            .cloned()
    }

    pub(crate) fn run_info(&self, session: SessionId) -> Option<JobRunInfo> {
        self.run_of(session).map(|run| run.info())
    }

    /// A run goes on the session's job.
    pub(crate) fn generating(&self, session: SessionId) -> bool {
        self.run_of(session).is_some_and(|run| run.going())
    }

    /// Stops the session's run before its next request.
    pub fn cancel(&self, session: SessionId) -> Result<(), EditorError> {
        let run = self.run_of(session).filter(|run| run.going());
        let run = run.ok_or_else(|| bad("nothing is generating for this character"))?;
        run.stop();
        self.editor.notify(Event::CharacterJobChanged { session });
        Ok(())
    }

    /// Starts `plan` on a thread of its own and answers at once; see
    /// [`Self::run`]. `name` is the job's.
    pub(crate) fn start(
        &self,
        session: SessionId,
        name: String,
        plan: RunPlan,
    ) -> Result<Arc<RunRecord>, EditorError> {
        let editor = self
            .editor
            .shared
            .get()
            .and_then(std::sync::Weak::upgrade)
            .ok_or_else(|| bad("this editor cannot run a character job's units"))?;
        let services = guard(&self.runs().services).clone();
        if services.is_none() && editor.image_model().is_none() {
            return Err(bad("this editor has nowhere to keep an image model"));
        }
        let record = {
            let mut latest = guard(&self.runs().latest);
            if let Some(going) = latest.values().find(|run| run.going()) {
                let going = going.state();
                return Err(bad(format!(
                    "{} is generating; one character generates at a time.",
                    going.name
                )));
            }
            let record = Arc::new(RunRecord {
                state: Mutex::new(RunState {
                    id: self.runs().next.fetch_add(1, Ordering::Relaxed) + 1,
                    session,
                    name: name.clone(),
                    started: self.now(),
                    units: plan
                        .units
                        .iter()
                        .map(|p| (p.unit, p.service, UnitState::Waiting))
                        .collect(),
                    going: true,
                    error: None,
                }),
                ended: Condvar::new(),
                cancel: AtomicBool::new(false),
            });
            latest.insert(session, record.clone());
            record
        };
        let running = record.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("character job: {name}"))
            .spawn(move || {
                let jobs = editor.character_jobs();
                let events = |event: UnitEvent| {
                    running.heard(event, jobs.now());
                    editor.notify(Event::CharacterJobChanged { session });
                };
                let ran = std::panic::catch_unwind(AssertUnwindSafe(|| {
                    let ran = match &services {
                        Some(services) => {
                            jobs.run(session, &plan, &**services, &events, &running.cancel)
                        }
                        None => match editor.image_model() {
                            Some(model) => {
                                jobs.run(session, &plan, model, &events, &running.cancel)
                            }
                            None => Err(bad("this editor has nowhere to keep an image model")),
                        },
                    };
                    ran.map_err(|error| error.to_string())
                }));
                let ended = ran.unwrap_or_else(|panic| {
                    let text = panic_text(&*panic);
                    Err(format!("Generating {name} stopped unexpectedly: {text}"))
                });
                running.end(ended);
                editor.notify(Event::CharacterJobChanged { session });
            });
        if let Err(error) = spawned {
            record.end(Err(format!("Generating could not start: {error}")));
            return Err(bad(format!("the run could not start: {error}")));
        }
        self.editor.notify(Event::CharacterJobChanged { session });
        Ok(record)
    }
}
