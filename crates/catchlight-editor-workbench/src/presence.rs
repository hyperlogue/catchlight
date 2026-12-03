//! Publishing this client's selection and pose as the session's presence.

use std::time::{Duration, Instant};

use catchlight_editor_protocol::Presence;

/// A pose goes out at most once per interval, as the web editor's does; a
/// selection goes out at once.
pub const POSE_INTERVAL: Duration = Duration::from_millis(150);

#[derive(Debug, Default)]
pub struct Outgoing {
    due: Option<Instant>,
    /// What was last sent or adopted, as JSON, so an unchanged record is not
    /// sent again.
    sent: Option<String>,
}

impl Outgoing {
    pub fn pose_changed(&mut self, now: Instant) {
        if self.due.is_none() {
            self.due = Some(now + POSE_INTERVAL);
        }
    }

    pub const fn selection_changed(&mut self, now: Instant) {
        self.due = Some(now);
    }

    pub const fn due(&self) -> Option<Instant> {
        self.due
    }

    pub fn take_due(&mut self, now: Instant) -> bool {
        let due = self.due.is_some_and(|due| due <= now);
        if due {
            self.due = None;
        }
        due
    }

    /// Whether `presence` differs from what was last sent, noting it as sent.
    pub fn changed(&mut self, presence: &Presence) -> bool {
        let key = serde_json::to_string(presence).ok();
        if key.is_some() && key == self.sent {
            return false;
        }
        self.sent = key;
        true
    }
}
