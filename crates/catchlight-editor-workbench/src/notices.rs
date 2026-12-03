//! Errors and notices the UI shows until they are dismissed.

use catchlight_editor_protocol::SessionId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NoticeId(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub id: NoticeId,
    pub level: NoticeLevel,
    /// For a person, as written.
    pub text: String,
    /// The session it is about, if one.
    pub session: Option<SessionId>,
}

#[derive(Debug, Default)]
pub struct Notices {
    next: u64,
    shown: Vec<Notice>,
}

impl Notices {
    pub fn post(
        &mut self,
        level: NoticeLevel,
        session: Option<SessionId>,
        text: impl Into<String>,
    ) -> NoticeId {
        self.next += 1;
        let id = NoticeId(self.next);
        self.shown.push(Notice {
            id,
            level,
            text: text.into(),
            session,
        });
        id
    }

    pub fn shown(&self) -> &[Notice] {
        &self.shown
    }

    pub fn dismiss(&mut self, id: NoticeId) -> bool {
        let before = self.shown.len();
        self.shown.retain(|notice| notice.id != id);
        self.shown.len() != before
    }
}
