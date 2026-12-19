//! The structure panel: the node tree, and the artwork tab beside it.
//!
//! The web's record is `node-tree.tsx`, `node-actions.ts`, the workspace
//! actions in `workspace.ts` and the left panel of `CatchlightEditor.tsx`.

mod artwork;
mod import;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use catchlight_editor_protocol::{
    Command, EditOp, ErrorCode, NodeId, NodeKind, NodeKindArg, NodePatch, NodeReorderArgs,
    NodeReparentArgs, ResponseBody, ReviewTarget, SessionId, TexId, TreeNode,
};

pub(crate) use artwork::textures_of;
pub use artwork::{
    ARTWORK_SEARCH_LABEL, ARTWORK_SEARCH_PLACEHOLDER, ArtworkRow, ArtworkView, NO_MATCHING_ARTWORK,
    NO_TEXTURES, THUMBNAIL_PLACEHOLDER_ICON,
};
pub(crate) use import::{add_texture, artwork_encoding, refuse_non_artwork};

use crate::modes::Mode;
use crate::panels::review::ReviewBadge;
pub use crate::panels::review::view::kind_icon;
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

/// What the tree says in place of its rows when a search matches nothing:
/// a line of the list, not an empty state (`node-tree.tsx`).
pub const NO_MATCHING_NODES: &str = "No matching nodes.";

// The left panel's tree tools and footer (`CatchlightEditor.tsx`).
pub const NODE_SEARCH_LABEL: &str = "Search nodes";
pub const NODE_SEARCH_PLACEHOLDER: &str = "Find a node…";
pub const ADD_NODE: &str = "Add node";
pub const DUPLICATE_NODE: &str = "Duplicate selected node";
pub const DELETE_NODE: &str = "Delete selected node";

/// A kind as the editor names it to a person (`kindLabels` in
/// `authoring.ts`).
#[must_use]
pub const fn kind_label(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Group => "Group",
        NodeKind::Part => "Part",
        NodeKind::Composite => "Composite",
        NodeKind::MeshGroup => "Mesh group",
        NodeKind::MotionResponse => "Motion response",
    }
}

/// One kind on the add menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddKind {
    pub kind: NodeKindArg,
    pub label: &'static str,
    pub icon: &'static str,
}

const fn add_kind(kind: NodeKindArg, as_node: NodeKind) -> AddKind {
    AddKind {
        kind,
        label: kind_label(as_node),
        icon: kind_icon(as_node),
    }
}

/// The add menu, in its order (`CatchlightEditor.tsx`).
pub const ADD_KINDS: [AddKind; 5] = [
    add_kind(NodeKindArg::Group, NodeKind::Group),
    add_kind(NodeKindArg::Part, NodeKind::Part),
    add_kind(NodeKindArg::Composite, NodeKind::Composite),
    add_kind(NodeKindArg::MeshGroup, NodeKind::MeshGroup),
    add_kind(NodeKindArg::MotionResponse, NodeKind::MotionResponse),
];

/// The structure panel's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    search: String,
    /// Rows collapsed while no search is typed.
    collapsed: HashSet<NodeId>,
    /// Rows collapsed under one search, which a new search starts afresh.
    search_collapsed: (String, HashSet<NodeId>),
    renaming: Option<NodeId>,
    artwork_search: String,
    /// Moves with every change above, keying [`Self::shown`].
    generation: u64,
    shown: RefCell<Option<(ShownKey, Arc<StructureView>)>>,
    thumbnails: RefCell<Thumbnails>,
}

/// Previews by texture Id and content hash.
type Thumbnails = HashMap<(TexId, String), artwork::Thumbnail>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ShownKey {
    rev: u64,
    generation: u64,
    selection: Option<NodeId>,
    mode: Mode,
    viewing: bool,
    review: u64,
}

impl State {
    fn needle(&self) -> String {
        self.search.trim().to_lowercase()
    }

    fn collapsed_now(&self, needle: &str) -> Option<&HashSet<NodeId>> {
        if needle.is_empty() {
            Some(&self.collapsed)
        } else if self.search_collapsed.0 == needle {
            Some(&self.search_collapsed.1)
        } else {
            None
        }
    }

    const fn changed(&mut self) {
        self.generation += 1;
    }
}

