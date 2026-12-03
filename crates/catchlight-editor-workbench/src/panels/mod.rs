//! The actions behind each panel, as `impl Workbench` and `impl Replica` blocks.

use catchlight_editor_protocol::SessionId;

use crate::prompts::Answer;
use crate::workbench::Workbench;

pub mod animations;
pub mod bindings;
pub mod controls;
pub mod expressions;
pub mod import;
pub mod model;
pub mod params;
pub mod properties;
pub mod review;
pub mod structure;
pub mod versions;

/// Every panel's working state on one replica.
#[derive(Debug, Default)]
pub struct PanelState {
    pub animations: animations::State,
    pub bindings: bindings::State,
    pub controls: controls::State,
    pub expressions: expressions::State,
    pub import: import::State,
    pub model: model::State,
    pub params: params::State,
    pub properties: properties::State,
    pub review: review::State,
    pub structure: structure::State,
    pub versions: versions::State,
}

/// A question a panel asks the person through a prompt, holding what each
/// answer goes on to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Question {}

impl Question {
    pub(crate) const fn takes(&self, _answer: &Answer) -> bool {
        match *self {}
    }
}

impl Workbench {
    /// Carries on with a panel's question once the person answered it.
    pub(crate) fn carry_on(&mut self, _session: SessionId, question: Question, _answer: Answer) {
        match question {}
    }
}
