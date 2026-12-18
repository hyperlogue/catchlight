//! Saving in the background: an edit hands over the model it left and goes
//! on, and one thread writes the newest model when edits pause or the
//! deadline arrives.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::project::{Contents, Project, ProjectError, ProjectModel};
use crate::records::ModelId;
use crate::store::{ProjectStore, Revision};

/// A save waits for edits to pause for `quiet`, but never longer than
/// `longest` after the first edit it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    pub quiet: Duration,
    pub longest: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            quiet: Duration::from_millis(200),
            longest: Duration::from_secs(1),
        }
    }
}

impl Timing {
    fn due(self, first: Instant, last: Instant) -> Instant {
        (last + self.quiet).min(first + self.longest)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveState {
    /// The store has every edit handed over.
    Saved(Revision),
    Unsaved,
    /// The last save failed for this reason; it is tried again.
    Failed(String),
}

enum Message {
    Changed,
    Flush(mpsc::Sender<Result<Revision, ProjectError>>),
}

#[derive(Debug)]
struct Batch {
    casts: Option<crate::Casts>,
    first: Instant,
    last: Instant,
    generation: u64,
    /// A removal supersedes an edit just as a later edit supersedes a removal.
    models: BTreeMap<ModelId, Option<ProjectModel>>,
}

#[derive(Debug)]
struct Queue {
    generation: u64,
    /// The first batch takes responsibility for any upgrade, including retries.
    migration: bool,
    state: SaveState,
    /// Each batch has exactly one Changed message. A flush seals the current
    /// batch so that an edit after the flush cannot replace an edit before it.
    sealed: Option<Batch>,
    pending: Option<Batch>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Dropping it saves what is left, without saying how that went; call
/// [`close`](Self::close) to be told.
#[derive(Debug)]
pub struct Autosave {
    queue: Arc<Mutex<Queue>>,
    /// At most one sealed batch, even if several sessions flush together.
    flushing: Mutex<()>,
    sender: Option<mpsc::Sender<Message>>,
    worker: Option<JoinHandle<()>>,
}

impl Autosave {
    /// `contents` is what `project` holds now. The saving thread reports
    /// transitions without holding the queue lock. Read [`Self::state`] for
    /// the current state if edits can arrive during the callback.
    pub fn start(
        store: Arc<dyn ProjectStore>,
        project: Project,
        contents: Contents,
        timing: Timing,
        report: impl Fn(&SaveState) + Send + 'static,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        let queue = Arc::new(Mutex::new(Queue {
            generation: 0,
            migration: project.needs_migration(),
            state: SaveState::Saved(project.revision()),
            sealed: None,
            pending: None,
        }));
        let worker = Worker {
            queue: queue.clone(),
            store,
            project,
            timing,
            report: Box::new(report),
            reported: None,
            contents,
            unsaved: None,
        };
        Self {
            queue,
            flushing: Mutex::new(()),
            sender: Some(sender),
            worker: Some(std::thread::spawn(move || worker.run(&receiver))),
        }
    }

    /// `held` is what an edit left the model `id` and its files as, or a
    /// model new to the Project: it replaces any state of that model not yet
    /// saved.
    pub fn changed(&self, id: ModelId, held: ProjectModel) {
        self.queue_edit(id, Some(held));
    }

    /// Save an edit and its reference repairs in the same batch.
    pub fn composition_changed(&self, casts: crate::Casts, model: Option<(ModelId, ProjectModel)>) {
        let mut queue = lock(&self.queue);
        let batch = self.batch(&mut queue);
        batch.casts = Some(casts);
        if let Some((id, held)) = model {
            batch.models.insert(id, Some(held));
        }
    }

    /// The model `id` is no longer in the Project.
    pub fn removed(&self, id: ModelId) {
        self.queue_edit(id, None);
    }

    fn queue_edit(&self, id: ModelId, model: Option<ProjectModel>) {
        let mut queue = lock(&self.queue);
        let replaced = self.batch(&mut queue).models.insert(id, model);
        drop(queue);
        drop(replaced);
    }

