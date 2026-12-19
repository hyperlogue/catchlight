//! The stages of the long command running on each session, or of the last
//! one, which
//! [`Command::ProgressGet`](catchlight_editor_protocol::Command::ProgressGet)
//! reads from another connection while it runs and once it ends.

use std::collections::HashMap;
use std::sync::Mutex;

use catchlight_editor_protocol::{SessionId, StageProgress, TaskProgress};

#[derive(Default)]
pub struct Progress {
    running: Mutex<HashMap<SessionId, Running>>,
}

struct Running {
    task: TaskProgress,
    /// When the last stage began, in the editor's clock's milliseconds.
    since: u64,
}

impl Progress {
    pub fn get(&self, session: SessionId) -> Option<TaskProgress> {
        let running = self
            .running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        running.get(&session).map(|r| r.task.clone())
    }

    /// Follows `task` on `session` until the tracker is dropped; a task
    /// begun while another runs there replaces it.
    pub fn track<'a>(&'a self, session: SessionId, task: &str, clock: fn() -> u64) -> Tracker<'a> {
        let mut running = self
            .running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        running.insert(
            session,
            Running {
                task: TaskProgress {
                    task: task.to_owned(),
                    stages: Vec::new(),
                    done: false,
                },
                since: clock(),
            },
        );
        Tracker {
            progress: self,
            session,
            clock,
        }
    }
}

pub struct Tracker<'a> {
    progress: &'a Progress,
    session: SessionId,
    clock: fn() -> u64,
}

impl Tracker<'_> {
    /// Ends the stage running, if any, and begins `stage`, or with none
    /// ends the task.
    fn step(&self, stage: Option<&str>) {
        let now = (self.clock)();
        let mut running = self
            .progress
            .running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(run) = running.get_mut(&self.session) else {
            return;
        };
        if let Some(last) = run.task.stages.last_mut()
            && last.seconds.is_none()
        {
            last.seconds = Some(now.saturating_sub(run.since) as f32 / 1000.0);
        }
        match stage {
            Some(stage) => run.task.stages.push(StageProgress {
                stage: stage.to_owned(),
                seconds: None,
            }),
            None => run.task.done = true,
        }
        run.since = now;
    }

    pub fn stage(&self, stage: &str) {
        self.step(Some(stage));
    }
}

impl Drop for Tracker<'_> {
    fn drop(&mut self) {
        self.step(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clock() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NOW: AtomicU64 = AtomicU64::new(0);
        NOW.fetch_add(1500, Ordering::Relaxed)
    }

    #[test]
    fn a_task_shows_each_stage_begun_until_it_ends() {
        let progress = Progress::default();
        let session = SessionId(1);
        assert_eq!(progress.get(session), None);
        {
            let tracker = progress.track(session, "rig", clock);
            tracker.stage("reading the layers");
            tracker.stage("rigging");
            let task = progress.get(session).unwrap();
            assert_eq!(task.task, "rig");
            assert_eq!(task.stages.len(), 2);
            assert_eq!(task.stages[0].seconds, Some(1.5));
            assert_eq!(task.stages[1].seconds, None, "still running");
        }
        let ended = progress.get(session).unwrap();
        assert!(ended.done, "kept, ended, for a last look");
        assert!(ended.stages.iter().all(|s| s.seconds.is_some()));
    }
}
