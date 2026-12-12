//! Saving in the background: an edit hands over the model it left and goes
//! on, and one thread writes the newest model once edits pause.

use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use catchlight_core::Model;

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
    /// Keeps the files the model has.
    Model(ModelId, String, Box<Model>),
    Changed(ModelId, Box<ProjectModel>),
    Removed(ModelId),
    Flush(mpsc::Sender<Result<Revision, ProjectError>>),
}

/// Dropping it saves what is left, without saying how that went; call
/// [`close`](Self::close) to be told.
#[derive(Debug)]
pub struct Autosave {
    sender: Option<mpsc::Sender<Message>>,
    worker: Option<JoinHandle<()>>,
}

impl Autosave {
    /// `contents` is what `project` holds now. `report` is called on the
    /// saving thread whenever the state changes.
    pub fn start(
        store: Arc<dyn ProjectStore>,
        project: Project,
        contents: Contents,
        timing: Timing,
        report: impl Fn(&SaveState) + Send + 'static,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        let worker = Worker {
            store,
            project,
            timing,
            report: Box::new(report),
            state: None,
            contents,
            unsaved: None,
        };
        Self {
            sender: Some(sender),
            worker: Some(std::thread::spawn(move || worker.run(&receiver))),
        }
    }

    /// `model` is what an edit left the model `id` as, or a model new to
    /// the Project: it replaces any state of that model not yet saved, and
    /// keeps its files.
    pub fn changed(&self, id: ModelId, name: impl Into<String>, model: Model) {
        self.send(Message::Model(id, name.into(), Box::new(model)));
    }

    /// [`changed`](Self::changed), with the model's files as they now are.
    pub fn changed_with_files(&self, id: ModelId, held: ProjectModel) {
        self.send(Message::Changed(id, Box::new(held)));
    }

    /// The model `id` is no longer in the Project.
    pub fn removed(&self, id: ModelId) {
        self.send(Message::Removed(id));
    }

    /// Saves now, and returns once the store has every edit handed over.
    pub fn flush(&self) -> Result<Revision, ProjectError> {
        let (reply, answer) = mpsc::channel();
        self.send(Message::Flush(reply));
        answer.recv().unwrap_or(Err(ProjectError::SavingStopped))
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
}

struct Worker {
    store: Arc<dyn ProjectStore>,
    project: Project,
    timing: Timing,
    report: Box<dyn Fn(&SaveState) + Send>,
    state: Option<SaveState>,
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
                Ok(message @ (Message::Model(..) | Message::Changed(..) | Message::Removed(_))) => {
                    match message {
                        Message::Model(id, name, model) => {
                            let files = self
                                .contents
                                .models
                                .remove(&id)
                                .map_or_else(Default::default, |held| held.files);
                            let model = *model;
                            let held = ProjectModel { name, model, files };
                            self.contents.models.insert(id, held);
                        }
                        Message::Changed(id, model) => {
                            self.contents.models.insert(id, *model);
                        }
                        Message::Removed(id) => {
                            self.contents.models.remove(&id);
                        }
                        Message::Flush(_) => {}
                    }
                    let now = Instant::now();
                    let first = self.unsaved.as_ref().map_or(now, |unsaved| unsaved.first);
                    // A failed save is not hurried by the next edit.
                    let due = match (&self.state, &self.unsaved) {
                        (Some(SaveState::Failed(_)), Some(unsaved)) => unsaved.due,
                        _ => self.timing.due(first, now),
                    };
                    self.unsaved = Some(Unsaved { due, first });
                    if !matches!(self.state, Some(SaveState::Failed(_))) {
                        self.set(SaveState::Unsaved);
                    }
                }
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

    fn save(&mut self) -> Result<Revision, ProjectError> {
        let Some(mut unsaved) = self.unsaved.take() else {
            return Ok(self.project.revision());
        };
        match self.project.save(&*self.store, &self.contents) {
            Ok(saved) => {
                self.set(SaveState::Saved(saved.revision));
                Ok(saved.revision)
            }
            Err(e) => {
                self.set(SaveState::Failed(e.to_string()));
                let now = Instant::now();
                unsaved.first = now;
                unsaved.due = now + self.timing.longest;
                self.unsaved = Some(unsaved);
                Err(e)
            }
        }
    }

    fn set(&mut self, state: SaveState) {
        if self.state.as_ref() != Some(&state) {
            (self.report)(&state);
            self.state = Some(state);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
