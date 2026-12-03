//! The versions panel's actions.

use catchlight_editor_protocol::SessionId;

use crate::workbench::{Refusal, Workbench};

/// The versions panel's working state on a replica: a search text, an open
/// disclosure, an armed action.
#[derive(Debug, Default)]
pub struct State {}

impl Workbench {
    pub(crate) const fn versions_changed(&mut self, _session: SessionId) {}

    pub(crate) const fn restore_now(
        &mut self,
        _session: SessionId,
        _version: u64,
    ) -> Result<(), Refusal> {
        Ok(())
    }
}
