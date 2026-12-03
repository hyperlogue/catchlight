//! A part's vertex slots (`SlotsPanel` in `model-panels.tsx`).

use catchlight_editor_protocol::{
    Command, NodeId, NodeInfo, ResponseBody, ReviewTarget, SessionId, SlotClearArgs,
    SlotDeleteArgs, SlotFillArgs, SlotId, SlotInfo,
};

use super::NumberRule;
use super::node_info;
use crate::panels::review::{CommentButton, ReviewBadge, ReviewMarks};
use crate::panels::structure::arranging_base;
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

pub const SLOTS_HINT: &str = "Give a vertex an Id so welds and motion responses can refer to it.";

#[derive(Debug, Clone, PartialEq)]
pub struct SlotsView {
    pub rows: Vec<SlotRow>,
    /// Closed until opened.
    pub open_by_default: bool,
    pub hint: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SlotRow {
    pub slot: SlotId,
    /// "neck vertex", the vertex field's label.
    pub vertex_label: String,
    /// "Clear neck".
    pub clear_label: String,
    /// "Delete neck".
    pub delete_label: String,
    /// `None` while unfilled.
    pub vertex: Option<u32>,
    /// What the vertex field shows: the vertex, or 0 while unfilled.
    pub shown: u32,
    /// Vertices `0..=` the part's last.
    pub rule: NumberRule,
    /// An unfilled slot offers "Fill", enabled while the part has
    /// vertices; a filled one offers "Clear".
    pub can_fill: Option<bool>,
    /// The open review threads about the slot.
    pub review: Option<ReviewBadge>,
    pub comment: CommentButton,
}

/// `slot_list` at the replica's revision.
pub fn slots_of(replica: &Replica, node: &NodeId) -> Vec<SlotInfo> {
    match replica
        .query(&Command::Slots {
            session: replica.session(),
            node: node.clone(),
        })
        .as_deref()
    {
        Ok(ResponseBody::Slots { slots }) => slots.clone(),
        _ => Vec::new(),
    }
}

/// The vertex field's limits for a part with `vertices`.
#[expect(
    clippy::cast_precision_loss,
    reason = "a vertex index is far below 2^24"
)]
const fn vertex_rule(vertices: u32) -> NumberRule {
    NumberRule::whole(0.0, vertices.saturating_sub(1) as f32)
}

impl Replica {
    pub(super) fn slots_view(&self, info: &NodeInfo) -> SlotsView {
        let vertices = info.vertex_count.unwrap_or(0);
        let marks = self.review_marks();
        let rows = slots_of(self, &info.id)
            .into_iter()
            .map(|slot| {
                let target = ReviewTarget::Slot {
                    node: info.id.clone(),
                    slot: slot.id.clone(),
                };
                let label = slot.id.to_string();
                SlotRow {
                    vertex_label: format!("{label} vertex"),
                    clear_label: format!("Clear {label}"),
                    delete_label: format!("Delete {label}"),
                    shown: slot.vertex.unwrap_or(0),
                    can_fill: slot.vertex.is_none().then_some(vertices > 0),
                    vertex: slot.vertex,
                    rule: vertex_rule(vertices),
                    review: marks.badge(&target, &label),
                    comment: ReviewMarks::comment(target, &label),
                    slot: slot.id,
                }
            })
            .collect();
        SlotsView {
            rows,
            open_by_default: false,
            hint: SLOTS_HINT,
        }
    }
}

impl Workbench {
    pub fn add_slot(&mut self, session: SessionId, node: NodeId) -> Result<(), Refusal> {
        arranging_base(self, session)?;
        self.send(Command::SlotAdd {
            session,
            node,
            slot: None,
        })
        .map(drop)
    }

    /// Commits the vertex field's text; no edit by its rule sends nothing.
    pub fn commit_slot_vertex(
        &mut self,
        session: SessionId,
        node: NodeId,
        slot: SlotId,
        text: &str,
    ) -> Result<(), Refusal> {
        let replica = arranging_base(self, session)?;
        let vertices = node_info(replica, &node)
            .and_then(|info| info.vertex_count)
            .unwrap_or(0);
        let Some(row) = slots_of(replica, &node).into_iter().find(|s| s.id == slot) else {
            return Ok(());
        };
        #[expect(
            clippy::cast_precision_loss,
            reason = "a vertex index is far below 2^24"
        )]
        let shown = row.vertex.unwrap_or(0) as f32;
        let Some(vertex) = vertex_rule(vertices).accept(text, shown) else {
            return Ok(());
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the rule admits only whole numbers from 0"
        )]
        let vertex = vertex as u32;
        self.fill_slot(session, node, slot, vertex)
    }

    /// "Fill" puts an unfilled slot on vertex 0.
    pub fn fill_slot(
        &mut self,
        session: SessionId,
        node: NodeId,
        slot: SlotId,
        vertex: u32,
    ) -> Result<(), Refusal> {
        arranging_base(self, session)?;
        self.send(Command::SlotFill {
            session,
            edit: SlotFillArgs { node, slot, vertex },
        })
        .map(drop)
    }

    pub fn clear_slot(
        &mut self,
        session: SessionId,
        node: NodeId,
        slot: SlotId,
    ) -> Result<(), Refusal> {
        arranging_base(self, session)?;
        self.send(Command::SlotClear {
            session,
            edit: SlotClearArgs { node, slot },
        })
        .map(drop)
    }

    pub fn delete_slot(
        &mut self,
        session: SessionId,
        node: NodeId,
        slot: SlotId,
    ) -> Result<(), Refusal> {
        arranging_base(self, session)?;
        self.send(Command::SlotDelete {
            session,
            edit: SlotDeleteArgs { node, slot },
        })
        .map(drop)
    }
}
