//! The Model tab: the model's health, the welds that connect its parts, and
//! its extensions.
//!
//! The React editor's `model-panels.tsx` (`ModelHealth`, `WeldsPanel`,
//! `ExtensionsPanel`) is the record of what it shows and does.

mod extensions;
mod welds;

use catchlight_editor_protocol::{Command, ResponseBody, SessionId};

use super::controls::official::{param_options, plural};
use crate::workbench::Workbench;

pub use extensions::{
    EXTENSIONS_HINT, ExtensionEditor, ExtensionRow, Extensions, MaintainedView, Opens, describe_ref,
};
pub use welds::{
    ConnectView, DEFAULT_PAIR_WEIGHT, PairChoice, PairRow, PartOption, WELD_WEIGHT_STEP, WeldRow,
    Welds,
};

pub const HEALTH_PASSED: &str = "Validation passed";
pub const HEALTH_PASSED_TEXT: &str = "No warnings.";

/// The model panel's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    pub(crate) connecting: Option<welds::Connecting>,
    pub(crate) editing: Option<extensions::Editing>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelPanel {
    pub health: Health,
    /// Shown under "Connections".
    pub welds: Welds,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Health {
    pub nodes: usize,
    pub params: usize,
    pub textures: usize,
    /// What opening an older file changed, then the model check's findings.
    pub warnings: Vec<String>,
    /// As in "3 warnings"; `None` when the check passed.
    pub summary: Option<String>,
}

impl Workbench {
    /// What the Model tab shows for `session` now; `None` for a session not
    /// open here.
    #[must_use]
    pub fn model_panel(&self, session: SessionId) -> Option<ModelPanel> {
        let replica = self.replica(session)?;
        let mut warnings = self
            .tabs()
            .iter()
            .find(|tab| tab.session == session)
            .map(|tab| tab.warnings.clone())
            .unwrap_or_default();
        if let Ok(ResponseBody::Warnings { warnings: checked }) =
            replica.query(&Command::Check { session }).as_deref()
        {
            warnings.extend(checked.iter().cloned());
        }
        let model = replica.model();
        Some(ModelPanel {
            health: Health {
                nodes: model.node_count(),
                params: param_options(replica).len(),
                textures: model.texture_ids().len(),
                summary: (!warnings.is_empty()).then(|| plural(warnings.len(), "warning")),
                warnings,
            },
            welds: welds::view(replica),
            extensions: extensions::view(replica),
        })
    }
}
