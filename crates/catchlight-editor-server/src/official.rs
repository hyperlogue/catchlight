//! The official extensions' typed commands: edits through the extension
//! crates' checked authoring functions, and reads of the model alone that a
//! replica answers too.

use catchlight_core::extension::ExtensionError;
use catchlight_core::{Model, Slot};
use catchlight_editor_protocol::*;
use catchlight_extension_animations::authoring as animations;
use catchlight_extension_animations::{Animations, Clip, LaneTarget};
use catchlight_extension_expressions::authoring as expressions;
use catchlight_extension_expressions::{
    EMOTIONS, Expression, Expressions, Group, Setting, Target, VISEMES,
};
use catchlight_extension_humanoid::authoring as humanoid;
use catchlight_extension_humanoid::{
    CONTROLS, ControlMapping, Humanoid, Landmark, TravelUnit as Unit, Zone, control_range,
};

use crate::EditorError;

impl From<humanoid::AuthoringError> for EditorError {
    fn from(e: humanoid::AuthoringError) -> Self {
        Self::Humanoid(e)
    }
}

impl From<expressions::AuthoringError> for EditorError {
    fn from(e: expressions::AuthoringError) -> Self {
        Self::Expressions(e)
    }
}

impl From<animations::AuthoringError> for EditorError {
    fn from(e: animations::AuthoringError) -> Self {
        Self::Animations(e)
    }
}

impl From<animations::InputError> for EditorError {
    fn from(e: animations::InputError) -> Self {
        Self::Input(e)
    }
}

pub const fn humanoid_code(e: &humanoid::AuthoringError) -> ErrorCode {
    use humanoid::AuthoringError as E;
    match e {
        E::EmptyControlName
        | E::NonFiniteStop { .. }
        | E::NoTravel(_)
        | E::NonFiniteTravel { .. }
        | E::MalformedKey(_)
        | E::NoVertex { .. }
        | E::NotAPart(_)
        | E::EmptyZone(_) => ErrorCode::BadRequest,
        E::NonstandardControl { .. } => ErrorCode::NonstandardControl,
        E::NonstandardZone { .. } | E::NonstandardLandmark { .. } => ErrorCode::NonstandardKey,
        E::NoParam(_) => ErrorCode::NoParam,
        E::NoNode(_) | E::NoSlot { .. } => ErrorCode::NoNode,
        E::NotMapped(_) | E::NotMarked(_) => ErrorCode::Edit,
        E::Unreadable(_) => ErrorCode::ExtensionUnread,
    }
}

pub const fn expressions_code(e: &expressions::AuthoringError) -> ErrorCode {
    use expressions::AuthoringError as E;
    match e {
        E::EmptyName(_) | E::NoSettings { .. } | E::ControlValue { .. } | E::ParamValue { .. } => {
            ErrorCode::BadRequest
        }
        E::Control(e) => humanoid_code(e),
        E::NoParam(_) => ErrorCode::NoParam,
        E::NoMember { .. } => ErrorCode::Edit,
        E::Unreadable(_) => ErrorCode::ExtensionUnread,
    }
}

pub const fn animations_code(e: &animations::AuthoringError) -> ErrorCode {
    use animations::AuthoringError as E;
    match e {
        E::Unplayable(_) => ErrorCode::BadRequest,
        E::NoParam(_) => ErrorCode::NoParam,
        E::NoClip(_) => ErrorCode::Edit,
        E::Unreadable(_) => ErrorCode::ExtensionUnread,
    }
}

pub const fn input_code(e: &animations::InputError) -> ErrorCode {
    use animations::InputError as E;
    match e {
        E::MappingsUnreadable(_) | E::MembersUnreadable(_) => ErrorCode::ExtensionUnread,
        E::NoMappings
        | E::NotMapped { .. }
        | E::ControlValue { .. }
        | E::NoMembers(_)
        | E::NoMember { .. }
        | E::Weight { .. } => ErrorCode::BadRequest,
    }
}

