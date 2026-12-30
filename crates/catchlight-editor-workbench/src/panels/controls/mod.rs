//! The controls panel: the humanoid controls mapped onto params and tried
//! live, then the zones and landmarks a camera frames.
//!
//! The React editor's `controls-panel.tsx` is the record of what it shows and
//! does.

mod marks;

use std::collections::{BTreeMap, BTreeSet};

use catchlight_core::extension::Extension;
use catchlight_editor_protocol::{
    Command, ControlMappingInfo, ParamId, ResponseBody, SessionId, StandardControlInfo,
};
use catchlight_extension_humanoid::{Humanoid, TravelUnit, control};

use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

use super::official::{
    EmptyState, ExtensionWarnings, ParamOption, Resend, Sent, Unread, Warned, param_options,
    read_official, tree_entries,
};
pub use marks::{
    ADD_TO_ZONE, AddKeyProblem, LANDMARK_KEY_EXAMPLE, LANDMARKS_HEADING, LANDMARKS_HINT,
    LandmarkPart, LandmarkPin, LandmarkRow, MarkKind, SET_LANDMARK, USE_SELECTION,
    VERTEX_PLACEHOLDER, VertexProblem, ZONE_KEY_EXAMPLE, ZONES_HEADING, ZONES_HINT, ZoneRow,
};

/// Headings in order, each with the name prefixes it collects; any other
/// control goes under [`OTHER_GROUP`].
pub const CONTROL_GROUPS: [(&str, &[&str]); 7] = [
    ("Head", &["head_"]),
    ("Body", &["body_", "leg_", "knee_", "ankle_"]),
    ("Arms", &["shoulder_", "elbow_", "wrist_"]),
    ("Eyes", &["eye_"]),
    ("Brows", &["brow_"]),
    ("Cheeks", &["cheek_", "blush"]),
    ("Mouth", &["mouth_", "teeth_", "lip_", "tongue_"]),
];

pub const OTHER_GROUP: &str = "Other";

pub const MAPPED_ONLY: &str = "Mapped only";
/// A card's param list's choice for no mapping.
pub const UNMAPPED: &str = "Unmapped";

/// A control's live slider moves in steps of this.
pub const LIVE_STEP: f32 = 0.01;

const NOTHING_MAPPED: EmptyState = EmptyState {
    icon: "link",
    title: "No controls mapped yet",
    text: "Pick a param for a control to map it, or show every control to see what is left.",
};

/// The controls panel's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    pub(crate) mapped_only: bool,
    /// Names outside the standard the person chose to keep, sent as such
    /// from then on: a control, or `zone <key>` or `landmark <key>`.
    pub(crate) kept: BTreeSet<String>,
    /// Zone and landmark rows added here and not yet marked.
    pub(crate) added_zones: Vec<String>,
    pub(crate) added_landmarks: Vec<String>,
}

