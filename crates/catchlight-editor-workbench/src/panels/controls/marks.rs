//! The zones and landmarks below the control cards, each marked from the
//! selection.

use catchlight_editor_protocol::{
    Command, LandmarkInfo, NodeId, NodeKind, ResponseBody, SessionId, ZoneInfo,
};

use crate::panels::official::{
    NodeChip, Resend, Sent, TreeEntry, capitalize, chip, no_session, tree_entries,
};
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

/// The standard zone that covers every part while it is unmarked.
const FULL_BODY: &str = "full_body";

pub const ZONES_HINT: &str = "A zone covers every part at or under its nodes, for a camera to \
                              frame. An unmarked full body is every part.";
pub const LANDMARKS_HINT: &str = "A landmark is a vertex of a part, so it moves with the art. \
                                  Select a part and type the vertex index to set one.";
/// Placeholders for the custom key fields.
pub const ZONES_HEADING: &str = "Zones";
pub const LANDMARKS_HEADING: &str = "Landmarks";
/// A zone row's button that marks it as the selection alone.
pub const USE_SELECTION: &str = "Use selection";
/// A zone row's button that adds the selection to it.
pub const ADD_TO_ZONE: &str = "Add";
/// A landmark row's button that pins it to the typed vertex.
pub const SET_LANDMARK: &str = "Set";
/// The placeholder of a landmark row's vertex field.
pub const VERTEX_PLACEHOLDER: &str = "vertex";
pub const ZONE_KEY_EXAMPLE: &str = "mystudio.tail";
pub const LANDMARK_KEY_EXAMPLE: &str = "mystudio.tail_tip";

/// `full_body` reads as "Full body".
fn name_label(name: &str) -> String {
    capitalize(&name.replace('_', " "))
}

fn key_label(name: &str, standard: bool) -> String {
    if standard {
        name_label(name)
    } else {
        name.to_owned()
    }
}