const fn group(group: ExpressionGroup) -> Group {
    match group {
        ExpressionGroup::Expression => Group::Expression,
        ExpressionGroup::Viseme => Group::Viseme,
    }
}

fn mapping_info(control: &str, mapping: ControlMapping) -> ControlMappingInfo {
    ControlMappingInfo {
        control: control.to_string(),
        param: mapping.param,
        stops: mapping.stops,
        travel: mapping.travel,
        control_range: control_range(control),
    }
}

fn expression_info(expression: Expression) -> ExpressionInfo {
    ExpressionInfo {
        name: expression.name,
        settings: expression
            .settings
            .into_iter()
            .map(|s| match s.target {
                Target::Control(control) => ExpressionSetting {
                    control: Some(control),
                    param: None,
                    value: s.value,
                },
                Target::Param(param) => ExpressionSetting {
                    control: None,
                    param: Some(param),
                    value: s.value,
                },
            })
            .collect(),
    }
}

fn setting(setting: ExpressionSetting) -> Result<Setting, EditorError> {
    match (setting.control, setting.param) {
        (Some(control), None) => Ok(Setting::control(control, setting.value)),
        (None, Some(param)) => Ok(Setting::param(param, setting.value)),
        _ => Err(EditorError::BadRequest(
            "a setting names exactly one of `control` and `param`".into(),
        )),
    }
}

const fn control_names(nonstandard: bool) -> humanoid::ControlNames {
    if nonstandard {
        humanoid::ControlNames::AllowNonstandard
    } else {
        humanoid::ControlNames::StandardOnly
    }
}

pub fn humanoid_map(
    model: &mut Model,
    control: &str,
    param: &ParamId,
    stops: Option<[f32; 3]>,
    travel: Option<[f32; 2]>,
    nonstandard: bool,
) -> Result<ResponseBody, EditorError> {
    let mapped = humanoid::map(
        model,
        control,
        param,
        stops,
        travel,
        control_names(nonstandard),
    )?;
    Ok(ResponseBody::HumanoidMapped {
        mapping: mapping_info(control, mapped.mapping),
        replaced: mapped.replaced.map(|m| mapping_info(control, m)),
    })
}

pub fn humanoid_unmap(model: &mut Model, control: &str) -> Result<ResponseBody, EditorError> {
    let removed = humanoid::unmap(model, control)?;
    Ok(ResponseBody::HumanoidUnmapped {
        mapping: mapping_info(control, removed),
    })
}

const fn mark_keys(nonstandard: bool) -> humanoid::MarkKeys {
    if nonstandard {
        humanoid::MarkKeys::AllowNonstandard
    } else {
        humanoid::MarkKeys::StandardOrCustom
    }
}

fn zone_info(zone: &str, nodes: Vec<NodeId>) -> ZoneInfo {
    ZoneInfo {
        zone: zone.to_string(),
        nodes,
    }
}

fn landmark_info(model: &Model, landmark: &str, slot: Option<(NodeId, SlotId)>) -> LandmarkInfo {
    LandmarkInfo {
        landmark: landmark.to_string(),
        slot: slot.map(|(part, slot)| LandmarkSlotInfo {
            vertex: model.slot(&part, &slot).and_then(Slot::vertex),
            part,
            slot,
        }),
    }
}

pub fn humanoid_mark_zone(
    model: &mut Model,
    zone: &str,
    nodes: &[NodeId],
    nonstandard: bool,
) -> Result<ResponseBody, EditorError> {
    let replaced = humanoid::mark_zone(model, zone, nodes, mark_keys(nonstandard))?;
    let marked = model
        .extension::<Humanoid>()
        .ok()
        .and_then(|h| h.zone(zone))
        .unwrap_or_else(|| nodes.to_vec());
    Ok(ResponseBody::HumanoidZoneMarked {
        marked: zone_info(zone, marked),
        replaced: replaced.map(|nodes| zone_info(zone, nodes)),
    })
}