/// What the controls panel shows.
#[derive(Debug, Clone, PartialEq)]
pub enum ControlsView {
    Unread(Unread),
    Read(Box<Controls>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Controls {
    pub mapped_only: bool,
    pub mapped: usize,
    /// Every control listed: the standard ones and any mapped outside it.
    pub total: usize,
    /// As in "3 of 35 mapped".
    pub count: String,
    pub warnings: ExtensionWarnings,
    /// With "mapped only", only the groups with a mapped control.
    pub groups: Vec<ControlGroup>,
    /// When "mapped only" leaves nothing to show.
    pub empty: Option<EmptyState>,
    /// The choices of every card's param list, after "Unmapped" and before
    /// nothing else.
    pub params: Vec<ParamOption>,
    pub zones: Vec<ZoneRow>,
    pub landmarks: Vec<LandmarkRow>,
    /// The selected node when it is a part, for setting a landmark.
    pub landmark_part: Option<LandmarkPart>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ControlGroup {
    pub title: &'static str,
    pub cards: Vec<ControlCard>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ControlCard {
    pub name: String,
    /// Outside the standard list: mapped by an earlier keep, or by a file.
    pub standard: bool,
    pub mapping: Option<CardMapping>,
    /// The live input; `None` when none is set.
    pub live: Option<f32>,
    /// What the slider shows: the live input, or 0.
    pub slider: f32,
    /// The slider's range: 0..1 for a one-sided control, else -1..1.
    pub range: (f32, f32),
    /// Only a mapped control takes a live input.
    pub slider_enabled: bool,
    /// The live value as text: two decimals, or a dash when none is set.
    pub live_text: String,
    /// The label of the button that clears the live value.
    pub clear_live_label: String,
    /// The warnings about its mapped param, for the mark on the card.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardMapping {
    pub param: ParamId,
    /// The param's name, or its Id with "(removed)" once the model lacks it.
    pub label: String,
    /// The model lacks the param: the list offers it as an extra choice.
    pub removed: bool,
    /// The param values the control's -1, 0 and +1 land on.
    pub stops: [f32; 3],
    /// How far -1 and +1 move the model, for a control that has a unit.
    pub travel: Option<CardTravel>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardTravel {
    pub ends: [f32; 2],
    /// What a person reads after the numbers.
    pub unit: &'static str,
}

/// The labels of the three stop fields.
pub const STOP_LABELS: [&str; 3] = ["−1", "0", "+1"];
/// The labels of the two travel fields.
pub const TRAVEL_LABELS: [&str; 2] = ["−1 moves", "+1 moves"];

struct Entry<'a> {
    name: &'a str,
    one_sided: bool,
    standard: bool,
    mapping: Option<&'a ControlMappingInfo>,
}

/// The standard controls under their headings, in the standard's order, then
/// any mapped control outside the standard under [`OTHER_GROUP`].
fn group_controls<'a>(
    controls: &'a [StandardControlInfo],
    mappings: &'a [ControlMappingInfo],
) -> Vec<(&'static str, Vec<Entry<'a>>)> {
    let mapped: BTreeMap<&str, &ControlMappingInfo> =
        mappings.iter().map(|m| (m.control.as_str(), m)).collect();
    let mut groups: Vec<(&'static str, Vec<Entry<'a>>)> = CONTROL_GROUPS
        .iter()
        .map(|(title, _)| (*title, Vec::new()))
        .collect();
    let mut other = Vec::new();
    for c in controls {
        let entry = Entry {
            name: &c.name,
            one_sided: c.one_sided,
            standard: true,
            mapping: mapped.get(c.name.as_str()).copied(),
        };
        match CONTROL_GROUPS
            .iter()
            .position(|(_, prefixes)| prefixes.iter().any(|p| c.name.starts_with(p)))
        {
            Some(at) => groups[at].1.push(entry),
            None => other.push(entry),
        }
    }
    for m in mappings {
        if !controls.iter().any(|c| c.name == m.control) {
            other.push(Entry {
                name: &m.control,
                one_sided: false,
                standard: false,
                mapping: Some(m),
            });
        }
    }
    groups.push((OTHER_GROUP, other));
    groups.retain(|(_, entries)| !entries.is_empty());
    groups
}

impl Replica {
    /// What the controls panel shows now.
    #[must_use]
    pub fn controls(&self) -> ControlsView {
        let session = self.session();
        let body = match read_official(
            self,
            &Command::HumanoidGet { session },
            "humanoid control mappings",
        ) {
            Ok(body) => body,
            Err(unread) => return ControlsView::Unread(unread),
        };
        let Some(ResponseBody::Humanoid {
            mappings,
            controls,
            zones,
            standard_zones,
            landmarks,
            standard_landmarks,
        }) = body.as_deref()
        else {
            return ControlsView::Read(Box::new(self.controls_from(
                &[],
                &[],
                (&[], &[]),
                (&[], &[]),
            )));
        };
        ControlsView::Read(Box::new(self.controls_from(
            controls,
            mappings,
            (standard_zones, zones),
            (standard_landmarks, landmarks),
        )))
    }

    fn controls_from(
        &self,
        controls: &[StandardControlInfo],
        mappings: &[ControlMappingInfo],
        zones: (&[String], &[catchlight_editor_protocol::ZoneInfo]),
        landmarks: (&[String], &[catchlight_editor_protocol::LandmarkInfo]),
    ) -> Controls {
        let state = &self.panels.controls;
        let warned = Warned::of(self, Humanoid::KEY);
        let params = param_options(self);
        let inputs = self.inputs().controls;
        let grouped = group_controls(controls, mappings);
        let total = grouped.iter().map(|(_, e)| e.len()).sum();
        let groups: Vec<ControlGroup> = grouped
            .into_iter()
            .map(|(title, entries)| ControlGroup {
                title,
                cards: entries
                    .into_iter()
                    .filter(|e| !state.mapped_only || e.mapping.is_some())
                    .map(|e| card(&e, &params, inputs.get(e.name).copied(), &warned))
                    .collect(),
            })
            .filter(|g| !g.cards.is_empty())
            .collect();
        let entries = tree_entries(self);
        let (landmark_rows, landmark_part) = marks::landmarks(self, &entries, landmarks);
        Controls {
            mapped_only: state.mapped_only,
            mapped: mappings.len(),
            total,
            count: format!("{} of {total} mapped", mappings.len()),
            warnings: warned.list,
            empty: (state.mapped_only && groups.is_empty()).then_some(NOTHING_MAPPED),
            groups,
            params,
            zones: marks::zones(self, &entries, zones),
            landmarks: landmark_rows,
            landmark_part,
        }
    }

    pub fn set_controls_mapped_only(&mut self, mapped_only: bool) {
        self.panels_mut().controls.mapped_only = mapped_only;
    }
}

fn card(
    entry: &Entry<'_>,
    params: &[ParamOption],
    live: Option<f32>,
    warned: &Warned,
) -> ControlCard {
    let mapping = entry.mapping.map(|m| {
        let found = params.iter().find(|p| p.id == m.param);
        CardMapping {
            param: m.param.clone(),
            label: found.map_or_else(|| format!("{} (removed)", m.param), |p| p.name.clone()),
            removed: found.is_none(),
            stops: m.stops,
            travel: m
                .travel
                .zip(control(&m.control).and_then(|c| c.travel))
                .map(|(ends, travel)| CardTravel {
                    ends,
                    unit: match travel.unit {
                        TravelUnit::Degrees => "degrees",
                        TravelUnit::FaceHeights => "face heights",
                    },
                }),
        }
    });
    ControlCard {
        name: entry.name.to_owned(),
        standard: entry.standard,
        warnings: mapping.as_ref().map_or_default(|m| warned.on([&m.param])),
        slider_enabled: mapping.is_some(),
        mapping,
        live,
        slider: live.unwrap_or(0.0),
        range: (if entry.one_sided { 0.0 } else { -1.0 }, 1.0),
        live_text: live.map_or_else(|| "–".to_owned(), |v| format!("{v:.2}")),
        clear_live_label: format!("Clear {} live value", entry.name),
    }
}

impl Workbench {
    /// Maps `control` onto `param` with the stops the host derives, or with
    /// `None` unmaps it.
    pub fn choose_control_param(
        &mut self,
        session: SessionId,
        control: &str,
        param: Option<ParamId>,
    ) -> Result<Sent, Refusal> {
        match param {
            Some(param) => self.send_official(
                session,
                Resend::Map {
                    control: control.to_owned(),
                    param,
                    stops: None,
                    travel: None,
                },
            ),
            None => self
                .send(Command::HumanoidUnmap {
                    session,
                    control: control.to_owned(),
                })
                .map(|_| Sent::Done),
        }
    }

    /// Sets one of a mapped control's stops, by index into [`STOP_LABELS`].
    pub fn set_control_stop(
        &mut self,
        session: SessionId,
        control: &str,
        index: usize,
        value: f32,
    ) -> Result<Sent, Refusal> {
        let mapping = self.mapped_control(session, control)?;
        let mut stops = mapping.stops;
        let slot = stops.get_mut(index).ok_or_else(|| {
            Refusal::new(
                catchlight_editor_protocol::ErrorCode::BadRequest,
                format!("a control has {} stops", STOP_LABELS.len()),
            )
        })?;
        *slot = value;
        self.send_official(
            session,
            Resend::Map {
                control: control.to_owned(),
                param: mapping.param,
                stops: Some(stops),
                travel: None,
            },
        )
    }

    /// Says how far -1 (`index` 0) or +1 (`index` 1) of a mapped control moves
    /// the model, in the control's unit.
    pub fn set_control_travel(
        &mut self,
        session: SessionId,
        control: &str,
        index: usize,
        value: f32,
    ) -> Result<Sent, Refusal> {
        let mapping = self.mapped_control(session, control)?;
        let mut travel = mapping.travel;
        let slot = travel.as_mut().and_then(|t| t.get_mut(index));
        *slot.ok_or_else(|| {
            Refusal::new(
                catchlight_editor_protocol::ErrorCode::BadRequest,
                format!("{control} has no such travel"),
            )
        })? = value;
        self.send_official(
            session,
            Resend::Map {
                control: control.to_owned(),
                param: mapping.param,
                stops: Some(mapping.stops),
                travel,
            },
        )
    }

    fn mapped_control(
        &self,
        session: SessionId,
        control: &str,
    ) -> Result<ControlMappingInfo, Refusal> {
        self.replica(session)
            .and_then(|r| current_mapping(r, control))
            .ok_or_else(|| {
                Refusal::new(
                    catchlight_editor_protocol::ErrorCode::Edit,
                    format!("{control} is not mapped"),
                )
            })
    }
}

fn current_mapping(replica: &Replica, name: &str) -> Option<ControlMappingInfo> {
    let session = replica.session();
    match replica.query(&Command::HumanoidGet { session }).as_deref() {
        Ok(ResponseBody::Humanoid { mappings, .. }) => {
            mappings.iter().find(|m| m.control == name).cloned()
        }
        _ => None,
    }
}

/// The range a live value for `name` takes: the standard control's, or
/// -1..1 for a name outside the standard.
#[must_use]
pub fn control_range(name: &str) -> (f32, f32) {
    control(name).map_or((-1.0, 1.0), |c| (c.min(), c.max()))
}