/// The keys to show: the standard ones, any other marked, then those added
/// here.
fn key_rows<'a>(
    standard: &'a [String],
    marked: impl Iterator<Item = &'a str>,
    added: &'a [String],
) -> Vec<&'a str> {
    let mut keys: Vec<&str> = Vec::new();
    for key in standard
        .iter()
        .map(String::as_str)
        .chain(marked)
        .chain(added.iter().map(String::as_str))
    {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneRow {
    pub key: String,
    pub label: String,
    pub standard: bool,
    /// Empty while unmarked.
    pub nodes: Vec<NodeChip>,
    pub marked: bool,
    /// Shown in place of the nodes while unmarked.
    pub unmarked_text: &'static str,
    /// "Use selection": a node is selected.
    pub can_use_selection: bool,
    /// Its tooltip.
    pub use_selection_hint: String,
    /// "Add": a node is selected that the marked zone lacks.
    pub can_add: bool,
    /// The tooltip of "Add".
    pub add_hint: String,
    pub can_clear: bool,
    /// The label of the button that clears it.
    pub clear_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandmarkRow {
    pub key: String,
    pub label: String,
    pub standard: bool,
    pub pin: LandmarkPin,
    pub can_clear: bool,
    /// The label of the button that clears it.
    pub clear_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LandmarkPin {
    NotMarked,
    /// Marked, but the slot it was pinned to is gone.
    SlotRemoved,
    Pinned {
        part: NodeChip,
        /// `None` while the slot is unfilled.
        vertex: Option<u32>,
        /// The slot's Id, for a tooltip.
        slot: String,
    },
}

impl LandmarkPin {
    /// As the row shows it beside the part.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::NotMarked => "Not marked".to_owned(),
            Self::SlotRemoved => "Slot removed".to_owned(),
            Self::Pinned {
                vertex: Some(v), ..
            } => format!("vertex {v}"),
            Self::Pinned { vertex: None, .. } => "slot empty".to_owned(),
        }
    }
}

/// The selected part a landmark is set on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandmarkPart {
    pub node: NodeId,
    pub name: String,
    pub vertices: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VertexProblem {
    #[error("Select a part to pin it to")]
    NoPart,
    #[error("Type a vertex index from 0 to {last}")]
    OutOfRange { last: i64 },
}

impl LandmarkPart {
    /// The vertex index typed beside a landmark, if this part has it.
    pub fn vertex(&self, typed: &str) -> Result<u32, VertexProblem> {
        typed
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|v| *v < self.vertices)
            .ok_or_else(|| VertexProblem::OutOfRange {
                last: i64::from(self.vertices) - 1,
            })
    }

    /// The Set button's tooltip for what is typed.
    #[must_use]
    pub fn set_hint(&self, label: &str, typed: &str) -> String {
        match self.vertex(typed) {
            Ok(v) => format!("Pin {label} to vertex {v} of {}", self.name),
            Err(problem) => problem.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AddKeyProblem {
    #[error("Type a key")]
    Empty,
    #[error("That key is already listed")]
    Listed,
}

pub(super) fn zones(
    replica: &Replica,
    entries: &[TreeEntry],
    (standard, zones): (&[String], &[ZoneInfo]),
) -> Vec<ZoneRow> {
    let added = &replica.panels.controls.added_zones;
    let selected = replica.selection();
    let pick = selected.and_then(|s| entries.iter().find(|e| &e.id == s));
    key_rows(standard, zones.iter().map(|z| z.zone.as_str()), added)
        .into_iter()
        .map(|key| {
            let is_standard = standard.iter().any(|s| s == key);
            let label = key_label(key, is_standard);
            let nodes = zones.iter().find(|z| z.zone == key).map(|z| &z.nodes);
            ZoneRow {
                key: key.to_owned(),
                standard: is_standard,
                nodes: nodes
                    .into_iter()
                    .flatten()
                    .map(|n| chip(entries, n, selected))
                    .collect(),
                marked: nodes.is_some(),
                unmarked_text: if key == FULL_BODY {
                    "Every part"
                } else {
                    "Not marked"
                },
                can_use_selection: pick.is_some(),
                use_selection_hint: pick.map_or_else(
                    || "Select a node to mark it".to_owned(),
                    |p| format!("Mark {label} as {}", p.name),
                ),
                can_add: pick.is_some_and(|p| nodes.is_some_and(|n| !n.contains(&p.id))),
                can_clear: nodes.is_some() || added.iter().any(|a| a == key),
                add_hint: format!("Add the selected node to {label}"),
                clear_label: format!("Clear {label}"),
                label,
            }
        })
        .collect()
}

pub(super) fn landmarks(
    replica: &Replica,
    entries: &[TreeEntry],
    (standard, landmarks): (&[String], &[LandmarkInfo]),
) -> (Vec<LandmarkRow>, Option<LandmarkPart>) {
    let added = &replica.panels.controls.added_landmarks;
    let selected = replica.selection();
    let rows = key_rows(
        standard,
        landmarks.iter().map(|l| l.landmark.as_str()),
        added,
    )
    .into_iter()
    .map(|key| {
        let is_standard = standard.iter().any(|s| s == key);
        let mark = landmarks.iter().find(|l| l.landmark == key);
        let label = key_label(key, is_standard);
        LandmarkRow {
            key: key.to_owned(),
            clear_label: format!("Clear {label}"),
            label,
            standard: is_standard,
            pin: match mark {
                None => LandmarkPin::NotMarked,
                Some(LandmarkInfo { slot: None, .. }) => LandmarkPin::SlotRemoved,
                Some(LandmarkInfo {
                    slot: Some(slot), ..
                }) => LandmarkPin::Pinned {
                    part: chip(entries, &slot.part, selected),
                    vertex: slot.vertex,
                    slot: slot.slot.to_string(),
                },
            },
            can_clear: mark.is_some() || added.iter().any(|a| a == key),
        }
    })
    .collect();
    (rows, selected_part(replica, entries))
}

fn selected_part(replica: &Replica, entries: &[TreeEntry]) -> Option<LandmarkPart> {
    let node = replica.selection()?;
    let entry = entries
        .iter()
        .find(|e| &e.id == node && e.kind == NodeKind::Part)?;
    let session = replica.session();
    let vertices = match replica
        .query(&Command::NodeInfo {
            session,
            node: node.clone(),
        })
        .as_deref()
    {
        Ok(ResponseBody::NodeInfo { node }) => node.vertex_count.unwrap_or(0),
        _ => 0,
    };
    Some(LandmarkPart {
        node: node.clone(),
        name: entry.name.clone(),
        vertices,
    })
}

/// Which of the two lists of keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    Zone,
    Landmark,
}

impl MarkKind {
    /// The label of the button that adds a row for a typed key.
    #[must_use]
    pub const fn add_label(self) -> &'static str {
        match self {
            Self::Zone => "Add zone",
            Self::Landmark => "Add landmark",
        }
    }
}

impl Replica {
    /// Adds a row for a key of the person's own; nothing is marked, or
    /// checked, until the row is set.
    pub fn add_mark_row(&mut self, kind: MarkKind, typed: &str) -> Result<(), AddKeyProblem> {
        let key = typed.trim();
        if key.is_empty() {
            return Err(AddKeyProblem::Empty);
        }
        let listed = match self.controls() {
            super::ControlsView::Read(controls) => match kind {
                MarkKind::Zone => controls.zones.iter().any(|z| z.key == key),
                MarkKind::Landmark => controls.landmarks.iter().any(|l| l.key == key),
            },
            super::ControlsView::Unread(_) => false,
        };
        if listed {
            return Err(AddKeyProblem::Listed);
        }
        let state = &mut self.panels_mut().controls;
        match kind {
            MarkKind::Zone => state.added_zones.push(key.to_owned()),
            MarkKind::Landmark => state.added_landmarks.push(key.to_owned()),
        }
        Ok(())
    }

    fn drop_mark_row(&mut self, kind: MarkKind, key: &str) {
        let state = &mut self.panels_mut().controls;
        let added = match kind {
            MarkKind::Zone => &mut state.added_zones,
            MarkKind::Landmark => &mut state.added_landmarks,
        };
        added.retain(|k| k != key);
    }
}

impl Workbench {
    /// "Use selection" with `extend` false marks the zone as the selected
    /// node alone; "Add" with `extend` true adds it to the zone's nodes.
    pub fn mark_zone_with_selection(
        &mut self,
        session: SessionId,
        zone: &str,
        extend: bool,
    ) -> Result<Sent, Refusal> {
        let replica = self.replica(session).ok_or_else(|| no_session(session))?;
        let row = zone_row(replica, zone);
        let pick = replica.selection().cloned();
        let (Some(row), Some(pick)) = (row, pick) else {
            return Err(Refusal::new(
                catchlight_editor_protocol::ErrorCode::BadRequest,
                "select a node to mark it",
            ));
        };
        let nodes = if extend {
            if !row.can_add {
                return Err(Refusal::new(
                    catchlight_editor_protocol::ErrorCode::BadRequest,
                    format!("{} already has that node, or is not marked", row.label),
                ));
            }
            row.nodes
                .into_iter()
                .map(|c| c.node)
                .chain(std::iter::once(pick))
                .collect()
        } else {
            vec![pick]
        };
        self.send_official(
            session,
            Resend::Zone {
                zone: zone.to_owned(),
                nodes,
            },
        )
    }

    /// Unmarks the zone if marked, and drops its row if it was added here.
    pub fn clear_zone(&mut self, session: SessionId, zone: &str) -> Result<(), Refusal> {
        let replica = self
            .replica_mut(session)
            .ok_or_else(|| no_session(session))?;
        let marked = zone_row(replica, zone).is_some_and(|r| r.marked);
        replica.drop_mark_row(MarkKind::Zone, zone);
        if marked {
            self.send(Command::HumanoidUnmarkZone {
                session,
                zone: zone.to_owned(),
            })?;
        }
        Ok(())
    }

    /// Pins the landmark to `vertex` of the selected part.
    pub fn mark_landmark(
        &mut self,
        session: SessionId,
        landmark: &str,
        vertex: u32,
    ) -> Result<Sent, Refusal> {
        let replica = self.replica(session).ok_or_else(|| no_session(session))?;
        let entries = tree_entries(replica);
        let part = selected_part(replica, &entries).ok_or_else(|| {
            Refusal::new(
                catchlight_editor_protocol::ErrorCode::BadRequest,
                VertexProblem::NoPart.to_string(),
            )
        })?;
        self.send_official(
            session,
            Resend::Landmark {
                landmark: landmark.to_owned(),
                part: part.node,
                vertex,
            },
        )
    }

    /// Unpins the landmark if marked, and drops its row if it was added here.
    pub fn clear_landmark(&mut self, session: SessionId, landmark: &str) -> Result<(), Refusal> {
        let replica = self
            .replica_mut(session)
            .ok_or_else(|| no_session(session))?;
        let marked = match replica.controls() {
            super::ControlsView::Read(c) => c
                .landmarks
                .iter()
                .any(|l| l.key == landmark && l.pin != LandmarkPin::NotMarked),
            super::ControlsView::Unread(_) => false,
        };
        replica.drop_mark_row(MarkKind::Landmark, landmark);
        if marked {
            self.send(Command::HumanoidUnmarkLandmark {
                session,
                landmark: landmark.to_owned(),
            })?;
        }
        Ok(())
    }
}

fn zone_row(replica: &Replica, zone: &str) -> Option<ZoneRow> {
    match replica.controls() {
        super::ControlsView::Read(c) => c.zones.into_iter().find(|z| z.key == zone),
        super::ControlsView::Unread(_) => None,
    }
}
