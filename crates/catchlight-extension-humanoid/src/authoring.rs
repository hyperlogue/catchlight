//! Checked edits a tool makes on a person's behalf. [`Humanoid::set`],
//! [`Humanoid::set_zone`], [`Humanoid::set_landmark`] and their removals
//! take anything; these refuse a request that names a param, node, part,
//! slot or vertex the model lacks, or a name the standard does not allow.

use catchlight_core::extension::ExtensionError;
use catchlight_core::{Model, NodeId, ParamId, SlotId};

use crate::{
    CONTROLS, Control, ControlMapping, Humanoid, Landmark, Zone, control, is_custom_key,
    is_well_formed_key,
};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum AuthoringError {
    #[error("a control name must not be empty")]
    EmptyControlName,
    #[error(
        "{name:?} is not a standard humanoid control{}",
        .nearest.map_or_default(|n| format!(" (did you mean {n:?}?)"))
    )]
    NonstandardControl {
        name: String,
        nearest: Option<&'static str>,
    },
    #[error("the model has no param {0:?}")]
    NoParam(ParamId),
    #[error("control {control:?} has a stop that is not finite: {stops:?}")]
    NonFiniteStop { control: String, stops: [f32; 3] },
    #[error("control {0:?} moves nothing that the standard counts, so it takes no travel")]
    NoTravel(String),
    #[error("control {control:?} has a travel that is not finite: {travel:?}")]
    NonFiniteTravel { control: String, travel: [f32; 2] },
    #[error("no control {0:?} is mapped")]
    NotMapped(String),
    #[error(
        "{name:?} is neither a standard humanoid zone nor a custom one, such as \"mystudio.tail\"{}",
        .nearest.map_or_default(|n| format!(" (did you mean {n:?}?)"))
    )]
    NonstandardZone {
        name: String,
        nearest: Option<&'static str>,
    },
    #[error(
        "{name:?} is neither a standard humanoid landmark nor a custom one, such as \"mystudio.tail_tip\"{}",
        .nearest.map_or_default(|n| format!(" (did you mean {n:?}?)"))
    )]
    NonstandardLandmark {
        name: String,
        nearest: Option<&'static str>,
    },
    #[error(
        "{0:?} cannot be a zone or landmark key: use lowercase words of letters, digits and \
         underscores, each starting with a letter, with dots between them"
    )]
    MalformedKey(String),
    #[error("the model has no node {0:?}")]
    NoNode(NodeId),
    #[error("node {0:?} is not a part")]
    NotAPart(NodeId),
    #[error("part {part:?} has no vertex slot {slot:?}")]
    NoSlot { part: NodeId, slot: SlotId },
    #[error("part {part:?} has no vertex {vertex}")]
    NoVertex { part: NodeId, vertex: u32 },
    #[error("zone {0:?} needs at least one node")]
    EmptyZone(String),
    #[error("{0} is not marked")]
    NotMarked(String),
    /// The data under the key cannot be decoded as this build's type, so it
    /// is kept rather than overwritten.
    #[error("the humanoid data cannot be edited: {0}")]
    Unreadable(ExtensionError),
}

/// What [`map`] did.
#[derive(Debug, Clone, PartialEq)]
pub struct Mapped {
    pub mapping: ControlMapping,
    /// The mapping this one replaced.
    pub replaced: Option<ControlMapping>,
}

/// Which control names an edit accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlNames {
    StandardOnly,
    /// Any name that is not empty, so a control from a newer standard can be
    /// mapped.
    AllowNonstandard,
}

/// The standard control named `name`. A name outside the list is refused
/// unless `names` allows it, which yields `None`.
pub fn standard_control(
    name: &str,
    names: ControlNames,
) -> Result<Option<&'static Control>, AuthoringError> {
    if let Some(c) = control(name) {
        return Ok(Some(c));
    }
    if name.is_empty() {
        return Err(AuthoringError::EmptyControlName);
    }
    if names == ControlNames::AllowNonstandard {
        return Ok(None);
    }
    Err(AuthoringError::NonstandardControl {
        name: name.to_string(),
        nearest: nearest(name, CONTROLS.iter().map(|c| c.name)),
    })
}

/// The candidate within a few edits of `name`, for a "did you mean".
fn nearest(name: &str, candidates: impl Iterator<Item = &'static str>) -> Option<&'static str> {
    candidates
        .map(|c| (edit_distance(name, c), c))
        .filter(|(d, _)| *d <= 3)
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (above + 1)
                .min(row[j] + 1)
                .min(diagonal + usize::from(ca != *cb));
            diagonal = above;
        }
    }
    row[b.len()]
}

