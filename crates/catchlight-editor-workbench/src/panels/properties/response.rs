//! A motion response's settings (`MotionResponsePanel` in `rigging.tsx`).

use std::collections::HashSet;

use catchlight_editor_protocol::{
    Command, MotionResponse, NodeId, NodeInfo, NodeKind, ParamId, ResponseInput, ResponseSource,
    SessionId, SlotId,
};

use super::{NumberRule, node_info, slots::slots_of};
use crate::panels::params::params_of;
use crate::panels::structure::{arranging_base, flatten, root_of, tree_of};
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

/// Period, damping ratio and reference length stay positive.
const POSITIVE: NumberRule = NumberRule::at_least(0.001);

/// A new input's gain, and a slot source's starting angle (degrees) and
/// reference length (`rigging.tsx`).
const NEW_GAIN: f32 = 1.0;
const NEW_SLOT_ANGLE_DEG: f32 = 0.0;
const NEW_SLOT_REFERENCE_LENGTH: f32 = 100.0;

pub const NO_OUTPUT_LABEL: &str = "No art output";

/// What an input listens to, as its select tells sources apart: a slot
/// source's angle and length are not part of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SourceKey {
    Parent,
    Param(ParamId),
    Slot(NodeId, SlotId),
}

impl SourceKey {
    #[must_use]
    pub fn of(source: &ResponseSource) -> Self {
        match source {
            ResponseSource::Parent => Self::Parent,
            ResponseSource::PoseParam { param } => Self::Param(param.clone()),
            ResponseSource::PartSlot { part, slot, .. } => Self::Slot(part.clone(), slot.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceChoice {
    pub key: SourceKey,
    /// "Parent response", a param's name, or "Part / slot".
    pub label: String,
    /// What choosing it puts in an input.
    pub source: ResponseSource,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResponseView {
    /// Seconds.
    pub period_s: f32,
    pub damping_ratio: f32,
    pub rule: NumberRule,
    pub output: Option<ParamId>,
    /// The output select: "No art output", then the params it may drive.
    pub outputs: Vec<(Option<ParamId>, String)>,
    pub inputs: Vec<ResponseInputView>,
    /// For each input's select and for "Add input…".
    pub choices: Vec<SourceChoice>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResponseInputView {
    pub source: SourceKey,
    /// The source's place in [`ResponseView::choices`].
    pub chosen: Option<usize>,
    /// "Input 1 gain".
    pub gain_label: String,
    pub gain: f32,
    /// A slot source's projection angle, in degrees, and reference length.
    pub slot: Option<(f32, f32)>,
}

/// Which number of a response is being committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseNumber {
    Period,
    DampingRatio,
    Gain(usize),
    /// Degrees.
    Angle(usize),
    ReferenceLength(usize),
}

impl Replica {
    fn response_choices(
        &self,
        info: &NodeInfo,
    ) -> (Vec<SourceChoice>, Vec<(Option<ParamId>, String)>) {
        let nodes: Vec<(NodeId, String, NodeKind)> = tree_of(self)
            .and_then(|tree| {
                root_of(&tree).map(|root| {
                    flatten(root)
                        .into_iter()
                        .map(|n| (n.id.clone(), n.name.clone(), n.kind))
                        .collect()
                })
            })
            .unwrap_or_default();
        let mut pose_inputs = HashSet::new();
        for (id, _, kind) in &nodes {
            if *kind != NodeKind::MotionResponse {
                continue;
            }
            let Some(driver) = node_info(self, id).and_then(|i| i.motion_response) else {
                continue;
            };
            for input in driver.inputs {
                if let ResponseSource::PoseParam { param } = input.source {
                    pose_inputs.insert(param);
                }
            }
        }
        let params = params_of(self);
        let mut choices = Vec::new();
        if info
            .parent
            .as_ref()
            .and_then(|parent| node_info(self, parent))
            .is_some_and(|parent| parent.motion_response.is_some())
        {
            choices.push(SourceChoice {
                key: SourceKey::Parent,
                label: "Parent response".to_owned(),
                source: ResponseSource::Parent,
            });
        }
        for param in params.iter().filter(|p| p.driven_by.is_none()) {
            choices.push(SourceChoice {
                key: SourceKey::Param(param.id.clone()),
                label: param.name.clone(),
                source: ResponseSource::PoseParam {
                    param: param.id.clone(),
                },
            });
        }
        for (part, name, _) in nodes.iter().filter(|(_, _, kind)| *kind == NodeKind::Part) {
            for slot in slots_of(self, part) {
                choices.push(SourceChoice {
                    key: SourceKey::Slot(part.clone(), slot.id.clone()),
                    label: format!("{name} / {}", slot.id),
                    source: ResponseSource::PartSlot {
                        part: part.clone(),
                        slot: slot.id,
                        angle_deg: NEW_SLOT_ANGLE_DEG,
                        reference_length: NEW_SLOT_REFERENCE_LENGTH,
                    },
                });
            }
        }
        // A response may drive a param that rests at zero, that no response
        // reads as a pose input, and that no other response drives.
        let outputs = std::iter::once((None, NO_OUTPUT_LABEL.to_owned()))
            .chain(
                params
                    .iter()
                    .filter(|p| p.default == 0.0 && !pose_inputs.contains(&p.id))
                    .filter(|p| p.driven_by.as_ref().is_none_or(|owner| owner == &info.id))
                    .map(|p| (Some(p.id.clone()), p.name.clone())),
            )
            .collect();
        (choices, outputs)
    }

    pub(super) fn response_view(&self, info: &NodeInfo) -> Option<ResponseView> {
        let response = info.motion_response.as_ref()?;
        let (choices, outputs) = self.response_choices(info);
        Some(ResponseView {
            period_s: response.period_s,
            damping_ratio: response.damping_ratio,
            rule: POSITIVE,
            output: response.output_param.clone(),
            outputs,
            inputs: response
                .inputs
                .iter()
                .zip(1..)
                .map(|(input, number)| ResponseInputView {
                    chosen: choices
                        .iter()
                        .position(|choice| choice.key == SourceKey::of(&input.source)),
                    gain_label: format!("Input {number} gain"),
                    source: SourceKey::of(&input.source),
                    gain: input.gain,
                    slot: match input.source {
                        ResponseSource::PartSlot {
                            angle_deg,
                            reference_length,
                            ..
                        } => Some((angle_deg, reference_length)),
                        _ => None,
                    },
                })
                .collect(),
            choices,
        })
    }
}

impl ResponseNumber {
    /// The rule and current value, and the response with `value` in place.
    fn apply(self, response: &MotionResponse, text: &str) -> Option<MotionResponse> {
        let mut next = response.clone();
        let (rule, slot): (NumberRule, &mut f32) = match self {
            Self::Period => (POSITIVE, &mut next.period_s),
            Self::DampingRatio => (POSITIVE, &mut next.damping_ratio),
            Self::Gain(i) => (NumberRule::ANY, &mut next.inputs.get_mut(i)?.gain),
            Self::Angle(i) => match &mut next.inputs.get_mut(i)?.source {
                ResponseSource::PartSlot { angle_deg, .. } => (NumberRule::ANY, angle_deg),
                _ => return None,
            },
            Self::ReferenceLength(i) => match &mut next.inputs.get_mut(i)?.source {
                ResponseSource::PartSlot {
                    reference_length, ..
                } => (POSITIVE, reference_length),
                _ => return None,
            },
        };
        *slot = rule.accept(text, *slot)?;
        Some(next)
    }
}

impl Workbench {
    fn motion_response_of(
        &self,
        session: SessionId,
        node: &NodeId,
    ) -> Result<(Option<MotionResponse>, Vec<SourceChoice>), Refusal> {
        let replica = arranging_base(self, session)?;
        let Some(info) = node_info(replica, node) else {
            return Ok((None, Vec::new()));
        };
        let choices = replica.response_choices(&info).0;
        Ok((info.motion_response, choices))
    }

    fn send_motion_response(
        &mut self,
        session: SessionId,
        node: NodeId,
        response: MotionResponse,
    ) -> Result<(), Refusal> {
        self.send(Command::MotionResponseSet {
            session,
            node,
            response,
        })
        .map(drop)
    }

    /// Commits one of a response's number fields; no edit by its rule sends
    /// nothing.
    pub fn commit_response_number(
        &mut self,
        session: SessionId,
        node: NodeId,
        field: ResponseNumber,
        text: &str,
    ) -> Result<(), Refusal> {
        let (Some(response), _) = self.motion_response_of(session, &node)? else {
            return Ok(());
        };
        match field.apply(&response, text) {
            Some(next) => self.send_motion_response(session, node, next),
            None => Ok(()),
        }
    }

    pub fn set_response_output(
        &mut self,
        session: SessionId,
        node: NodeId,
        output: Option<ParamId>,
    ) -> Result<(), Refusal> {
        let (Some(mut response), _) = self.motion_response_of(session, &node)? else {
            return Ok(());
        };
        if response.output_param == output {
            return Ok(());
        }
        response.output_param = output;
        self.send_motion_response(session, node, response)
    }

    /// Points input `index` at another source, as the choice describes it.
    pub fn set_response_source(
        &mut self,
        session: SessionId,
        node: NodeId,
        index: usize,
        key: &SourceKey,
    ) -> Result<(), Refusal> {
        let (Some(mut response), choices) = self.motion_response_of(session, &node)? else {
            return Ok(());
        };
        let Some(choice) = choices.into_iter().find(|c| &c.key == key) else {
            return Ok(());
        };
        let Some(input) = response.inputs.get_mut(index) else {
            return Ok(());
        };
        input.source = choice.source;
        self.send_motion_response(session, node, response)
    }

    pub fn add_response_input(
        &mut self,
        session: SessionId,
        node: NodeId,
        key: &SourceKey,
    ) -> Result<(), Refusal> {
        let (Some(mut response), choices) = self.motion_response_of(session, &node)? else {
            return Ok(());
        };
        let Some(choice) = choices.into_iter().find(|c| &c.key == key) else {
            return Ok(());
        };
        response.inputs.push(ResponseInput {
            source: choice.source,
            gain: NEW_GAIN,
        });
        self.send_motion_response(session, node, response)
    }

    pub fn remove_response_input(
        &mut self,
        session: SessionId,
        node: NodeId,
        index: usize,
    ) -> Result<(), Refusal> {
        let (Some(mut response), _) = self.motion_response_of(session, &node)? else {
            return Ok(());
        };
        if index >= response.inputs.len() {
            return Ok(());
        }
        response.inputs.remove(index);
        self.send_motion_response(session, node, response)
    }
}
