//! The bindings panel: one node's bindings on one driving param, as grids
//! of keys over each binding's own key positions (`BindingsPanel` and
//! `DeformPanel` in `posing-panel.tsx`, `binding-grid.tsx`, `bindings.ts`,
//! and the binding half of `ParamKeysRoot` and `param-actions.ts`).

mod cells;
mod deform;
mod keys;

use catchlight_editor_protocol::{
    BindingAddArgs, BindingDeleteArgs, BindingInfo, BindingInterpolationSetArgs, BindingParams,
    BindingTarget, Command, Interpolate, NodeId, ParamId, ParamInfo, ResponseBody, ScalarTarget,
    SessionId,
};

pub use cells::{CellActions, CellView};
pub use deform::{DeformField, DeformView};
pub use keys::KeyStrip;

use crate::modes::Mode;
use crate::panels::official::EmptyState;
use crate::panels::params::params_of;
use crate::panels::structure::{arranging_base, find, root_of, tree_of};
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

pub const NO_NODE_SELECTED: EmptyState = EmptyState {
    icon: "link",
    title: "No node selected",
    text: "Select a node on the canvas or in the tree to edit its bindings.",
};

pub const NO_PARAMS: EmptyState = EmptyState {
    icon: "key",
    title: "No params",
    text: "Create a param first to bind node properties or motion responses.",
};

// The panel's head and add row (`BindingsPanel` in `posing-panel.tsx`,
// `binding-grid.tsx`).
/// The label of the driving param's select.
pub const DRIVEN_BY: &str = "Driven by";
pub const BIND: &str = "Bind";
pub const INVERT: &str = "Invert";
pub const INVERT_TITLE: &str = "Negate every authored value";

// A binding's key strip (`param-slider.tsx`).
pub const ADD_KEY_TITLE: &str = "Add a key at the current value";
pub const DELETE_KEY_TITLE: &str = "Delete the key at the current value";

// The selected cell's actions; the copy's label is
// [`CellActions::copy_label`].
pub const RESET_CELL: &str = "Reset";
pub const RESET_CELL_TITLE: &str = "Author the identity value here";
pub const UNSET_CELL: &str = "Unset";
pub const UNSET_CELL_TITLE: &str = "Un-author this cell";
pub const COPY_CELL_TITLE: &str = "Copy this cell's value into the next cell clicked";

// Mesh deform authoring (`DeformPanel` in `posing-panel.tsx`).
pub const DEFORM_HEADING: &str = "Author a mesh deform";
pub const KEY_POSITION_LABEL: &str = "Key position";
pub const MOVE_LABEL: &str = "Move";
pub const DEFORM_X_LABEL: &str = "Deform X";
pub const DEFORM_Y_LABEL: &str = "Deform Y";
pub const X_PREFIX: &str = "X";
pub const Y_PREFIX: &str = "Y";
pub const ROTATE_LABEL: &str = "Rotate";
pub const DEFORM_ROTATION_LABEL: &str = "Deform rotation";
pub const DEGREES_UNIT: &str = "°";
pub const SCALE_LABEL: &str = "Scale";
pub const DEFORM_SCALE_LABEL: &str = "Deform scale";
pub const SET_DEFORM_KEY: &str = "Set deform key";

/// The targets a binding can be added for, in the add select's order;
/// deform has its own authoring (`BINDING_TARGETS` in `bindings.ts`).
pub const BINDING_TARGETS: [ScalarTarget; 16] = [
    ScalarTarget::Tx,
    ScalarTarget::Ty,
    ScalarTarget::Tz,
    ScalarTarget::Sx,
    ScalarTarget::Sy,
    ScalarTarget::Rx,
    ScalarTarget::Ry,
    ScalarTarget::Rz,
    ScalarTarget::ZOrder,
    ScalarTarget::Opacity,
    ScalarTarget::TintR,
    ScalarTarget::TintG,
    ScalarTarget::TintB,
    ScalarTarget::ScreenTintR,
    ScalarTarget::ScreenTintG,
    ScalarTarget::ScreenTintB,
];

