//! A part's or composite's masks (`MaskPanel` in `model-panels.tsx`).

use catchlight_editor_protocol::{
    Command, EditOp, MaskAddArgs, MaskDeleteArgs, MaskMode, NodeId, NodeInfo, NodeKind, SessionId,
};

use super::node_info;
use crate::panels::structure::{arranging_base, flatten, root_of, tree_of};
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

/// The mode select's options, in order.
pub const MASK_MODES: [(MaskMode, &str); 2] = [
    (MaskMode::Mask, "Keep inside"),
    (MaskMode::Dodge, "Cut out"),
];

/// Said while a node has no masks.
pub const NO_MASKS_HINT: &str = "Clip this artwork to another part’s silhouette.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MasksView {
    /// In the order they apply.
    pub rows: Vec<MaskRow>,
    /// The parts a new mask may clip to: every part but this one.
    pub sources: Vec<(NodeId, String)>,
    /// The source chosen for the next mask.
    pub chosen: Option<NodeId>,
    pub can_add: bool,
    pub hint: Option<&'static str>,
    pub open_by_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaskRow {
    pub index: u32,
    pub source: NodeId,
    /// The source part's name, or its Id when the tree lacks it.
    pub source_name: String,
    pub mode: MaskMode,
    /// "Remove mask 1".
    pub remove_label: String,
}

impl Replica {
    pub(super) fn masks_view(&self, info: &NodeInfo, chosen: Option<&NodeId>) -> Option<MasksView> {
        if !matches!(info.kind, NodeKind::Part | NodeKind::Composite) {
            return None;
        }
        let sources: Vec<(NodeId, String)> = tree_of(self)
            .and_then(|tree| {
                root_of(&tree).map(|root| {
                    flatten(root)
                        .into_iter()
                        .filter(|node| node.kind == NodeKind::Part && node.id != info.id)
                        .map(|node| (node.id.clone(), node.name.clone()))
                        .collect()
                })
            })
            .unwrap_or_default();
        let rows = info
            .masks
            .iter()
            .zip(0..)
            .map(|(mask, index)| MaskRow {
                index,
                source: mask.source.clone(),
                source_name: sources
                    .iter()
                    .find(|(id, _)| id == &mask.source)
                    .map_or_else(|| mask.source.to_string(), |(_, name)| name.clone()),
                mode: mask.mode,
                remove_label: format!("Remove mask {}", index + 1),
            })
            .collect::<Vec<_>>();
        let chosen = chosen
            .filter(|node| sources.iter().any(|(id, _)| id == *node))
            .cloned();
        Some(MasksView {
            open_by_default: !rows.is_empty(),
            hint: rows.is_empty().then_some(NO_MASKS_HINT),
            can_add: chosen.is_some(),
            chosen,
            sources,
            rows,
        })
    }

    /// Chooses the part the next mask on `node` clips to.
    pub fn choose_mask_source(&mut self, node: &NodeId, source: Option<NodeId>) {
        let state = &mut self.panels.properties;
        state.node = Some(node.clone());
        state.mask_source = source;
        self.changed();
    }
}

impl Workbench {
    /// Adds a mask clipping `node` to the chosen source, keeping inside it.
    pub fn add_mask(&mut self, session: SessionId, node: NodeId) -> Result<(), Refusal> {
        let replica = arranging_base(self, session)?;
        let Some(source) = replica.panels.properties.mask_source(&node).cloned() else {
            return Ok(());
        };
        self.send(Command::MaskAdd {
            session,
            edit: MaskAddArgs {
                node: node.clone(),
                source,
                mode: MaskMode::Mask,
            },
        })?;
        if let Some(replica) = self.replica_mut(session) {
            replica.choose_mask_source(&node, None);
        }
        Ok(())
    }

    pub fn remove_mask(
        &mut self,
        session: SessionId,
        node: NodeId,
        index: u32,
    ) -> Result<(), Refusal> {
        arranging_base(self, session)?;
        self.send(Command::MaskDelete {
            session,
            edit: MaskDeleteArgs { node, index },
        })
        .map(drop)
    }

    /// Changes one mask's mode. Masks have no mode edit, so this deletes
    /// every mask and adds them all back in order, as one edit.
    pub fn set_mask_mode(
        &mut self,
        session: SessionId,
        node: NodeId,
        index: u32,
        mode: MaskMode,
    ) -> Result<(), Refusal> {
        let replica = arranging_base(self, session)?;
        let Some(info) = node_info(replica, &node) else {
            return Ok(());
        };
        let at = index as usize;
        if info.masks.get(at).is_none_or(|mask| mask.mode == mode) {
            return Ok(());
        }
        let count = u32::try_from(info.masks.len()).unwrap_or(u32::MAX);
        let deletes = (0..count).rev().map(|index| EditOp::MaskDelete {
            edit: MaskDeleteArgs {
                node: node.clone(),
                index,
            },
        });
        let adds = info
            .masks
            .iter()
            .enumerate()
            .map(|(i, mask)| EditOp::MaskAdd {
                edit: MaskAddArgs {
                    node: node.clone(),
                    source: mask.source.clone(),
                    mode: if i == at { mode } else { mask.mode },
                },
            });
        let batch = replica.batch(deletes.chain(adds).collect());
        self.send(batch).map(drop)
    }
}
