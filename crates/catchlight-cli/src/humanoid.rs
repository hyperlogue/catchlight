//! `humanoid`: the control mappings, zones and landmarks of the official
//! `catchlight.humanoid` extension. No image is decoded.

use std::path::Path;

use catchlight_core::extension::{Extension, Warning};
use catchlight_core::{Model, NodeId, SlotId};
use catchlight_extension_humanoid::{CONTROLS, HeadGaze, Humanoid, control_range};
use serde::Serialize;

use crate::{Error, extension, file};

/// `control_range` is the values the control takes, never its param's.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StandardControl {
    pub name: &'static str,
    pub one_sided: bool,
    pub control_range: [f32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub travel_unit: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Mapping {
    pub control: String,
    pub param: String,
    pub stops: [f32; 3],
    /// How far -1 and +1 move the model, in the control's `travel_unit`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub travel: Option<[f32; 2]>,
    pub control_range: [f32; 2],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WarningLine {
    pub code: String,
    pub message: String,
}

impl From<Warning> for WarningLine {
    fn from(warning: Warning) -> Self {
        Self {
            code: warning.code.into_owned(),
            message: warning.message,
        }
    }
}

/// A marked zone: the nodes whose parts it covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ZoneMark {
    pub zone: String,
    pub nodes: Vec<String>,
}

/// A vertex slot on a part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SlotRef {
    pub part: String,
    pub slot: String,
    /// The vertex filling the slot; `None` once a re-mesh emptied it.
    pub vertex: Option<u32>,
}

/// A landmark and the slot it is pinned to; `None` once that slot is gone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LandmarkMark {
    pub landmark: String,
    pub slot: Option<SlotRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Listing {
    pub mappings: Vec<Mapping>,
    pub zones: Vec<ZoneMark>,
    pub landmarks: Vec<LandmarkMark>,
    /// Where the head points as it turns, on a model whose eyes hold their aim.
    pub head_gaze: Option<HeadGaze>,
    /// Standard controls with no mapping, in the standard order.
    pub unmapped: Vec<&'static str>,
    pub warnings: Vec<WarningLine>,
}

#[must_use]
pub fn controls() -> Vec<StandardControl> {
    CONTROLS
        .iter()
        .map(|c| StandardControl {
            name: c.name,
            one_sided: c.one_sided,
            control_range: control_range(c.name),
            travel_unit: c.travel.map(|t| t.unit.name()),
        })
        .collect()
}

pub fn list(path: &Path) -> Result<Listing, Error> {
    let clm = file::read(path)?;
    let humanoid: Humanoid = extension::for_read(&clm, path)?;
    let mappings: Vec<Mapping> = humanoid
        .mappings()
        .map(|(name, m)| Mapping {
            control: name.to_string(),
            param: m.param.to_string(),
            stops: m.stops,
            travel: m.travel,
            control_range: control_range(name),
        })
        .collect();
    let unmapped = CONTROLS
        .iter()
        .filter(|c| humanoid.mapping(c.name).is_none())
        .map(|c| c.name)
        .collect();
    let (model, _) = file::load(&clm, path)?;
    let zones = humanoid
        .zones()
        .map(|(name, nodes)| ZoneMark {
            zone: name.to_string(),
            nodes: ids(&nodes),
        })
        .collect();
    let landmarks = humanoid
        .landmarks()
        .map(|(name, slot)| LandmarkMark {
            landmark: name.to_string(),
            slot: slot.map(|(part, slot)| slot_ref(&model, part, slot)),
        })
        .collect();
    Ok(Listing {
        mappings,
        zones,
        landmarks,
        head_gaze: humanoid.head_gaze(),
        unmapped,
        warnings: warning_lines(extension::warnings(&clm, path, Humanoid::KEY)?),
    })
}

fn ids(nodes: &[NodeId]) -> Vec<String> {
    nodes.iter().map(ToString::to_string).collect()
}

fn slot_ref(model: &Model, part: NodeId, slot: SlotId) -> SlotRef {
    let vertex = model
        .slot(&part, &slot)
        .and_then(catchlight_core::Slot::vertex);
    SlotRef {
        part: part.to_string(),
        slot: slot.to_string(),
        vertex,
    }
}

pub fn warning_lines(warnings: Vec<Warning>) -> Vec<WarningLine> {
    warnings.into_iter().map(WarningLine::from).collect()
}