/// A target as a person reads it (`BINDING_LABELS` in `bindings.ts`).
#[must_use]
pub const fn target_label(target: BindingTarget) -> &'static str {
    match target {
        BindingTarget::Tx => "Position X",
        BindingTarget::Ty => "Position Y",
        BindingTarget::Tz => "Depth",
        BindingTarget::Sx => "Scale X",
        BindingTarget::Sy => "Scale Y",
        BindingTarget::Rx => "Rotation X",
        BindingTarget::Ry => "Rotation Y",
        BindingTarget::Rz => "Rotation Z",
        BindingTarget::ZOrder => "Draw order",
        BindingTarget::Opacity => "Opacity",
        BindingTarget::TintR => "Tint red",
        BindingTarget::TintG => "Tint green",
        BindingTarget::TintB => "Tint blue",
        BindingTarget::ScreenTintR => "Screen red",
        BindingTarget::ScreenTintG => "Screen green",
        BindingTarget::ScreenTintB => "Screen blue",
        BindingTarget::Deform => "Mesh deform",
    }
}

/// Rotation cells are shown and entered in degrees, as the inspector
/// shows rotations; the model holds radians.
const fn in_degrees(target: BindingTarget) -> bool {
    matches!(
        target,
        BindingTarget::Rx | BindingTarget::Ry | BindingTarget::Rz
    )
}

/// A binding on the shown node, by what tells it apart there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingKey {
    pub target: BindingTarget,
    pub param: ParamId,
    pub param_y: Option<ParamId>,
}

impl BindingKey {
    #[must_use]
    pub fn of(binding: &BindingInfo) -> Self {
        Self {
            target: binding.target,
            param: binding.param.clone(),
            param_y: binding.param_y.clone(),
        }
    }

    fn params(&self) -> BindingParams {
        BindingParams {
            param: self.param.clone(),
            param_y: self.param_y.clone(),
        }
    }

    fn matches(&self, binding: &BindingInfo) -> bool {
        binding.target == self.target
            && binding.param == self.param
            && binding.param_y == self.param_y
    }
}

/// One cell of one binding.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CellRef {
    binding: BindingKey,
    cell: [u32; 2],
}

/// A key being dragged along a strip.
#[derive(Debug, Clone, PartialEq)]
struct KeyDrag {
    binding: BindingKey,
    axis: ParamId,
    index: usize,
    /// Where it is held, as a fraction of the range.
    at: f32,
    moved: bool,
    /// The revision the drag started at; the move is refused past it.
    rev: u64,
}

/// What the grid holds for one node and driving param; choosing another
/// starts it afresh.
#[derive(Debug, Clone, PartialEq)]
struct Grid {
    node: NodeId,
    param: ParamId,
    target: ScalarTarget,
    second: Option<ParamId>,
    selected: Option<CellRef>,
    copying: Option<CellRef>,
    drag: Option<KeyDrag>,
    deform: deform::Form,
}

impl Grid {
    fn new(node: NodeId, param: ParamId) -> Self {
        Self {
            node,
            param,
            target: BINDING_TARGETS[0],
            second: None,
            selected: None,
            copying: None,
            drag: None,
            deform: deform::Form::default(),
        }
    }
}

/// The bindings panel's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    /// The driving param chosen in the panel, until another param is
    /// selected.
    chosen: Option<ParamId>,
    grid: Option<Grid>,
}

impl State {
    /// Another node was selected: its grid starts afresh.
    pub(crate) fn node_selected(&mut self) {
        self.grid = None;
    }