/// Maps `control_name` onto `param`, replacing its mapping. Without `stops`,
/// a two-sided control spans the param's min, default and max, and a
/// one-sided control rests at the default and reaches the end of the range
/// farther from it.
///
/// `travel` is how far -1 and +1 move the model, in the unit of the control's
/// [`Travel`](crate::Travel). Without it, a control that is on `param` already
/// keeps what it had, and any other takes the usual.
pub fn map(
    model: &mut Model,
    control_name: &str,
    param: &ParamId,
    stops: Option<[f32; 3]>,
    travel: Option<[f32; 2]>,
    names: ControlNames,
) -> Result<Mapped, AuthoringError> {
    let standard = standard_control(control_name, names)?;
    let limits = model
        .param(param)
        .ok_or_else(|| AuthoringError::NoParam(param.clone()))?;
    let stops = match stops {
        Some(stops) => stops,
        None if standard.is_some_and(|c| c.one_sided) => {
            let far = if limits.default - limits.min > limits.max - limits.default {
                limits.min
            } else {
                limits.max
            };
            [limits.default, limits.default, far]
        }
        None => [limits.min, limits.default, limits.max],
    };
    if !stops.iter().all(|s| s.is_finite()) {
        return Err(AuthoringError::NonFiniteStop {
            control: control_name.to_string(),
            stops,
        });
    }
    if let Some(travel) = travel {
        if standard.and_then(|c| c.travel).is_none() {
            return Err(AuthoringError::NoTravel(control_name.to_string()));
        }
        if !travel.iter().all(|t| t.is_finite()) {
            return Err(AuthoringError::NonFiniteTravel {
                control: control_name.to_string(),
                travel,
            });
        }
    }
    let humanoid = model
        .extension_or_default::<Humanoid>()
        .map_err(AuthoringError::Unreadable)?;
    let kept = humanoid.mapping(control_name);
    let kept = kept.filter(|m| m.param == *param).and_then(|m| m.travel);
    let mut mapping = ControlMapping {
        param: param.clone(),
        stops,
        travel: travel.or(kept),
    };
    let replaced = humanoid.set(control_name, mapping.clone());
    if let Some(set) = humanoid.mapping(control_name) {
        mapping = set;
    }
    Ok(Mapped { mapping, replaced })
}

/// Removes `control_name`'s mapping and returns it. Removing the last
/// mapping or mark removes the extension from the model.
pub fn unmap(model: &mut Model, control_name: &str) -> Result<ControlMapping, AuthoringError> {
    let not_mapped = || AuthoringError::NotMapped(control_name.to_string());
    let humanoid = match model.extension_mut::<Humanoid>() {
        Ok(humanoid) => humanoid,
        Err(ExtensionError::Missing) => return Err(not_mapped()),
        Err(e) => return Err(AuthoringError::Unreadable(e)),
    };
    // A first write reconciles, so every mapping left resolves.
    let removed = humanoid.remove(control_name).ok_or_else(not_mapped)?;
    if humanoid.is_empty() {
        model.remove_extension::<Humanoid>();
    }
    Ok(removed)
}

/// Which zone and landmark keys an edit accepts. None accepts a key that is
/// not [well formed](is_well_formed_key).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKeys {
    /// Standard keys, and an author's own, which have a dot.
    StandardOrCustom,
    /// Also one word outside the standard, so a key from a newer standard
    /// can be marked.
    AllowNonstandard,
}

/// Whether an edit may write zone key `key`.
pub fn check_zone_key(key: &str, keys: MarkKeys) -> Result<(), AuthoringError> {
    if accepts(key, keys, Zone::named(key).is_some())? {
        return Ok(());
    }
    Err(AuthoringError::NonstandardZone {
        name: key.to_string(),
        nearest: nearest(key, Zone::ALL.iter().map(|z| z.name())),
    })
}

/// Whether an edit may write landmark key `key`.
pub fn check_landmark_key(key: &str, keys: MarkKeys) -> Result<(), AuthoringError> {
    if accepts(key, keys, Landmark::named(key).is_some())? {
        return Ok(());
    }
    Err(AuthoringError::NonstandardLandmark {
        name: key.to_string(),
        nearest: nearest(key, Landmark::ALL.iter().map(|l| l.name())),
    })
}

fn accepts(key: &str, keys: MarkKeys, standard: bool) -> Result<bool, AuthoringError> {
    if !is_well_formed_key(key) {
        return Err(AuthoringError::MalformedKey(key.to_string()));
    }
    Ok(standard || is_custom_key(key) || keys == MarkKeys::AllowNonstandard)
}