/// The tree panel as drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructureView {
    pub search: String,
    /// Depth first, only the rows a person can see: collapsed subtrees and
    /// rows a search hides are left out.
    pub rows: Vec<TreeRow>,
    /// Said instead of rows when a search matches nothing.
    pub empty: Option<&'static str>,
    pub can_duplicate: bool,
    pub can_delete: bool,
    /// Mesh mode holds the panel, as does a saved version on show: it
    /// shows but takes nothing.
    pub inert: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    pub node: NodeId,
    pub name: String,
    pub kind: NodeKind,
    pub kind_label: &'static str,
    /// The kind's icon name.
    pub icon: &'static str,
    /// The root is 0.
    pub depth: usize,
    pub enabled: bool,
    /// The visibility toggle's tooltip.
    pub visibility_hint: &'static str,
    /// "eye", or "hidden" for a disabled node.
    pub visibility_icon: &'static str,
    /// The toggle shows without a hover: on a hidden node, and on the
    /// selected row, which holds the focus (theme.css
    /// `[data-catchlight-visibility]`).
    pub visibility_pinned: bool,
    pub disclosure: Disclosure,
    pub selected: bool,
    /// The root cannot be dragged, dropped beside, renamed away or deleted.
    pub root: bool,
    /// The row is neither dragged nor renamed: the root, or any row while
    /// the panel is inert.
    pub fixed: bool,
    /// Whether the row shows a rename field instead of its label.
    pub renaming: bool,
    /// The open review threads about the node or its slots.
    pub review: Option<ReviewBadge>,
}

/// A row's expand toggle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disclosure {
    /// No children are shown, so there is no toggle.
    Leaf,
    Expanded,
    Collapsed,
}

/// Where on a row a dragged node lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropAt {
    Before,
    Into,
    After,
}

impl DropAt {
    /// The outer quarters of a row insert beside it, the middle half inside
    /// (`placement` in `node-tree.tsx`). `fraction` is how far down the row
    /// the pointer is, 0 at its top.
    #[must_use]
    pub fn at_fraction(fraction: f32) -> Self {
        if !fraction.is_finite() {
            Self::Into
        } else if fraction < 0.25 {
            Self::Before
        } else if fraction > 0.75 {
            Self::After
        } else {
            Self::Into
        }
    }
}

/// Where a drop puts the dragged node: under `parent` at `index`, counted
/// among the parent's children with the dragged node removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landing {
    pub parent: NodeId,
    pub index: u32,
}

/// The tree at the replica's revision.
pub(crate) fn tree_of(replica: &Replica) -> Option<Arc<ResponseBody>> {
    let tree = replica
        .query(&Command::NodeTree {
            session: replica.session(),
        })
        .ok()?;
    matches!(&*tree, ResponseBody::Tree { .. }).then_some(tree)
}

/// The root of an answer [`tree_of`] gave.
pub(crate) const fn root_of(tree: &ResponseBody) -> Option<&TreeNode> {
    match tree {
        ResponseBody::Tree { root } => Some(root),
        _ => None,
    }
}

pub(crate) fn find<'a>(tree: &'a TreeNode, node: &NodeId) -> Option<&'a TreeNode> {
    if &tree.id == node {
        return Some(tree);
    }
    tree.children.iter().find_map(|child| find(child, node))
}

/// The node's parent and its index there; `None` for the root and for a
/// node the tree lacks.
fn sibling_index<'a>(tree: &'a TreeNode, node: &NodeId) -> Option<(&'a TreeNode, usize)> {
    if let Some(index) = tree.children.iter().position(|child| &child.id == node) {
        return Some((tree, index));
    }
    tree.children
        .iter()
        .find_map(|child| sibling_index(child, node))
}

