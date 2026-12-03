//! Welds ("Connections"): each pair of welded parts with its slot pairs'
//! weights, and connecting two parts.

use catchlight_editor_protocol::{
    Command, EditOp, ErrorCode, NodeId, NodeKind, ResponseBody, SessionId, SlotId, SlotPair,
    WeldDeleteArgs, WeldInfo, WeldSetArgs,
};

use crate::panels::official::{EmptyState, TreeEntry, no_session, tree_entries};
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

/// A weld weight's field moves in steps of this, over 0..1.
pub const WELD_WEIGHT_STEP: f32 = 0.05;
/// A new pair meets halfway.
pub const DEFAULT_PAIR_WEIGHT: f32 = 0.5;

pub const CONNECTIONS_HEADING: &str = "Connections";
pub const CONNECT_PARTS: &str = "Connect parts";
pub const REMOVE_WELD: &str = "Remove weld";
/// The title of the dialog that connects two parts.
pub const CONNECT_TITLE: &str = "Connect two parts";
pub const FIRST_PART: &str = "First part";
pub const SECOND_PART: &str = "Second part";
/// A slot's choice for no pair.
pub const NOT_PAIRED: &str = "Not paired";
pub const CREATE_WELD: &str = "Create weld";

const NO_WELDS: EmptyState = EmptyState {
    icon: "link",
    title: "No connected parts",
    text: "Weld pairs of slots to keep a join closed as the artwork deforms.",
};

const CONNECT_HINT: &str =
    "Choose the parts, then pair their named slots. A weight of 0.5 meets halfway.";
const NEED_SLOTS: &str = "Both parts need slots. Add them in the properties panel first.";