    fn batch<'a>(&self, queue: &'a mut Queue) -> &'a mut Batch {
        let now = Instant::now();
        queue.migration = false;
        queue.generation += 1;
        let generation = queue.generation;
        if matches!(queue.state, SaveState::Saved(_)) {
            queue.state = SaveState::Unsaved;
        }
        let batch = queue.pending.get_or_insert_with(|| {
            self.send(Message::Changed);
            Batch {
                casts: None,
                first: now,
                last: now,
                generation,
                models: BTreeMap::new(),
            }
        });
        batch.last = now;
        batch.generation = generation;
        batch
    }

    /// Includes edits the worker has not picked up yet, even during a save.
    #[must_use]
    pub fn state(&self) -> SaveState {
        lock(&self.queue).state.clone()
    }

    /// An explicit save includes a pending migration even without edits.
    /// Merely flushing on close leaves an untouched Project alone.
    pub fn save(&self) -> Result<Revision, ProjectError> {
        {
            let mut queue = lock(&self.queue);
            if queue.migration {
                self.batch(&mut queue);
            }
        }
        self.flush()
    }

    /// Save everything handed over up to this request. Later edits can
    /// still be pending when it returns.
    pub fn flush(&self) -> Result<Revision, ProjectError> {
        let _flushing = lock(&self.flushing);
        self.request_flush()
            .recv()
            .unwrap_or(Err(ProjectError::SavingStopped))
    }

    fn request_flush(&self) -> mpsc::Receiver<Result<Revision, ProjectError>> {
        let (reply, answer) = mpsc::channel();
        let mut queue = lock(&self.queue);
        queue.sealed = queue.pending.take();
        self.send(Message::Flush(reply));
        answer
    }

    pub fn close(mut self) -> Result<Revision, ProjectError> {
        let flushed = self.flush();
        self.stop();
        flushed
    }

    fn send(&self, message: Message) {
        if let Some(sender) = &self.sender {
            // A thread that is gone is reported by the next flush.
            let _ = sender.send(message);
        }
    }

    fn stop(&mut self) {
        self.sender = None;
        if let Some(worker) = self.worker.take() {
            // It panicked, and said so on its way out.
            let _ = worker.join();
        }
    }
}

impl Drop for Autosave {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Unsaved {
    due: Instant,
    first: Instant,
    generation: u64,
}

struct Worker {
    queue: Arc<Mutex<Queue>>,
    store: Arc<dyn ProjectStore>,
    project: Project,
    timing: Timing,
    report: Box<dyn Fn(&SaveState) + Send>,
    reported: Option<SaveState>,
    /// The newest state handed over, saved or not.
    contents: Contents,
    unsaved: Option<Unsaved>,
}

impl Worker {
    fn run(mut self, receiver: &mpsc::Receiver<Message>) {
        loop {
            let message = match &self.unsaved {
                None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(unsaved) => {
                    receiver.recv_timeout(unsaved.due.saturating_duration_since(Instant::now()))
                }
            };
            match message {
                Ok(Message::Changed) => self.apply_batch(),
                Ok(Message::Flush(reply)) => {
                    let _ = reply.send(self.save());
                }
                Err(RecvTimeoutError::Timeout) => {
                    let _ = self.save();
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let _ = self.save();
                    return;
                }
            }
        }
    }

