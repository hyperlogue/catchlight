//! The one queue host events and job outcomes arrive in.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use catchlight_editor_protocol::{Event, SessionId};

use crate::jobs::JobId;
use crate::workbench::Workbench;

/// Called from any thread, inside a host command or at the end of a job,
/// whenever the inbox gains a message. It must only arrange for
/// [`Workbench::pump`] to run on the UI thread soon, never pump itself.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// What a finished job does, run on the UI thread during a pump.
pub type Completion = Box<dyn FnOnce(&mut Workbench) + Send>;

pub enum Message {
    Host(Event),
    Job(JobId, Completion),
    /// Another launch of the Editor handed over to this one.
    Launched(Option<SessionId>),
    /// A running job changed what the views show.
    Progress,
}

/// Pushed to by any thread, drained only by the UI thread. The lock is held
/// only to push one message or to take them all, never while one is applied.
pub struct Inbox {
    queue: Mutex<VecDeque<Message>>,
    waker: Waker,
}

impl std::fmt::Debug for Inbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inbox").finish_non_exhaustive()
    }
}

impl Inbox {
    pub fn new(waker: Waker) -> Self {
        Self {
            queue: Mutex::default(),
            waker,
        }
    }

    pub fn push(&self, message: Message) {
        self.queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(message);
        (self.waker)();
    }

    pub fn drain(&self) -> VecDeque<Message> {
        std::mem::take(&mut *self.queue.lock().unwrap_or_else(PoisonError::into_inner))
    }
}