/// The two parts being connected and the slot pairs chosen so far.
#[derive(Debug, Clone, PartialEq)]
pub struct Connecting {
    a: NodeId,
    b: NodeId,
    pairs: Vec<SlotPair>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Welds {
    pub rows: Vec<WeldRow>,
    /// While no parts are welded.
    pub empty: Option<EmptyState>,
    /// "Connect parts": the model has two parts.
    pub can_connect: bool,
    /// The connect dialog, when open.
    pub connecting: Option<ConnectView>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WeldRow {
    pub a: NodeId,
    pub b: NodeId,
    /// As in "Arm ↔ Torso".
    pub title: String,
    pub pairs: Vec<PairRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PairRow {
    pub a: SlotId,
    pub b: SlotId,
    /// As in "slot-1 → slot-2".
    pub label: String,
    pub weight: f32,
    /// The label of its weight field.
    pub weight_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartOption {
    pub id: NodeId,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectView {
    pub hint: &'static str,
    pub a: NodeId,
    pub b: NodeId,
    /// The first part's choices: every part.
    pub parts: Vec<PartOption>,
    /// The second part's choices: every part but the first.
    pub second: Vec<PartOption>,
    /// One per slot of the first part.
    pub left: Vec<PairChoice>,
    /// When either part has no slot.
    pub warning: Option<&'static str>,
    pub can_create: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairChoice {
    pub slot: SlotId,
    /// `None` reads "Not paired".
    pub paired: Option<SlotId>,
    /// The second part's slots no other pair has taken.
    pub options: Vec<SlotId>,
}

fn parts(entries: &[TreeEntry]) -> Vec<PartOption> {
    entries
        .iter()
        .filter(|e| e.kind == NodeKind::Part)
        .map(|e| PartOption {
            id: e.id.clone(),
            name: e.name.clone(),
        })
        .collect()
}

fn name(parts: &[PartOption], id: &NodeId) -> String {
    parts
        .iter()
        .find(|p| &p.id == id)
        .map_or_else(|| id.to_string(), |p| p.name.clone())
}

fn welds(replica: &Replica) -> Vec<WeldInfo> {
    let session = replica.session();
    match replica.query(&Command::Welds { session }).as_deref() {
        Ok(ResponseBody::Welds { welds }) => welds.clone(),
        _ => Vec::new(),
    }
}

fn slots(replica: &Replica, node: &NodeId) -> Vec<SlotId> {
    let session = replica.session();
    match replica
        .query(&Command::Slots {
            session,
            node: node.clone(),
        })
        .as_deref()
    {
        Ok(ResponseBody::Slots { slots }) => slots.iter().map(|s| s.id.clone()).collect(),
        _ => Vec::new(),
    }
}

pub(super) fn view(replica: &Replica) -> Welds {
    let parts = parts(&tree_entries(replica));
    let welds = welds(replica);
    Welds {
        empty: welds.is_empty().then_some(NO_WELDS),
        rows: welds
            .into_iter()
            .map(|w| WeldRow {
                title: format!("{} ↔ {}", name(&parts, &w.a), name(&parts, &w.b)),
                pairs: w
                    .pairs
                    .into_iter()
                    .map(|p| PairRow {
                        label: format!("{} → {}", p.a, p.b),
                        weight_label: format!("{} weld weight", p.a),
                        a: p.a,
                        b: p.b,
                        weight: p.weight,
                    })
                    .collect(),
                a: w.a,
                b: w.b,
            })
            .collect(),
        can_connect: parts.len() >= 2,
        connecting: replica
            .panels
            .model
            .connecting
            .as_ref()
            .map(|c| connect_view(replica, c, &parts)),
    }
}

fn connect_view(replica: &Replica, connecting: &Connecting, parts: &[PartOption]) -> ConnectView {
    let left = slots(replica, &connecting.a);
    let right = slots(replica, &connecting.b);
    ConnectView {
        hint: CONNECT_HINT,
        a: connecting.a.clone(),
        b: connecting.b.clone(),
        parts: parts.to_vec(),
        second: parts
            .iter()
            .filter(|p| p.id != connecting.a)
            .cloned()
            .collect(),
        warning: (left.is_empty() || right.is_empty()).then_some(NEED_SLOTS),
        left: left
            .iter()
            .map(|slot| PairChoice {
                slot: slot.clone(),
                paired: connecting
                    .pairs
                    .iter()
                    .find(|p| &p.a == slot)
                    .map(|p| p.b.clone()),
                options: right
                    .iter()
                    .filter(|r| !connecting.pairs.iter().any(|p| &p.b == *r && &p.a != slot))
                    .cloned()
                    .collect(),
            })
            .collect(),
        can_create: connecting.a != connecting.b && !connecting.pairs.is_empty(),
    }
}

fn not_connecting() -> Refusal {
    Refusal::new(ErrorCode::BadRequest, "no parts are being connected")
}

impl Replica {
    /// Opens "Connect two parts" with the first two parts chosen. `false`
    /// when the model has fewer than two.
    pub fn start_connecting(&mut self) -> bool {
        let parts = parts(&tree_entries(self));
        let [a, b, ..] = &parts[..] else {
            return false;
        };
        self.panels_mut().model.connecting = Some(Connecting {
            a: a.id.clone(),
            b: b.id.clone(),
            pairs: Vec::new(),
        });
        true
    }

    pub fn cancel_connecting(&mut self) {
        self.panels_mut().model.connecting = None;
    }

    /// Chooses the first part; choosing the second swaps them. The pairs
    /// start over.
    pub fn connect_first(&mut self, part: NodeId) -> Result<(), Refusal> {
        let connecting = self
            .panels_mut()
            .model
            .connecting
            .as_mut()
            .ok_or_else(not_connecting)?;
        if part == connecting.b {
            connecting.b = connecting.a.clone();
        }
        connecting.a = part;
        connecting.pairs.clear();
        Ok(())
    }

    /// Chooses the second part. The pairs start over.
    pub fn connect_second(&mut self, part: NodeId) -> Result<(), Refusal> {
        let connecting = self
            .panels_mut()
            .model
            .connecting
            .as_mut()
            .ok_or_else(not_connecting)?;
        connecting.b = part;
        connecting.pairs.clear();
        Ok(())
    }

    /// Pairs a slot of the first part with one of the second at
    /// [`DEFAULT_PAIR_WEIGHT`], or with `None` unpairs it.
    pub fn connect_pair(&mut self, slot: SlotId, to: Option<SlotId>) -> Result<(), Refusal> {
        let connecting = self
            .panels_mut()
            .model
            .connecting
            .as_mut()
            .ok_or_else(not_connecting)?;
        connecting.pairs.retain(|p| p.a != slot);
        if let Some(b) = to {
            connecting.pairs.push(SlotPair {
                a: slot,
                b,
                weight: DEFAULT_PAIR_WEIGHT,
            });
        }
        Ok(())
    }
}

impl Workbench {
    /// Welds the chosen parts by the chosen pairs and closes the dialog.
    pub fn create_weld(&mut self, session: SessionId) -> Result<(), Refusal> {
        let replica = self.replica(session).ok_or_else(|| no_session(session))?;
        let connecting = replica
            .panels
            .model
            .connecting
            .clone()
            .ok_or_else(not_connecting)?;
        if connecting.a == connecting.b || connecting.pairs.is_empty() {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "choose two parts and pair at least one slot",
            ));
        }
        self.send(Command::WeldSet {
            session,
            edit: WeldSetArgs {
                a: connecting.a,
                b: connecting.b,
                pairs: connecting.pairs,
            },
        })?;
        if let Some(replica) = self.replica_mut(session) {
            replica.cancel_connecting();
        }
        Ok(())
    }

    /// Sets the weight of the pair whose first slot is `slot`, as one edit.
    pub fn set_weld_weight(
        &mut self,
        session: SessionId,
        a: &NodeId,
        b: &NodeId,
        slot: &SlotId,
        weight: f32,
    ) -> Result<(), Refusal> {
        let replica = self.replica(session).ok_or_else(|| no_session(session))?;
        let weld = welds(replica)
            .into_iter()
            .find(|w| &w.a == a && &w.b == b)
            .ok_or_else(|| Refusal::new(ErrorCode::Edit, "those parts are not welded"))?;
        let weight = weight.clamp(0.0, 1.0);
        let pairs = weld
            .pairs
            .into_iter()
            .map(|p| {
                if &p.a == slot {
                    SlotPair { weight, ..p }
                } else {
                    p
                }
            })
            .collect();
        let batch = replica.batch(vec![EditOp::WeldSet {
            edit: WeldSetArgs {
                a: a.clone(),
                b: b.clone(),
                pairs,
            },
        }]);
        self.send(batch).map(drop)
    }

    pub fn remove_weld(
        &mut self,
        session: SessionId,
        a: &NodeId,
        b: &NodeId,
    ) -> Result<(), Refusal> {
        self.send(Command::WeldDelete {
            session,
            edit: WeldDeleteArgs {
                a: a.clone(),
                b: b.clone(),
            },
        })
        .map(drop)
    }
}