pub fn humanoid_unmark_zone(model: &mut Model, zone: &str) -> Result<ResponseBody, EditorError> {
    let removed = humanoid::unmark_zone(model, zone)?;
    Ok(ResponseBody::HumanoidZoneUnmarked {
        unmarked: zone_info(zone, removed),
    })
}

pub fn humanoid_mark_landmark(
    model: &mut Model,
    landmark: &str,
    part: &NodeId,
    vertex: u32,
    nonstandard: bool,
) -> Result<ResponseBody, EditorError> {
    // Read before the edit: re-pinning on the same part refills the slot.
    let before = model
        .extension::<Humanoid>()
        .ok()
        .and_then(|h| h.landmark(landmark))
        .map(|slot| landmark_info(model, landmark, Some(slot)));
    let replaced =
        humanoid::mark_landmark_at(model, landmark, part, vertex, mark_keys(nonstandard))?;
    let marked = model
        .extension::<Humanoid>()
        .ok()
        .and_then(|h| h.landmark(landmark));
    Ok(ResponseBody::HumanoidLandmarkMarked {
        marked: landmark_info(model, landmark, marked),
        replaced: replaced.and(before),
    })
}

pub fn humanoid_unmark_landmark(
    model: &mut Model,
    landmark: &str,
) -> Result<ResponseBody, EditorError> {
    let removed = humanoid::unmark_landmark(model, landmark)?;
    Ok(ResponseBody::HumanoidLandmarkUnmarked {
        unmarked: landmark_info(model, landmark, removed),
    })
}

pub fn expression_set(
    model: &mut Model,
    which: ExpressionGroup,
    name: &str,
    settings: Vec<ExpressionSetting>,
    nonstandard: bool,
) -> Result<ResponseBody, EditorError> {
    let settings = settings
        .into_iter()
        .map(setting)
        .collect::<Result<Vec<_>, _>>()?;
    let stored = Expression::new(name, settings.clone());
    let replaced = expressions::set(
        model,
        group(which),
        name,
        settings,
        control_names(nonstandard),
    )?;
    Ok(ResponseBody::Expression {
        group: which,
        expression: expression_info(stored),
        replaced: replaced.map(expression_info),
    })
}

pub fn expression_delete(
    model: &mut Model,
    which: ExpressionGroup,
    name: &str,
) -> Result<ResponseBody, EditorError> {
    let removed = expressions::remove(model, group(which), name)?;
    Ok(ResponseBody::ExpressionDeleted {
        group: which,
        expression: expression_info(removed),
    })
}

pub fn viseme_add_standard(model: &mut Model, replace: bool) -> Result<ResponseBody, EditorError> {
    let existing = if replace {
        expressions::OnExisting::Replace
    } else {
        expressions::OnExisting::Keep
    };
    let report = expressions::add_standard_visemes(model, existing)?;
    Ok(ResponseBody::VisemesAdded {
        added: report.added,
        replaced: report.replaced,
        skipped: report.skipped,
    })
}

/// `None` when the model carries none; data this editor cannot read is
/// refused rather than shown as empty.
fn read<T: catchlight_core::extension::Extension>(
    model: &Model,
) -> Result<Option<&T>, EditorError> {
    match model.extension::<T>() {
        Ok(data) => Ok(Some(data)),
        Err(ExtensionError::Missing) => Ok(None),
        Err(e) => Err(EditorError::ExtensionUnread {
            key: T::KEY,
            why: e.to_string(),
        }),
    }
}

pub fn humanoid_get(model: &Model) -> Result<ResponseBody, EditorError> {
    let humanoid = read::<Humanoid>(model)?;
    let mappings = humanoid.map_or_default(|h| {
        h.mappings()
            .map(|(control, m)| mapping_info(control, m))
            .collect()
    });
    let zones = humanoid.map_or_default(|h| {
        h.zones()
            .map(|(name, nodes)| zone_info(name, nodes))
            .collect()
    });
    let landmarks = humanoid.map_or_default(|h| {
        h.landmarks()
            .map(|(name, slot)| landmark_info(model, name, slot))
            .collect()
    });
    Ok(ResponseBody::Humanoid {
        mappings,
        zones,
        standard_zones: Zone::ALL.iter().map(|z| z.name().to_string()).collect(),
        landmarks,
        standard_landmarks: Landmark::ALL.iter().map(|l| l.name().to_string()).collect(),
        controls: CONTROLS
            .iter()
            .map(|c| StandardControlInfo {
                name: c.name.to_string(),
                one_sided: c.one_sided,
                control_range: [c.min(), c.max()],
                travel_unit: c.travel.map(|t| match t.unit {
                    Unit::Degrees => TravelUnit::Degrees,
                    Unit::FaceHeights => TravelUnit::FaceHeights,
                }),
            })
            .collect(),
    })
}