    /// Another param was selected: the panel shows it, on a fresh grid.
    pub(crate) fn param_selected(&mut self) {
        self.chosen = None;
        self.grid = None;
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum BindingsView {
    Empty(EmptyState),
    Panel(Box<BindingsPanel>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct BindingsPanel {
    pub node: NodeId,
    pub node_name: String,
    /// The "Driven by" select.
    pub params: Vec<(ParamId, String)>,
    /// The driving param shown.
    pub param: ParamId,
    pub add: AddBinding,
    /// The bindings the param drives along either axis.
    pub bindings: Vec<BindingView>,
    /// A copy is armed: the next cell clicked takes the selected value.
    pub copying: bool,
    /// For a node with a mesh.
    pub deform: Option<DeformView>,
    /// Mesh mode holds the panel and record mode replaces it: it takes
    /// nothing outside arrange mode.
    pub inert: bool,
}

/// The row that adds a binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddBinding {
    pub target: ScalarTarget,
    pub targets: Vec<(ScalarTarget, &'static str)>,
    /// A second driving param, for a two-param grid.
    pub second: Option<ParamId>,
    /// "One param", then every other param as "× name".
    pub seconds: Vec<(Option<ParamId>, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BindingView {
    pub key: BindingKey,
    pub label: &'static str,
    /// "× Blink", after the label of a two-param grid.
    pub second_label: Option<String>,
    /// "Delete the tx binding", by the target's wire name as the web says
    /// it.
    pub delete_title: String,
    pub interpolate: Interpolate,
    /// One strip per driving param.
    pub axes: Vec<KeyStrip>,
    /// `[y][x]`: one row for a one-param binding.
    pub rows: Vec<Vec<CellView>>,
    /// While one of its cells is selected.
    pub cell_actions: Option<CellActions>,
}

/// `binding_list` for `node` at the replica's revision.
pub(crate) fn bindings_of(replica: &Replica, node: &NodeId) -> Vec<BindingInfo> {
    match replica
        .query(&Command::BindingList {
            session: replica.session(),
            node: node.clone(),
        })
        .as_deref()
    {
        Ok(ResponseBody::Bindings { bindings }) => bindings.clone(),
        _ => Vec::new(),
    }
}

impl Replica {
    /// The selected node, when the model has it, with its name.
    fn bindings_node(&self) -> Option<(NodeId, String)> {
        let node = self.selection()?;
        let tree = tree_of(self)?;
        let found = find(root_of(&tree)?, node)?;
        Some((found.id.clone(), found.name.clone()))
    }

    /// The driving param the panel shows: the one chosen here, else the
    /// selected param, else the first.
    fn bindings_param(&self, params: &[ParamInfo]) -> Option<ParamInfo> {
        let exists = |id: &ParamId| params.iter().find(|p| &p.id == id).cloned();
        let selected = self.selected_param();
        self.panels
            .bindings
            .chosen
            .as_ref()
            .and_then(exists)
            .or_else(|| selected.and_then(exists))
            .or_else(|| params.first().cloned())
    }

    /// The grid's state for the node and param shown, if it is theirs.
    fn bindings_grid(&self, node: &NodeId, param: &ParamId) -> Option<&Grid> {
        self.panels
            .bindings
            .grid
            .as_ref()
            .filter(|grid| &grid.node == node && &grid.param == param)
    }

    /// The grid's state for what is shown now, started afresh if it was
    /// another's. `None` when the panel shows no grid.
    fn bindings_grid_mut(&mut self) -> Option<&mut Grid> {
        let (node, _) = self.bindings_node()?;
        let param = self.bindings_param(&params_of(self))?.id;
        let state = &mut self.panels.bindings;
        if state
            .grid
            .as_ref()
            .is_none_or(|grid| grid.node != node || grid.param != param)
        {
            state.grid = Some(Grid::new(node, param));
        }
        state.grid.as_mut()
    }

    pub fn bindings_panel(&self) -> BindingsView {
        let Some((node, node_name)) = self.bindings_node() else {
            return BindingsView::Empty(NO_NODE_SELECTED);
        };
        let params = params_of(self);
        let Some(param) = self.bindings_param(&params) else {
            return BindingsView::Empty(NO_PARAMS);
        };
        let fresh = Grid::new(node.clone(), param.id.clone());
        let grid = self.bindings_grid(&node, &param.id).unwrap_or(&fresh);
        let all = bindings_of(self, &node);
        let bindings = all
            .iter()
            .filter(|b| b.param == param.id || b.param_y.as_ref() == Some(&param.id))
            .map(|binding| self.binding_view(binding, &params, grid))
            .collect();
        BindingsView::Panel(Box::new(BindingsPanel {
            params: params
                .iter()
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect(),
            add: AddBinding {
                target: grid.target,
                targets: BINDING_TARGETS
                    .iter()
                    .map(|&t| (t, target_label(t.into())))
                    .collect(),
                second: grid.second.clone(),
                seconds: std::iter::once((None, "One param".to_owned()))
                    .chain(
                        params
                            .iter()
                            .filter(|p| p.id != param.id)
                            .map(|p| (Some(p.id.clone()), format!("× {}", p.name))),
                    )
                    .collect(),
            },
            bindings,
            copying: grid.copying.is_some(),
            deform: self.binding_deform_view(&node, &param, &all, grid),
            inert: self.mode() != Mode::Arrange,
            param: param.id,
            node,
            node_name,
        }))
    }

    fn binding_view(
        &self,
        binding: &BindingInfo,
        params: &[ParamInfo],
        grid: &Grid,
    ) -> BindingView {
        let key = BindingKey::of(binding);
        let named = |id: &ParamId| params.iter().find(|p| &p.id == id);
        BindingView {
            label: target_label(binding.target),
            second_label: binding.param_y.as_ref().map(|y| {
                format!(
                    "× {}",
                    named(y).map_or_else(|| y.to_string(), |p| p.name.clone())
                )
            }),
            delete_title: format!("Delete the {} binding", binding.target.wire_name()),
            interpolate: binding.interpolate,
            axes: std::iter::once(&binding.param)
                .chain(binding.param_y.as_ref())
                .filter_map(named)
                .map(|axis| self.binding_key_strip(binding, axis, grid))
                .collect(),
            rows: self.binding_cell_rows(binding, params, grid),
            cell_actions: grid
                .selected
                .as_ref()
                .filter(|cell| cell.binding == key)
                .map(|cell| CellActions {
                    cell: cell.cell,
                    copy_armed: grid.copying.is_some(),
                    copy_label: if grid.copying.is_some() {
                        "Pick a cell"
                    } else {
                        "Copy to…"
                    },
                }),
            key,
        }
    }

    /// Chooses the driving param the panel shows.
    pub fn choose_binding_param(&mut self, param: ParamId) {
        self.panels.bindings.chosen = Some(param);
        self.changed();
    }

    /// The target the next binding is added for.
    pub fn set_binding_target(&mut self, target: ScalarTarget) {
        if let Some(grid) = self.bindings_grid_mut() {
            grid.target = target;
            self.changed();
        }
    }

    /// The second param the next binding is added with, or none.
    pub fn set_binding_second(&mut self, second: Option<ParamId>) {
        if let Some(grid) = self.bindings_grid_mut() {
            grid.second = second;
            self.changed();
        }
    }
}

impl Workbench {
    /// The node and driving param the bindings panel shows.
    fn bindings_shown(&self, session: SessionId) -> Result<Option<(NodeId, ParamId)>, Refusal> {
        let replica = arranging_base(self, session)?;
        Ok(replica.bindings_node().and_then(|(node, _)| {
            replica
                .bindings_param(&params_of(replica))
                .map(|param| (node, param.id))
        }))
    }

    /// Adds an everywhere-unset binding for the chosen target and params.
    pub fn add_binding(&mut self, session: SessionId) -> Result<(), Refusal> {
        let Some((node, param)) = self.bindings_shown(session)? else {
            return Ok(());
        };
        let replica = arranging_base(self, session)?;
        let fresh = Grid::new(node.clone(), param.clone());
        let grid = replica.bindings_grid(&node, &param).unwrap_or(&fresh);
        let command = Command::BindingAdd {
            session,
            params: BindingParams {
                param,
                param_y: grid.second.clone(),
            },
            edit: BindingAddArgs {
                node,
                target: grid.target.into(),
                key_positions: None,
            },
        };
        self.send(command).map(drop)
    }

    pub fn set_binding_interpolation(
        &mut self,
        session: SessionId,
        binding: &BindingKey,
        mode: Interpolate,
    ) -> Result<(), Refusal> {
        let Some((node, _)) = self.bindings_shown(session)? else {
            return Ok(());
        };
        self.send(Command::BindingInterpolationSet {
            session,
            params: binding.params(),
            edit: BindingInterpolationSetArgs {
                node,
                target: binding.target,
                mode,
            },
        })
        .map(drop)
    }

    pub fn delete_binding(
        &mut self,
        session: SessionId,
        binding: &BindingKey,
    ) -> Result<(), Refusal> {
        let Some((node, _)) = self.bindings_shown(session)? else {
            return Ok(());
        };
        self.send(Command::BindingDelete {
            session,
            params: binding.params(),
            edit: BindingDeleteArgs {
                node,
                target: binding.target,
            },
        })
        .map(drop)
    }
}
