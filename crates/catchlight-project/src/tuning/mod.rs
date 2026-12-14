//! Reversible authoring controls on one Project model. The playback model
//! only carries the result. Coordinates are independent of the number of
//! properties or values a control drives.
mod evaluate;
mod property;
mod storage;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ProjectError;
pub use evaluate::{ModelPatch, evaluate};
pub use property::{Axis, Property, Sample, Target};
pub use storage::{
    Conflict, ConflictKind, Descriptor, Inspection, KEY, SCHEMA, TuningEdit, TuningSummary, apply,
    define, definition, detach, inspect, install, key, preview_rebase, read, rebase, reset, select,
    update,
};

pub type TuningSelections = BTreeMap<String, TuningValue>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TuningDefinition {
    pub id: String,
    pub name: String,
    pub description: String,
    pub control: Control,
    pub targets: Vec<Target>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Choice {
        options: Vec<String>,
        default: String,
    },
    Slider {
        keys: Vec<f64>,
        default: f64,
    },
    /// Samples in row-major order, with x varying fastest.
    Grid {
        x_keys: Vec<f64>,
        y_keys: Vec<f64>,
        default: [f64; 2],
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TuningValue {
    Choice(String),
    Slider(f64),
    Grid([f64; 2]),
}

impl Control {
    #[must_use]
    pub fn default_value(&self) -> TuningValue {
        match self {
            Self::Choice { default, .. } => TuningValue::Choice(default.clone()),
            Self::Slider { default, .. } => TuningValue::Slider(*default),
            Self::Grid { default, .. } => TuningValue::Grid(*default),
        }
    }
}

type Result<T> = std::result::Result<T, ProjectError>;

fn invalid(why: impl std::fmt::Display) -> ProjectError {
    ProjectError::Extension(format!("catchlight.tuning: {why}"))
}

fn encode(data: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    ciborium::into_writer(data, &mut bytes).map_err(invalid)?;
    Ok(bytes)
}