pub fn expression_list(model: &Model) -> Result<ResponseBody, EditorError> {
    let data = read::<Expressions>(model)?;
    let members = |g: Group| -> Vec<ExpressionInfo> {
        data.map_or_default(|d| d.all(g).map(expression_info).collect())
    };
    Ok(ResponseBody::Expressions {
        expressions: members(Group::Expression),
        visemes: members(Group::Viseme),
        emotion_names: EMOTIONS.iter().map(ToString::to_string).collect(),
        viseme_names: VISEMES.iter().map(ToString::to_string).collect(),
    })
}

/// A lane whose param is gone is left out, as the extension reads it.
pub fn clip_list(model: &Model) -> Result<ResponseBody, EditorError> {
    let clips = read::<Animations>(model)?
        .map_or_default(|animations| animations.clips().collect::<Vec<_>>());
    Ok(ResponseBody::Clips {
        clips: clips
            .into_iter()
            .map(|clip| ClipInfo {
                lanes: clip
                    .lanes
                    .iter()
                    .map(|lane| LaneInfo {
                        target: match &lane.target {
                            LaneTarget::Param(param) => LaneTargetInfo::Param {
                                param: param.clone(),
                            },
                            LaneTarget::Control(name) => {
                                LaneTargetInfo::Control { name: name.clone() }
                            }
                            LaneTarget::Expression(name) => {
                                LaneTargetInfo::Expression { name: name.clone() }
                            }
                            LaneTarget::Viseme(name) => {
                                LaneTargetInfo::Viseme { name: name.clone() }
                            }
                        },
                        keyframes: lane.keyframes().len() as u32,
                    })
                    .collect(),
                name: clip.name,
                timestep: clip.timestep,
                length: clip.length,
                lead_in: clip.lead_in,
                lead_out: clip.lead_out,
            })
            .collect(),
    })
}

pub fn clip_set(model: &mut Model, clip: &ClipData) -> Result<ResponseBody, EditorError> {
    let clip: Clip = reshape(clip)?;
    let replaced = animations::set(model, clip.clone())?;
    Ok(ResponseBody::ClipSet {
        clip: reshape(&clip)?,
        replaced: replaced.as_ref().map(reshape).transpose()?,
    })
}

pub fn clip_remove(model: &mut Model, name: &str) -> Result<ResponseBody, EditorError> {
    let removed = animations::remove(model, name)?;
    Ok(ResponseBody::ClipRemoved {
        clip: reshape(&removed)?,
    })
}

/// Between a wire clip or lane and the animations extension's own, through
/// the JSON both read: a lane naming no target, or two, is refused.
pub fn reshape<T: serde::Serialize, U: serde::de::DeserializeOwned>(
    from: &T,
) -> Result<U, EditorError> {
    serde_json::to_value(from)
        .and_then(serde_json::from_value)
        .map_err(|e| EditorError::BadRequest(e.to_string()))
}

pub fn extension_warnings(model: &Model) -> ResponseBody {
    ResponseBody::ExtensionWarnings {
        warnings: model
            .extension_warnings()
            .into_iter()
            .map(|w| ExtensionWarningInfo {
                key: w.key,
                code: w.warning.code.into_owned(),
                message: w.warning.message,
                subjects: w.warning.subjects.iter().map(ExtensionRef::from).collect(),
            })
            .collect(),
    }
}