/// Marks `nodes` as `zone`, replacing what it was, and returns what it
/// replaced. A node may be a part or any node above parts; the zone
/// covers every part at or under it.
pub fn mark_zone(
    model: &mut Model,
    zone: &str,
    nodes: &[NodeId],
    keys: MarkKeys,
) -> Result<Option<Vec<NodeId>>, AuthoringError> {
    check_zone_key(zone, keys)?;
    if nodes.is_empty() {
        return Err(AuthoringError::EmptyZone(zone.to_string()));
    }
    if let Some(missing) = nodes.iter().find(|id| model.node(id).is_none()) {
        return Err(AuthoringError::NoNode(missing.clone()));
    }
    let humanoid = model
        .extension_or_default::<Humanoid>()
        .map_err(AuthoringError::Unreadable)?;
    Ok(humanoid.set_zone(zone, nodes.iter().cloned()))
}

/// Removes zone `name`'s marking and returns its nodes. Removing the
/// last mapping or mark removes the extension from the model.
pub fn unmark_zone(model: &mut Model, name: &str) -> Result<Vec<NodeId>, AuthoringError> {
    let removed = edit_existing(model, |h| h.remove_zone(name), || format!("zone {name:?}"))?;
    Ok(removed)
}

/// Pins `landmark` to the existing `slot` on `part`, replacing what it was
/// pinned to, and returns that.
pub fn mark_landmark(
    model: &mut Model,
    landmark: &str,
    part: &NodeId,
    slot: &SlotId,
    keys: MarkKeys,
) -> Result<Option<(NodeId, SlotId)>, AuthoringError> {
    check_landmark_key(landmark, keys)?;
    check_part(model, part)?;
    if model.slot(part, slot).is_none() {
        return Err(AuthoringError::NoSlot {
            part: part.clone(),
            slot: slot.clone(),
        });
    }
    let humanoid = model
        .extension_or_default::<Humanoid>()
        .map_err(AuthoringError::Unreadable)?;
    Ok(humanoid.set_landmark(landmark, part.clone(), slot.clone()))
}

/// The slot [`mark_landmark_at`] keeps for `landmark` on a part:
/// `landmark-<key>`. Every well-formed key makes a valid Id.
#[must_use]
pub fn landmark_slot(landmark: &str) -> Option<SlotId> {
    SlotId::new(format!("landmark-{landmark}")).ok()
}

/// Pins `landmark` to `vertex` of `part`: fills the part's
/// [`landmark_slot`], adding it if the part lacks it, then marks it. A slot
/// an earlier mark added on another part is left in place.
pub fn mark_landmark_at(
    model: &mut Model,
    landmark: &str,
    part: &NodeId,
    vertex: u32,
    keys: MarkKeys,
) -> Result<Option<(NodeId, SlotId)>, AuthoringError> {
    check_landmark_key(landmark, keys)?;
    let vertices = check_part(model, part)?;
    if vertex as usize >= vertices {
        return Err(AuthoringError::NoVertex {
            part: part.clone(),
            vertex,
        });
    }
    let slot = landmark_slot(landmark)
        .ok_or_else(|| AuthoringError::MalformedKey(landmark.to_string()))?;
    if model.slot(part, &slot).is_none() {
        model
            .slot_add(part, slot.clone())
            .map_err(|_| AuthoringError::NotAPart(part.clone()))?;
    }
    model
        .slot_fill(part, &slot, vertex)
        .map_err(|_| AuthoringError::NoVertex {
            part: part.clone(),
            vertex,
        })?;
    mark_landmark(model, landmark, part, &slot, keys)
}

/// Removes landmark `name` and returns the slot it was pinned to, if that
/// slot still exists. The slot itself stays on its part.
pub fn unmark_landmark(
    model: &mut Model,
    name: &str,
) -> Result<Option<(NodeId, SlotId)>, AuthoringError> {
    edit_existing(
        model,
        |h| h.remove_landmark(name),
        || format!("landmark {name:?}"),
    )
}

/// The vertex count of `part`, or why it cannot carry a landmark.
fn check_part(model: &Model, part: &NodeId) -> Result<usize, AuthoringError> {
    match model.node(part).map(|n| &n.kind) {
        None => Err(AuthoringError::NoNode(part.clone())),
        Some(catchlight_core::ModelNodeKind::Part(p)) => Ok(p.mesh().vertex_count()),
        Some(_) => Err(AuthoringError::NotAPart(part.clone())),
    }
}

/// Runs a removal on existing humanoid data, removing the extension when
/// nothing is left.
fn edit_existing<T>(
    model: &mut Model,
    remove: impl FnOnce(&mut Humanoid) -> Option<T>,
    what: impl Fn() -> String,
) -> Result<T, AuthoringError> {
    let humanoid = match model.extension_mut::<Humanoid>() {
        Ok(humanoid) => humanoid,
        Err(ExtensionError::Missing) => return Err(AuthoringError::NotMarked(what())),
        Err(e) => return Err(AuthoringError::Unreadable(e)),
    };
    let removed = remove(humanoid).ok_or_else(|| AuthoringError::NotMarked(what()))?;
    if humanoid.is_empty() {
        model.remove_extension::<Humanoid>();
    }
    Ok(removed)
}