/// Every node, depth first from the root.
pub(crate) fn flatten(tree: &TreeNode) -> Vec<&TreeNode> {
    fn walk<'a>(node: &'a TreeNode, out: &mut Vec<&'a TreeNode>) {
        out.push(node);
        for child in &node.children {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(tree, &mut out);
    out
}

/// The visible rows under a search: each match, its ancestors, and every
/// descendant of a match (`NodeTreeRoot` in `node-tree.tsx`).
fn matching(
    node: &TreeNode,
    needle: &str,
    parent_matches: bool,
    out: &mut HashSet<NodeId>,
) -> bool {
    let matches = parent_matches || node.name.to_lowercase().contains(needle);
    let mut found = matches;
    for child in &node.children {
        found |= matching(child, needle, matches, out);
    }
    if found {
        out.insert(node.id.clone());
    }
    found
}

/// `dropIndex` in `node-actions.ts`: `None` for a drop onto the dragged
/// node, into its own subtree, or beside the root.
fn landing(tree: &TreeNode, dragged: &NodeId, target: &NodeId, at: DropAt) -> Option<Landing> {
    let moved = find(tree, dragged)?;
    if find(moved, target).is_some() {
        return None;
    }
    if at == DropAt::Into {
        let parent = find(tree, target)?;
        return Some(Landing {
            parent: target.clone(),
            index: u32::try_from(parent.children.len()).ok()?,
        });
    }
    let (parent, _) = sibling_index(tree, target)?;
    let index = parent
        .children
        .iter()
        .filter(|child| &child.id != dragged)
        .position(|child| &child.id == target)?;
    let index = if at == DropAt::Before {
        index
    } else {
        index + 1
    };
    Some(Landing {
        parent: parent.id.clone(),
        index: u32::try_from(index).ok()?,
    })
}

impl Replica {
    /// The tree as the structure panel draws it, rebuilt only when the
    /// revision, the selection or the panel's state moved.
    pub fn structure_panel(&self) -> Arc<StructureView> {
        let state = &self.panels.structure;
        let key = ShownKey {
            rev: self.rev(),
            generation: state.generation,
            selection: self.selection().cloned(),
            mode: self.mode(),
            viewing: self.viewing_version(),
            review: self.review_reads(),
        };
        if let Some((shown, view)) = &*state.shown.borrow()
            && *shown == key
        {
            return view.clone();
        }
        let view = Arc::new(self.build_structure());
        *state.shown.borrow_mut() = Some((key, view.clone()));
        view
    }

    fn build_structure(&self) -> StructureView {
        let state = &self.panels.structure;
        let mut view = StructureView {
            search: state.search.clone(),
            rows: Vec::new(),
            empty: None,
            can_duplicate: false,
            inert: self.structure_inert(),
            can_delete: false,
        };
        let marks = self.review_marks();
        let Some(tree) = tree_of(self) else {
            return view;
        };
        let Some(root) = root_of(&tree) else {
            return view;
        };
        let needle = state.needle();
        let visible = (!needle.is_empty()).then(|| {
            let mut visible = HashSet::new();
            matching(root, &needle, false, &mut visible);
            visible
        });
        if visible.as_ref().is_some_and(|v| !v.contains(&root.id)) {
            view.empty = Some(NO_MATCHING_NODES);
            return view;
        }
        let empty = HashSet::new();
        let collapsed = state.collapsed_now(&needle).unwrap_or(&empty);
        let selection = self.selection();
        let mut stack = vec![(root, 0)];
        while let Some((node, depth)) = stack.pop() {
            let children: Vec<&TreeNode> = node
                .children
                .iter()
                .filter(|child| visible.as_ref().is_none_or(|v| v.contains(&child.id)))
                .collect();
            let disclosure = if children.is_empty() {
                Disclosure::Leaf
            } else if collapsed.contains(&node.id) {
                Disclosure::Collapsed
            } else {
                Disclosure::Expanded
            };
            view.rows.push(TreeRow {
                node: node.id.clone(),
                name: node.name.clone(),
                kind: node.kind,
                kind_label: kind_label(node.kind),
                icon: kind_icon(node.kind),
                depth,
                enabled: node.enabled,
                visibility_hint: if node.enabled {
                    "Hide node"
                } else {
                    "Show node"
                },
                visibility_icon: if node.enabled { "eye" } else { "hidden" },
                visibility_pinned: !node.enabled || selection == Some(&node.id),
                disclosure,
                selected: selection == Some(&node.id),
                root: depth == 0,
                fixed: depth == 0 || view.inert,
                renaming: state.renaming.as_ref() == Some(&node.id),
                review: marks.badge(
                    &ReviewTarget::Node {
                        node: node.id.clone(),
                    },
                    &node.name,
                ),
            });
            if disclosure == Disclosure::Expanded {
                stack.extend(children.into_iter().rev().map(|child| (child, depth + 1)));
            }
        }
        let movable = selection.is_some_and(|node| sibling_index(root, node).is_some());
        let movable = movable && self.mode() == Mode::Arrange;
        view.can_duplicate = movable;
        view.can_delete = movable;
        view
    }

    pub fn set_tree_search(&mut self, text: impl Into<String>) {
        let state = &mut self.panels.structure;
        state.search = text.into();
        state.changed();
        self.changed();
    }

    /// Expands or collapses a row. Under a search this lasts only as long
    /// as that search; otherwise it outlives rows a search hides.
    pub fn set_tree_expanded(&mut self, node: &NodeId, expanded: bool) {
        let state = &mut self.panels.structure;
        let needle = state.needle();
        let set = if needle.is_empty() {
            &mut state.collapsed
        } else {
            if state.search_collapsed.0 != needle {
                state.search_collapsed = (needle, HashSet::new());
            }
            &mut state.search_collapsed.1
        };
        if expanded {
            set.remove(node);
        } else {
            set.insert(node.clone());
        }
        state.changed();
        self.changed();
    }

    /// Shows a rename field on the row in place of its label.
    pub fn begin_rename(&mut self, node: &NodeId) {
        self.panels.structure.renaming = Some(node.clone());
        self.panels.structure.changed();
        self.changed();
    }

    pub fn cancel_rename(&mut self) {
        if self.panels.structure.renaming.take().is_some() {
            self.panels.structure.changed();
            self.changed();
        }
    }

    /// What dropping `dragged` on `target`'s row, `fraction` of the way down
    /// it, would do: `None` when the row takes no drop, since it is in the
    /// dragged subtree. The root takes only [`DropAt::Into`].
    #[must_use]
    pub fn drop_placement(
        &self,
        dragged: &NodeId,
        target: &NodeId,
        fraction: f32,
    ) -> Option<DropAt> {
        let tree = tree_of(self)?;
        let root = root_of(&tree)?;
        let moved = find(root, dragged)?;
        if find(moved, target).is_some() {
            return None;
        }
        if &root.id == target {
            return Some(DropAt::Into);
        }
        Some(DropAt::at_fraction(fraction))
    }

    /// Where such a drop lands, or `None` when it is not allowed.
    #[must_use]
    pub fn drop_landing(&self, dragged: &NodeId, target: &NodeId, at: DropAt) -> Option<Landing> {
        let tree = tree_of(self)?;
        landing(root_of(&tree)?, dragged, target, at)
    }

    /// Whether the tree takes a drag over a row there now, as
    /// [`Workbench::drop_node`] would.
    #[must_use]
    pub fn can_drop_node(&self, dragged: &NodeId, target: &NodeId, at: DropAt) -> bool {
        !self.structure_inert() && self.drop_landing(dragged, target, at).is_some()
    }

    /// Mesh mode, a saved version on show or a read-only model holds the
    /// tree.
    fn structure_inert(&self) -> bool {
        self.mode() == Mode::Mesh || self.viewing_version() || self.read_only()
    }

    /// Where the add menu adds: under the selection, or under the root when
    /// nothing in the tree is selected.
    #[must_use]
    pub fn add_parent(&self) -> Option<NodeId> {
        let tree = tree_of(self)?;
        let root = root_of(&tree)?;
        Some(
            self.selection()
                .filter(|node| find(root, node).is_some())
                .unwrap_or(&root.id)
                .clone(),
        )
    }
}

/// The replica for `session`, or why there is none.
pub(crate) fn attached(workbench: &Workbench, session: SessionId) -> Result<&Replica, Refusal> {
    workbench.replica(session).ok_or_else(|| {
        Refusal::new(
            ErrorCode::NoSession,
            format!("session {} is not open in the workbench", session.0),
        )
    })
}

/// Why the panels take no edits while a mesh is being edited; the web
/// editor holds them the same way (`CatchlightEditor.tsx`).
pub const MESH_HOLDS: &str =
    "Pose held while editing topology. Apply or cancel your mesh to return.";

/// The replica for `session`, refused while it edits a mesh.
pub(crate) fn editable(workbench: &Workbench, session: SessionId) -> Result<&Replica, Refusal> {
    let replica = attached(workbench, session)?;
    if replica.mode() == Mode::Mesh {
        return Err(Refusal::new(ErrorCode::BadRequest, MESH_HOLDS));
    }
    if replica.viewing_version() {
        return Err(Refusal::new(
            ErrorCode::ReadOnly,
            crate::panels::versions::VIEWING_HOLDS,
        ));
    }
    Ok(replica)
}

/// Why the properties and bindings panels take no edits while recording:
/// record mode shows its own inspector and key shelf in their place
/// (`CatchlightEditor.tsx`).
pub const RECORD_REPLACES: &str =
    "Record mode records keypoints. Return to arrange mode to edit base values and bindings.";

/// The replica for `session`, refused in mesh mode and while record mode
/// replaces the panel asking.
pub(crate) fn arranging_base(
    workbench: &Workbench,
    session: SessionId,
) -> Result<&Replica, Refusal> {
    let replica = editable(workbench, session)?;
    if replica.mode() == Mode::Record {
        return Err(Refusal::new(ErrorCode::BadRequest, RECORD_REPLACES));
    }
    Ok(replica)
}

/// Delete and duplicate take arrange mode (`useWorkspaceActions`).
fn arranging(workbench: &Workbench, session: SessionId) -> Result<&Replica, Refusal> {
    let replica = editable(workbench, session)?;
    if replica.mode() != Mode::Arrange {
        return Err(Refusal::new(
            ErrorCode::BadRequest,
            "Nodes are deleted and duplicated in arrange mode.",
        ));
    }
    Ok(replica)
}

impl Workbench {
    /// The visibility toggle.
    pub fn set_node_enabled(
        &mut self,
        session: SessionId,
        node: NodeId,
        enabled: bool,
    ) -> Result<(), Refusal> {
        editable(self, session)?;
        let patch = NodePatch {
            enabled: Some(enabled),
            ..NodePatch::default()
        };
        self.send(Command::NodeSet {
            session,
            node,
            patch,
        })
        .map(drop)
    }

    /// Commits a row's rename field. Blank or unchanged text sends nothing.
    pub fn rename_node(
        &mut self,
        session: SessionId,
        node: NodeId,
        text: &str,
    ) -> Result<(), Refusal> {
        let replica = editable(self, session)?;
        let current = tree_of(replica).and_then(|tree| {
            root_of(&tree)
                .and_then(|root| find(root, &node))
                .map(|n| n.name.clone())
        });
        if let Some(replica) = self.replica_mut(session) {
            replica.cancel_rename();
        }
        let name = text.trim();
        if name.is_empty() || current.as_deref() == Some(name) {
            return Ok(());
        }
        let patch = NodePatch {
            name: Some(name.to_owned()),
            ..NodePatch::default()
        };
        self.send(Command::NodeSet {
            session,
            node,
            patch,
        })
        .map(drop)
    }

    /// Drops a dragged node on a row: one edit that reparents and orders it.
    /// A drop that is not allowed sends nothing.
    pub fn drop_node(
        &mut self,
        session: SessionId,
        dragged: NodeId,
        target: &NodeId,
        at: DropAt,
    ) -> Result<(), Refusal> {
        let replica = editable(self, session)?;
        let Some(Landing { parent, index }) = replica.drop_landing(&dragged, target, at) else {
            return Ok(());
        };
        let batch = replica.batch(vec![
            EditOp::NodeReparent {
                edit: NodeReparentArgs {
                    node: dragged.clone(),
                    to: parent,
                },
            },
            EditOp::NodeReorder {
                edit: NodeReorderArgs {
                    node: dragged,
                    index,
                },
            },
        ]);
        self.send(batch).map(drop)
    }

    /// Adds a node of `kind` from the add menu under the selection, or under
    /// the root, and selects it.
    pub fn add_node(&mut self, session: SessionId, kind: NodeKindArg) -> Result<NodeId, Refusal> {
        let replica = editable(self, session)?;
        let parent = replica
            .add_parent()
            .ok_or_else(|| Refusal::new(ErrorCode::Fragment, "the model has no root"))?;
        let done = self.send(Command::NodeAdd {
            session,
            parent,
            kind,
            name: None,
            node: None,
        })?;
        let ResponseBody::Node { node, .. } = done.body else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "the host did not answer with the node it added",
            ));
        };
        self.select(session, Some(node.clone()))?;
        Ok(node)
    }

    /// Copies the selected node's subtree as its next sibling and selects
    /// the copy. Nothing happens with the root or nothing selected.
    pub fn duplicate_selected(&mut self, session: SessionId) -> Result<(), Refusal> {
        let replica = arranging(self, session)?;
        let Some(node) = movable_selection(replica) else {
            return Ok(());
        };
        let done = self.send(Command::NodeDuplicate {
            session,
            node,
            copy: None,
        })?;
        if let ResponseBody::Node { node, .. } = done.body {
            self.select(session, Some(node))?;
        }
        Ok(())
    }

    /// Deletes the selected node and its subtree, and selects nothing.
    pub fn delete_selected(&mut self, session: SessionId) -> Result<(), Refusal> {
        let replica = arranging(self, session)?;
        let Some(node) = movable_selection(replica) else {
            return Ok(());
        };
        self.send(Command::NodeDelete { session, node })?;
        self.select(session, None)
    }
}

/// The selection when it names a node other than the root.
pub(crate) fn movable_selection(replica: &Replica) -> Option<NodeId> {
    let tree = tree_of(replica)?;
    let node = replica.selection()?;
    sibling_index(root_of(&tree)?, node).map(|_| node.clone())
}
