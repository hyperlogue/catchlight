//! The actions behind each panel, as `impl Workbench` and `impl Replica` blocks.

use catchlight_editor_protocol::SessionId;

use crate::prompts::Answer;
use crate::workbench::Workbench;

pub mod animations;
pub mod bindings;
pub mod brief;
pub mod character_job;
pub mod controls;
pub mod export;
pub mod expressions;
pub mod model;
pub mod official;
pub mod params;
pub mod properties;
pub mod review;
pub mod scene;
pub mod structure;
pub mod versions;

/// Every panel's working state on one replica.
#[derive(Debug, Default)]
pub struct PanelState {
    pub animations: animations::State,
    pub bindings: bindings::State,
    pub controls: controls::State,
    pub export: export::State,
    pub expressions: expressions::State,
    pub model: model::State,
    pub params: params::State,
    pub properties: properties::State,
    pub review: review::State,
    pub(crate) scene: scene::CachedPanel,
    pub structure: structure::State,
    pub versions: versions::State,
    pub inspect: crate::room::inspect::State,
    pub history: crate::room::history::State,
    pub round: crate::room::round::State,
    pub pose: crate::room::pose::State,
    pub view: crate::room::view::State,
    pub timeline: crate::room::clips::State,
    pub shelf: crate::room::shelf::State,
}

/// A question a panel asks the person through a prompt, holding what each
/// answer goes on to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Question {
    ExportLocation(export::ExportLocation),
    Nonstandard(official::Nonstandard),
    StandardVisemes(expressions::StandardVisemes),
    /// The keyboard shortcuts, shown until closed.
    Shortcuts,
}

impl Question {
    pub(crate) const fn takes(&self, answer: &Answer) -> bool {
        match self {
            Self::ExportLocation(_) => matches!(answer, Answer::Location(_) | Answer::Cancel),
            Self::Nonstandard(_) => matches!(answer, Answer::Keep | Answer::Cancel),
            Self::Shortcuts => matches!(answer, Answer::Cancel),
            Self::StandardVisemes(_) => {
                matches!(answer, Answer::Keep | Answer::Replace | Answer::Cancel)
            }
        }
    }
}

impl Workbench {
    /// Carries on with a panel's question once the person answered it.
    pub(crate) fn carry_on(&mut self, session: SessionId, question: Question, answer: Answer) {
        // A failure below is already a notice.
        match (question, answer) {
            (Question::ExportLocation(question), Answer::Location(path)) => {
                self.export_to(session, question, path).ok();
            }
            (Question::Nonstandard(question), Answer::Keep) => {
                self.keep_nonstandard(session, question);
            }
            (Question::StandardVisemes(_), Answer::Keep) => {
                self.send_standard_visemes(session, false).ok();
            }
            (Question::StandardVisemes(_), Answer::Replace) => {
                self.send_standard_visemes(session, true).ok();
            }
            _ => {}
        }
    }
}