    fn apply_batch(&mut self) {
        let batch = {
            let mut queue = lock(&self.queue);
            queue.sealed.take().or_else(|| queue.pending.take())
        };
        let Some(batch) = batch else { return };
        if let Some(casts) = batch.casts {
            self.contents.casts = casts;
        }
        for (id, model) in batch.models {
            if let Some(model) = model {
                self.contents.models.insert(id, model);
            } else {
                self.contents.models.remove(&id);
            }
        }
        let first = self
            .unsaved
            .as_ref()
            .map_or(batch.first, |unsaved| unsaved.first);
        // A failed save is not hurried by the next edit.
        let due = match (&self.reported, &self.unsaved) {
            (Some(SaveState::Failed(_)), Some(unsaved)) => unsaved.due,
            _ => self.timing.due(first, batch.last),
        };
        self.unsaved = Some(Unsaved {
            due,
            first,
            generation: batch.generation,
        });
        if !matches!(self.reported, Some(SaveState::Failed(_))) {
            self.notify(SaveState::Unsaved);
        }
        // Even a zero receive timeout takes the next queued edit first.
        if Instant::now() >= due {
            let _ = self.save();
        }
    }

    fn save(&mut self) -> Result<Revision, ProjectError> {
        let Some(mut unsaved) = self.unsaved.take() else {
            return Ok(self.project.revision());
        };
        match self.project.save(&*self.store, &self.contents) {
            Ok(saved) => {
                let state = {
                    let mut queue = lock(&self.queue);
                    queue.state = if queue.generation == unsaved.generation {
                        SaveState::Saved(saved.revision)
                    } else {
                        SaveState::Unsaved
                    };
                    queue.state.clone()
                };
                self.notify(state);
                Ok(saved.revision)
            }
            Err(e) => {
                let failed = SaveState::Failed(e.to_string());
                lock(&self.queue).state = failed.clone();
                self.notify(failed);
                let now = Instant::now();
                unsaved.first = now;
                unsaved.due = now + self.timing.longest;
                self.unsaved = Some(unsaved);
                Err(e)
            }
        }
    }

    fn notify(&mut self, state: SaveState) {
        if self.reported.as_ref() != Some(&state) {
            (self.report)(&state);
            self.reported = Some(state);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Files, MemoryStore};
    use catchlight_core::Model;

    #[test]
    fn a_flush_separates_edits_even_before_the_worker_sees_them()
    -> Result<(), Box<dyn std::error::Error>> {
        let store = Arc::new(MemoryStore::new());
        let mut contents = Contents::default();
        let id = contents.add("initial", Model::new());
        let other = contents.add("other", Model::new());
        let project = Project::create(&*store, &contents)?;
        let wait = Duration::from_secs(10);
        let (entered, blocked) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let autosave = Autosave::start(
            store.clone(),
            project,
            contents,
            Timing {
                quiet: wait,
                longest: wait,
            },
            move |state| {
                if *state == SaveState::Unsaved {
                    let _ = entered.send(());
                    let _ = resume.recv_timeout(wait);
                }
            },
        );
        let named = |name: &str| ProjectModel {
            name: name.to_owned(),
            model: Model::new(),
            files: Files::default(),
        };
        autosave.changed(id.clone(), named("in progress"));
        blocked.recv_timeout(wait)?;
        autosave.changed(id.clone(), named("before"));
        autosave.removed(other.clone());
        let answer = autosave.request_flush();
        autosave.changed(id.clone(), named("after"));
        autosave.changed(other.clone(), named("restored"));
        release.send(())?;
        assert_eq!(answer.recv_timeout(wait)??, Revision(2));
        let (_, before) = Project::open(&*store)?;
        assert_eq!(before.models[&id].name, "before");
        assert!(!before.models.contains_key(&other));
        assert_eq!(autosave.state(), SaveState::Unsaved);

        assert_eq!(autosave.close()?, Revision(3));
        let (_, after) = Project::open(&*store)?;
        assert_eq!(after.models[&id].name, "after");
        assert_eq!(after.models[&other].name, "restored");
        Ok(())
    }

    #[test]
    fn a_save_is_due_after_a_pause_but_not_put_off_forever() {
        let timing = Timing::default();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        assert_eq!(timing.due(at(0), at(0)), at(200));
        assert_eq!(timing.due(at(0), at(500)), at(700));
        assert_eq!(timing.due(at(0), at(900)), at(1000));
        assert_eq!(timing.due(at(0), at(5000)), at(1000));
    }
}
