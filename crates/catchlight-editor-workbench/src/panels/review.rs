//! The review panel's actions: threads and comments.

use std::time::Instant;

use catchlight_editor_protocol::SessionId;

use crate::workbench::Workbench;

/// The review panel's working state on a replica: a search text, an open
/// disclosure, an armed action.
#[derive(Debug, Default)]
pub struct State {}

/// The person at this Editor, as the app knows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reviewer {
    pub id: String,
    pub name: String,
}

impl Workbench {
    pub(crate) const fn review_changed(&mut self, _session: SessionId) {}

    pub(crate) const fn review_wake(&self) -> Option<Instant> {
        None
    }
}

impl Workbench {
    /// Who signs this Editor's comments and versions.
    #[must_use]
    pub const fn reviewer(&self) -> Option<&Reviewer> {
        self.reviewer.as_ref()
    }
}
