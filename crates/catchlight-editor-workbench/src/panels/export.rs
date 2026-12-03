//! Exporting what the viewport shows.

use std::path::PathBuf;

use catchlight_editor_protocol::SessionId;

use crate::workbench::{Refusal, Workbench};

/// The export's working state on a replica.
#[derive(Debug, Default)]
pub struct State {}

/// "Where should the preview go?"
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportLocation {}

impl Workbench {
    #[expect(clippy::unnecessary_wraps, reason = "filled in by the export step")]
    pub(crate) fn export_to(
        &mut self,
        _session: SessionId,
        _question: ExportLocation,
        _path: PathBuf,
    ) -> Result<(), Refusal> {
        Ok(())
    }
}
