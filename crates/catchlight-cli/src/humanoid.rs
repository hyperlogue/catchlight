//! `humanoid`: the control mappings of the official `catchlight.humanoid`
//! extension, edited in the file's structure section. No image is decoded.

use std::path::Path;

use catchlight_core::extension::{Extension, Warning};
use catchlight_core::formats::clm::ClmFile;
use catchlight_core::{Model, NodeId, ParamId, SlotId};
use catchlight_extension_humanoid::authoring::{self, AuthoringError, ControlNames, MarkKeys};
use catchlight_extension_humanoid::{CONTROLS, Humanoid, control_range};
use serde::Serialize;

use crate::{Error, extension, file};

/// `control_range` is the values the control takes, never its param's.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StandardControl {
    pub name: &'static str,
    pub one_sided: bool,
    pub control_range: [f32; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Mapping {
    pub control: String,
    pub param: String,
    pub stops: [f32; 3],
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

impl std::fmt::Display for WarningLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "warning: {}: {}", self.code, self.message)
    }
}

/// A marked zone: the nodes whose parts it covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ZoneMark {
    pub zone: String,
    pub nodes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ZoneMarked {
    pub zone: String,
    pub nodes: Vec<String>,
    /// The nodes it covered before.
    pub replaced: Option<Vec<String>>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LandmarkMarked {
    pub landmark: String,
    pub slot: SlotRef,
    /// The slot it was pinned to before.
    pub replaced: Option<SlotRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Listing {
    pub mappings: Vec<Mapping>,
    pub zones: Vec<ZoneMark>,
    pub landmarks: Vec<LandmarkMark>,
    /// Standard controls with no mapping, in the standard order.
    pub unmapped: Vec<&'static str>,
    pub warnings: Vec<WarningLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Mapped {
    pub control: String,
    pub param: String,
    pub stops: [f32; 3],
    /// The mapping this one replaced.
    pub replaced: Option<Mapping>,
}

/// An edit's result, and the edited extension's warnings for the model it
/// leaves, which never fail the edit.
#[derive(Debug)]
pub struct Edited<T> {
    pub result: T,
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
        })
        .collect()
}

pub fn list(path: &Path) -> Result<Listing, Error> {
    let clm = file::read(path)?;
    let humanoid: Humanoid = extension::for_edit(&clm, path)?;
    let mappings: Vec<Mapping> = humanoid
        .mappings()
        .map(|(name, m)| Mapping {
            control: name.to_string(),
            param: m.param.to_string(),
            stops: m.stops,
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
        unmapped,
        warnings: warning_lines(extension::warnings(&clm, path, Humanoid::KEY)?),
    })
}

/// Without `stops`, a two-sided control spans the param's min, default and
/// max, and a one-sided control rests at the default and reaches the end of
/// the range farther from it.
pub fn map(
    path: &Path,
    control_name: &str,
    param: &str,
    stops: Option<[f32; 3]>,
    nonstandard: bool,
) -> Result<Edited<Mapped>, Error> {
    let names = if nonstandard {
        ControlNames::AllowNonstandard
    } else {
        ControlNames::StandardOnly
    };
    authoring::standard_control(control_name, names).map_err(|e| authoring_error(e, path))?;
    let mut clm = file::read(path)?;
    let (mut model, _) = file::load(&clm, path)?;
    let param = parse_param(param)?;
    let mapped = authoring::map(&mut model, control_name, &param, stops, names)
        .map_err(|e| authoring_error(e, path))?;
    let warnings = save(&mut clm, path, &model)?;
    Ok(Edited {
        result: Mapped {
            control: control_name.to_string(),
            param: param.to_string(),
            stops: mapped.mapping.stops,
            replaced: mapped.replaced.map(|m| Mapping {
                control: control_name.to_string(),
                param: m.param.to_string(),
                stops: m.stops,
                control_range: control_range(control_name),
            }),
        },
        warnings,
    })
}

/// Removing the last mapping drops the extension from the file.
pub fn unmap(path: &Path, control_name: &str) -> Result<Edited<Mapping>, Error> {
    let mut clm = file::read(path)?;
    let (mut model, _) = file::load(&clm, path)?;
    let removed =
        authoring::unmap(&mut model, control_name).map_err(|e| authoring_error(e, path))?;
    let warnings = save(&mut clm, path, &model)?;
    Ok(Edited {
        result: Mapping {
            control: control_name.to_string(),
            param: removed.param.to_string(),
            stops: removed.stops,
            control_range: control_range(control_name),
        },
        warnings,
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

fn parse_node(id: &str) -> Result<NodeId, Error> {
    NodeId::new(id).map_err(|source| Error::BadId {
        value: id.to_string(),
        source,
    })
}

/// Marks `zone` as the parts at or under `nodes`, replacing what it was.
pub fn mark_zone(
    path: &Path,
    zone: &str,
    nodes: &[String],
    nonstandard: bool,
) -> Result<Edited<ZoneMarked>, Error> {
    let keys = mark_keys(nonstandard);
    authoring::check_zone_key(zone, keys).map_err(|e| authoring_error(e, path))?;
    let nodes = nodes
        .iter()
        .map(|id| parse_node(id))
        .collect::<Result<Vec<_>, _>>()?;
    let mut clm = file::read(path)?;
    let (mut model, _) = file::load(&clm, path)?;
    let replaced = authoring::mark_zone(&mut model, zone, &nodes, keys)
        .map_err(|e| authoring_error(e, path))?;
    let warnings = save(&mut clm, path, &model)?;
    Ok(Edited {
        result: ZoneMarked {
            zone: zone.to_string(),
            nodes: ids(&nodes),
            replaced: replaced.as_deref().map(ids),
        },
        warnings,
    })
}

/// Removing the last mapping or mark drops the extension from the file.
pub fn unmark_zone(path: &Path, zone: &str) -> Result<Edited<ZoneMark>, Error> {
    let mut clm = file::read(path)?;
    let (mut model, _) = file::load(&clm, path)?;
    let removed = authoring::unmark_zone(&mut model, zone).map_err(|e| authoring_error(e, path))?;
    let warnings = save(&mut clm, path, &model)?;
    Ok(Edited {
        result: ZoneMark {
            zone: zone.to_string(),
            nodes: ids(&removed),
        },
        warnings,
    })
}

/// Where a landmark goes: an existing slot, or a vertex to fill the part's
/// `landmark-<key>` slot with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pin {
    Slot(String),
    Vertex(u32),
}

/// Pins `landmark` on `part`, replacing what it was pinned to.
pub fn mark_landmark(
    path: &Path,
    landmark: &str,
    part: &str,
    pin: &Pin,
    nonstandard: bool,
) -> Result<Edited<LandmarkMarked>, Error> {
    let keys = mark_keys(nonstandard);
    authoring::check_landmark_key(landmark, keys).map_err(|e| authoring_error(e, path))?;
    let part = parse_node(part)?;
    let mut clm = file::read(path)?;
    let (mut model, _) = file::load(&clm, path)?;
    let replaced = match pin {
        Pin::Slot(slot) => {
            let slot = SlotId::new(slot).map_err(|source| Error::BadId {
                value: slot.clone(),
                source,
            })?;
            authoring::mark_landmark(&mut model, landmark, &part, &slot, keys)
        }
        Pin::Vertex(vertex) => {
            authoring::mark_landmark_at(&mut model, landmark, &part, *vertex, keys)
        }
    }
    .map_err(|e| authoring_error(e, path))?;
    if let Pin::Vertex(_) = pin {
        // The part's slot was added or filled: write that node, and only it.
        let structure = model.to_clm_structure().map_err(|source| Error::Encode {
            path: path.to_path_buf(),
            source,
        })?;
        let edited = structure.nodes.into_iter().find(|n| n.id == part);
        if let (Some(edited), Some(slot)) =
            (edited, clm.doc.nodes.iter_mut().find(|n| n.id == part))
        {
            *slot = edited;
        }
    }
    let warnings = save(&mut clm, path, &model)?;
    let (part, slot) = model
        .extension::<Humanoid>()
        .ok()
        .and_then(|h| h.landmark(landmark))
        .ok_or_else(|| Error::BadValue {
            field: "a landmark".into(),
            expected: "a slot after marking".into(),
            value: landmark.to_string(),
        })?;
    Ok(Edited {
        result: LandmarkMarked {
            landmark: landmark.to_string(),
            slot: slot_ref(&model, part, slot),
            replaced: replaced.map(|(p, s)| slot_ref(&model, p, s)),
        },
        warnings,
    })
}

/// Removes a landmark; its slot stays on the part. Removing the last
/// mapping or mark drops the extension from the file.
pub fn unmark_landmark(path: &Path, landmark: &str) -> Result<Edited<LandmarkMark>, Error> {
    let mut clm = file::read(path)?;
    let (mut model, _) = file::load(&clm, path)?;
    let removed =
        authoring::unmark_landmark(&mut model, landmark).map_err(|e| authoring_error(e, path))?;
    let warnings = save(&mut clm, path, &model)?;
    Ok(Edited {
        result: LandmarkMark {
            landmark: landmark.to_string(),
            slot: removed.map(|(p, s)| slot_ref(&model, p, s)),
        },
        warnings,
    })
}

fn save(clm: &mut ClmFile, path: &Path, model: &Model) -> Result<Vec<WarningLine>, Error> {
    extension::store::<Humanoid>(clm, model)?;
    let bytes = file::encode(clm, path)?;
    file::write(path, &bytes)?;
    Ok(warning_lines(extension::model_warnings(
        model,
        Humanoid::KEY,
    )))
}

pub fn warning_lines(warnings: Vec<Warning>) -> Vec<WarningLine> {
    warnings.into_iter().map(WarningLine::from).collect()
}

pub(crate) fn parse_param(id: &str) -> Result<ParamId, Error> {
    ParamId::new(id).map_err(|source| Error::BadId {
        value: id.to_string(),
        source,
    })
}

pub(crate) fn authoring_error(error: AuthoringError, path: &Path) -> Error {
    match error {
        AuthoringError::EmptyControlName => Error::BadValue {
            field: "a control name".into(),
            expected: "a non-empty name".into(),
            value: String::new(),
        },
        AuthoringError::NonstandardControl { name, nearest } => {
            Error::NonstandardControl { name, nearest }
        }
        AuthoringError::NoParam(id) => Error::NoSuchId {
            path: path.to_path_buf(),
            kind: "param",
            id: id.to_string(),
        },
        AuthoringError::NonFiniteStop { stops, .. } => Error::BadValue {
            field: "--stops".into(),
            expected: "three finite numbers low,mid,high".into(),
            value: format!("{},{},{}", stops[0], stops[1], stops[2]),
        },
        AuthoringError::NotMapped(control) => Error::NotMapped {
            path: path.to_path_buf(),
            control,
        },
        error @ (AuthoringError::NonstandardZone { .. }
        | AuthoringError::NonstandardLandmark { .. }) => Error::NonstandardMark {
            problem: error.to_string(),
        },
        AuthoringError::MalformedKey(key) => Error::BadValue {
            field: "the zone or landmark key".into(),
            expected: "lowercase words of letters, digits and underscores, each starting \
                       with a letter, with dots between them"
                .into(),
            value: key,
        },
        AuthoringError::EmptyZone(zone) => Error::BadValue {
            field: format!("the nodes of zone {zone}"),
            expected: "at least one node".into(),
            value: String::new(),
        },
        AuthoringError::NoNode(id) => Error::NoSuchId {
            path: path.to_path_buf(),
            kind: "node",
            id: id.to_string(),
        },
        AuthoringError::NotAPart(id) => Error::BadValue {
            field: "the landmark's part".into(),
            expected: "a part, which has vertices".into(),
            value: id.to_string(),
        },
        AuthoringError::NoSlot { part, slot } => Error::NoSuchId {
            path: path.to_path_buf(),
            kind: "vertex slot",
            id: format!("{part}/{slot}"),
        },
        AuthoringError::NoVertex { part, vertex } => Error::BadValue {
            field: "--vertex".into(),
            expected: format!("a vertex index of part {part}"),
            value: vertex.to_string(),
        },
        AuthoringError::NotMarked(what) => Error::BadValue {
            field: "the mark".into(),
            expected: "something marked".into(),
            value: what,
        },
        AuthoringError::Unreadable(e) => extension::unreadable::<Humanoid>(e, path),
    }
}

const fn mark_keys(nonstandard: bool) -> MarkKeys {
    if nonstandard {
        MarkKeys::AllowNonstandard
    } else {
        MarkKeys::StandardOrCustom
    }
}

/// `low,mid,high`, each finite.
pub fn parse_stops(text: &str) -> Result<[f32; 3], Error> {
    let bad = || Error::BadValue {
        field: "--stops".into(),
        expected: "three finite numbers low,mid,high".into(),
        value: text.to_string(),
    };
    let stops: Vec<f32> = text
        .split(',')
        .map(|s| s.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| bad())?;
    let stops: [f32; 3] = stops.try_into().map_err(|_| bad())?;
    if !stops.iter().all(|s| s.is_finite()) {
        return Err(bad());
    }
    Ok(stops)
}

/// `name=value` with a finite value, as `--control` and `--param` take it.
pub fn parse_assignment(flag: &str, text: &str) -> Result<(String, f32), Error> {
    let bad = |expected: &str| Error::BadValue {
        field: flag.to_string(),
        expected: expected.to_string(),
        value: text.to_string(),
    };
    let (name, value) = text.rsplit_once('=').ok_or_else(|| bad("name=value"))?;
    let value: f32 = value
        .trim()
        .parse()
        .map_err(|_| bad("name=value with a numeric value"))?;
    if !value.is_finite() {
        return Err(bad("name=value with a finite value"));
    }
    Ok((name.to_string(), value))
}
