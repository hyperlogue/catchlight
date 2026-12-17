//! Inspect: the model's tree and the selection's properties, read-only,
//! with a comment button on each item. Hiding a part here is the viewport's
//! alone and never changes the model.

use std::collections::BTreeSet;

use catchlight_core::ScratchTransform;
use catchlight_editor_protocol::{NodeId, NodeKind, ReviewTarget, SessionId, TreeNode};

use crate::panels::official::EmptyState;
use crate::panels::properties::node_info;
use crate::panels::review::view::kind_icon;
use crate::panels::review::{CommentButton, ReviewBadge, ReviewMarks};
use crate::panels::structure::{kind_label, root_of, tree_of};
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

/// Inspect's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    /// What the person hid.
    hidden: BTreeSet<NodeId>,
    /// The drawables the scene holds hidden for them.
    applied: BTreeSet<NodeId>,
}

pub const NO_NODES: EmptyState = EmptyState {
    icon: "group",
    title: "Nothing to inspect",
    text: "This model has no nodes yet.",
};

/// The view-only hide on a row, in place of the model's enabled toggle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HideButton {
    pub hidden: bool,
    /// "Hide Head" or "Show Head".
    pub label: String,
    pub title: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectRow {
    pub node: NodeId,
    pub depth: usize,
    pub name: String,
    pub icon: &'static str,
    pub kind: &'static str,
    pub selected: bool,
    /// A hidden ancestor hides it too.
    pub dimmed: bool,
    /// The model turns it off.
    pub disabled: bool,
    pub hide: HideButton,
    pub review: Option<ReviewBadge>,
    pub comment: CommentButton,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertyLine {
    pub label: &'static str,
    pub value: String,
    /// On what the line names, such as the artwork.
    pub comment: Option<CommentButton>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectProperties {
    pub node: NodeId,
    pub name: String,
    pub kind: &'static str,
    pub lines: Vec<PropertyLine>,
    pub comment: CommentButton,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectView {
    pub title: &'static str,
    pub hint: &'static str,
    pub rows: Vec<InspectRow>,
    pub empty: Option<EmptyState>,
    /// The selection's, when a node is selected.
    pub properties: Option<InspectProperties>,
    /// Said under the tree while nothing is selected.
    pub pick: Option<&'static str>,
}

const HIDE_TITLE: &str = "Hide it in this view only; the model is unchanged";

fn rows(
    node: &TreeNode,
    depth: usize,
    under_hidden: bool,
    replica: &Replica,
    marks: &ReviewMarks,
    out: &mut Vec<InspectRow>,
) {
    let hidden = replica.panels.inspect.hidden.contains(&node.id);
    let target = ReviewTarget::Node {
        node: node.id.clone(),
    };
    out.push(InspectRow {
        node: node.id.clone(),
        depth,
        name: node.name.clone(),
        icon: kind_icon(node.kind),
        kind: kind_label(node.kind),
        selected: replica.selection() == Some(&node.id),
        dimmed: under_hidden,
        disabled: !node.enabled,
        hide: HideButton {
            hidden,
            label: format!("{} {}", if hidden { "Show" } else { "Hide" }, node.name),
            title: HIDE_TITLE,
        },
        review: marks.badge(&target, &node.name),
        comment: ReviewMarks::comment(target, &node.name),
    });
    for child in &node.children {
        rows(
            child,
            depth + 1,
            under_hidden || hidden,
            replica,
            marks,
            out,
        );
    }
}

const fn degrees(radians: f32) -> f32 {
    radians.to_degrees()
}

/// Without the sign of a negative zero, which reads as a value.
fn shown(value: f32, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    match text.strip_prefix('-') {
        Some(rest) if rest.chars().all(|c| c == '0' || c == '.') => rest.to_owned(),
        _ => text,
    }
}

const fn line(label: &'static str, value: String) -> PropertyLine {
    PropertyLine {
        label,
        value,
        comment: None,
    }
}

fn properties(replica: &Replica, node: &NodeId) -> Option<InspectProperties> {
    let info = node_info(replica, node)?;
    let mut lines = vec![
        line(
            "Position",
            format!(
                "{}, {}",
                shown(info.translate[0], 1),
                shown(info.translate[1], 1)
            ),
        ),
        line(
            "Rotation",
            format!("{}°", shown(degrees(info.rotate[2]), 1)),
        ),
        line(
            "Scale",
            format!("{}, {}", shown(info.scale[0], 2), shown(info.scale[1], 2)),
        ),
        line("Draw order", shown(info.z_order, 2)),
        line(
            "In the model",
            if info.enabled { "On" } else { "Off" }.to_owned(),
        ),
    ];
    if let Some(opacity) = info.opacity {
        lines.push(line("Opacity", format!("{}%", shown(opacity * 100.0, 0))));
    }
    if let Some(blend) = info.blend_mode {
        lines.push(line("Blend", format!("{blend:?}")));
    }
    if let Some([r, g, b]) = info.tint {
        lines.push(line(
            "Tint",
            format!("{}, {}, {}", shown(r, 2), shown(g, 2), shown(b, 2)),
        ));
    }
    if let Some(texture) = &info.texture {
        lines.push(PropertyLine {
            comment: Some(ReviewMarks::comment(
                ReviewTarget::Texture {
                    texture: texture.clone(),
                },
                &format!("{}'s artwork", info.name),
            )),
            ..line("Artwork", texture.to_string())
        });
    }
    if let (Some(vertices), Some(triangles)) = (info.vertex_count, info.triangle_count) {
        lines.push(line(
            "Mesh",
            format!("{vertices} vertices, {triangles} triangles"),
        ));
    }
    if !info.masks.is_empty() {
        lines.push(line("Masks", info.masks.len().to_string()));
    }
    Some(InspectProperties {
        node: node.clone(),
        kind: kind_label(info.kind),
        comment: ReviewMarks::comment(ReviewTarget::Node { node: node.clone() }, &info.name),
        name: info.name,
        lines,
    })
}

/// The drawables under the hidden nodes, which the scene hides.
fn drawables(node: &TreeNode, hidden: &BTreeSet<NodeId>, under: bool, out: &mut BTreeSet<NodeId>) {
    let under = under || hidden.contains(&node.id);
    if under && matches!(node.kind, NodeKind::Part | NodeKind::Composite) {
        out.insert(node.id.clone());
        // A composite's opacity covers what it draws.
        if node.kind == NodeKind::Composite {
            return;
        }
    }
    for child in &node.children {
        drawables(child, hidden, under, out);
    }
}

impl Replica {
    /// What Inspect shows now.
    #[must_use]
    pub fn inspect_view(&self) -> InspectView {
        let marks = self.review_marks();
        let mut out = Vec::new();
        if let Some(tree) = tree_of(self)
            && let Some(root) = root_of(&tree)
        {
            rows(root, 0, false, self, &marks, &mut out);
        }
        let properties = self.selection().and_then(|node| properties(self, node));
        InspectView {
            title: "Inspect",
            hint: "Read-only. Comment on anything to ask your agent for a change.",
            empty: out.is_empty().then_some(NO_NODES),
            pick: properties
                .is_none()
                .then_some("Pick a part here or in the view to see its properties."),
            rows: out,
            properties,
        }
    }

    /// Hides a node and everything under it in this view, or shows it
    /// again. Never an edit.
    pub fn set_hidden(&mut self, node: &NodeId, hidden: bool) {
        let state = &mut self.panels_mut().inspect;
        let changed = if hidden {
            state.hidden.insert(node.clone())
        } else {
            state.hidden.remove(node)
        };
        if changed {
            self.apply_hidden();
        }
    }

    /// Whether the person hid the node in this view.
    #[must_use]
    pub fn hidden(&self, node: &NodeId) -> bool {
        self.panels.inspect.hidden.contains(node)
    }

    /// Holds the hidden drawables at no opacity in the scene, and lets go
    /// of those no longer hidden. Again after each new revision, which may
    /// have moved or removed them. Manual mode shows everything: its
    /// structure panel has the model's own visibility.
    pub(crate) fn apply_hidden(&mut self) {
        if self.panels.inspect.hidden.is_empty() && self.panels.inspect.applied.is_empty() {
            return;
        }
        let mut now = BTreeSet::new();
        if self.looks_only()
            && let Some(tree) = tree_of(self)
            && let Some(root) = root_of(&tree)
        {
            drawables(root, &self.panels.inspect.hidden, false, &mut now);
        }
        let was = std::mem::take(&mut self.panels.inspect.applied);
        self.with_scene(|scene| {
            let view = scene.view_mut();
            for node in was.difference(&now) {
                view.clear_scratch_transform(node);
            }
            for node in &now {
                view.set_scratch_transform(
                    node,
                    ScratchTransform {
                        opacity: Some(0.0),
                        ..ScratchTransform::default()
                    },
                );
            }
        });
        self.panels.inspect.applied = now;
    }
}

impl Workbench {
    /// Inspect for the model on show.
    #[must_use]
    pub fn inspect_view(&self, session: SessionId) -> Option<InspectView> {
        self.shown(session).map(Replica::inspect_view)
    }

    /// Hides or shows a node in the view on show; never an edit.
    pub fn set_hidden(
        &mut self,
        session: SessionId,
        node: &NodeId,
        hidden: bool,
    ) -> Result<(), Refusal> {
        self.shown_mut(session)
            .ok_or_else(|| crate::panels::official::no_session(session))?
            .set_hidden(node, hidden);
        Ok(())
    }

    /// Selects a node from Inspect's tree in the model on show.
    pub fn inspect_select(&mut self, session: SessionId, node: &NodeId) -> Result<(), Refusal> {
        if self.viewing(session).is_some() {
            if let Some(shown) = self.shown_mut(session) {
                shown.set_selection(Some(node.clone()));
            }
            return Ok(());
        }
        self.select(session, Some(node.clone()))
    }
}
