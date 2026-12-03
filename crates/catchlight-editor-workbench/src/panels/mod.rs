//! The actions behind each panel, as `impl Workbench` and `impl Replica` blocks.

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
