//! What the editor around the viewport offers in each mode: which side
//! panel and dock tabs there are, what each shows, and what the mode puts
//! in their place. The views render [`Workspace`] and hold no rule of
//! their own (packages/editor-web/src/editor/CatchlightEditor.tsx and
//! stage.tsx).

use super::Mode;
use crate::Replica;
use crate::panels::official::EmptyState;
use crate::panels::params::{MotionToggle, SweepButton};
use crate::panels::structure::MESH_HOLDS;

/// The left-hand panel with no model open.
pub const NO_MODEL_STRUCTURE: EmptyState = EmptyState {
    icon: "group",
    title: "No model open",
    text: "Open or create a model to inspect its node tree.",
};

/// The artwork tab with no model open, above its import button.
pub const NO_MODEL_ARTWORK: EmptyState = EmptyState {
    icon: "part",
    title: "No artwork yet",
    text: "Open a model or create a new one to import your images.",
};

/// The dock's line with no model open.
pub const NO_MODEL_DOCK: &str = "Open a model to edit params, bindings, and controls.";

/// The right-hand panel with no model open; the web draws its default
/// icon, "select".
pub const NO_MODEL_SIDE: EmptyState = EmptyState {
    icon: "select",
    title: "No model open",
    text: "Node properties and model diagnostics appear here.",
};

/// The left-hand panel's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LeftTab {
    /// The node tree.
    #[default]
    Structure,
    /// The model's artwork.
    Artwork,
}

/// The right-hand panel's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SideTab {
    #[default]
    Properties,
    /// Model health, connections and extensions; offered in arrange mode.
    Model,
    Review,
}

/// The dock's tabs under the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DockTab {
    #[default]
    Params,
    /// Labelled "Keypoints" in record mode, where it holds the key shelf.
    Bindings,
    Controls,
    Expressions,
    Animations,
}

/// The tabs the person chose on a replica, kept across modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chosen {
    pub(crate) left: LeftTab,
    pub(crate) side: SideTab,
    pub(crate) dock: DockTab,
    pub(crate) dock_open: bool,
    pub(crate) focus: bool,
}

impl Default for Chosen {
    fn default() -> Self {
        Self {
            left: LeftTab::Structure,
            side: SideTab::Properties,
            dock: DockTab::Params,
            dock_open: true,
            focus: false,
        }
    }
}

/// One tab as its strip shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabButton<T> {
    pub tab: T,
    pub label: &'static str,
    pub enabled: bool,
    pub active: bool,
    /// The count after the label; 0 shows none. Review counts the agent's
    /// replies to read and the comments to send.
    pub count: usize,
    /// Something waits to be read: an agent's reply, on the review tab.
    pub attention: bool,
}

/// What the right-hand panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidePanel {
    Properties,
    Model,
    Review,
    /// Mesh mode's inspector, in place of the properties and the model.
    MeshInspector,
    /// [`Replica::record_dock`]'s inspector, in place of the properties and
    /// the model.
    RecordInspector,
}

/// What the dock shows while it is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockPanel {
    Params,
    Bindings,
    Controls,
    Expressions,
    Animations,
    /// [`Replica::record_dock`]'s key shelf, in place of the bindings.
    RecordKeys,
    /// Mesh mode holds the pose: this message instead of any tab's panel.
    Held(&'static str),
}

/// The dock's stop of the clip playing; [`Replica::stop`] stops it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipStop {
    pub label: String,
    pub icon: &'static str,
    pub title: String,
}

/// The editor around the viewport in the replica's mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub mode: Mode,
    /// The structure and artwork panel takes nothing: mesh mode.
    pub structure_inert: bool,
    pub left_tabs: Vec<TabButton<LeftTab>>,
    /// The bar over the viewport, outside arrange mode: mesh mode's, or
    /// [`Replica::record_dock`]'s.
    pub editing_bar: bool,
    /// Mesh mode's tools over its canvas.
    pub mesh_tools: bool,
    /// The scene label, the canvas tools and the grid overlay, which mesh
    /// mode's canvas covers.
    pub canvas_chrome: bool,
    pub side_tabs: Vec<TabButton<SideTab>>,
    pub side: SidePanel,
    pub dock_tabs: Vec<TabButton<DockTab>>,
    pub dock_open: bool,
    pub dock: DockPanel,
    /// Focus mode: the left and right panels are hidden and the viewport
    /// takes their width; the toolbar, the canvas's bar and the dock stay
    /// (theme.css `[data-catchlight-workspace][data-focus]`).
    pub focus: bool,
    /// The dock's actions, in the order of `data-catchlight-dock-actions`
    /// in `CatchlightEditor.tsx`: the sweep, the stop of a playing clip,
    /// the motion toggle, reset pose, then the dock's own collapse.
    pub sweep: SweepButton,
    pub clip_stop: Option<ClipStop>,
    /// While some param is driven; it shows motion held by an editing mode.
    pub motion: Option<MotionToggle>,
    /// The dock's reset-pose button; mesh mode holds the pose.
    pub reset_pose: bool,
    /// A saved version is on show: the viewport and every panel show
    /// [`Workbench::shown`](crate::Workbench::shown), read-only, under the
    /// versions banner. Posing it is offered; editing is not.
    pub viewing: bool,
    /// The side panel shows but takes nothing: a version is on show, and
    /// review, which stays with the live model, is not the tab.
    pub side_inert: bool,
    /// The versions trigger; a version on show has none of its own.
    pub versions: bool,
    /// Saving a version; not while one is on show.
    pub save_version: bool,
}

impl Replica {
    /// What the editor around the viewport offers and shows now.
    #[must_use]
    pub fn workspace(&self) -> Workspace {
        let mode = self.mode();
        let chosen = self.panels.workspace;
        let arrange = mode == Mode::Arrange;
        let side_active = match chosen.side {
            SideTab::Model if !arrange => SideTab::Properties,
            side => side,
        };
        let viewing = self.viewing_version();
        let review = crate::panels::review::Counts::of(&self.review());
        let side_tab = |tab, label, enabled| TabButton {
            tab,
            label,
            enabled,
            active: side_active == tab,
            count: if tab == SideTab::Review {
                review.replied + review.unsent
            } else {
                0
            },
            attention: tab == SideTab::Review && review.replied > 0,
        };
        let side = match (chosen.side, mode) {
            (SideTab::Review, _) => SidePanel::Review,
            (_, Mode::Mesh) => SidePanel::MeshInspector,
            (_, Mode::Record) => SidePanel::RecordInspector,
            (SideTab::Properties, Mode::Arrange) => SidePanel::Properties,
            (SideTab::Model, Mode::Arrange) => SidePanel::Model,
        };
        let dock_tab = |tab, label| TabButton {
            tab,
            label,
            enabled: true,
            active: chosen.dock == tab,
            count: 0,
            attention: false,
        };
        let mut dock_tabs = vec![
            dock_tab(DockTab::Params, "Params"),
            dock_tab(
                DockTab::Bindings,
                if mode == Mode::Record {
                    "Keypoints"
                } else {
                    "Bindings"
                },
            ),
        ];
        if mode != Mode::Record {
            dock_tabs.extend([
                dock_tab(DockTab::Controls, "Controls"),
                dock_tab(DockTab::Expressions, "Expressions"),
                dock_tab(DockTab::Animations, "Animations"),
            ]);
        }
        let dock = match (mode, chosen.dock) {
            (Mode::Mesh, _) => DockPanel::Held(MESH_HOLDS),
            (_, DockTab::Params) => DockPanel::Params,
            (Mode::Record, _) => DockPanel::RecordKeys,
            (_, DockTab::Bindings) => DockPanel::Bindings,
            (_, DockTab::Controls) => DockPanel::Controls,
            (_, DockTab::Expressions) => DockPanel::Expressions,
            (_, DockTab::Animations) => DockPanel::Animations,
        };
        Workspace {
            mode,
            structure_inert: mode == Mode::Mesh || viewing,
            left_tabs: [
                (LeftTab::Structure, "Structure"),
                (LeftTab::Artwork, "Artwork"),
            ]
            .into_iter()
            .map(|(tab, label)| TabButton {
                tab,
                label,
                enabled: true,
                active: chosen.left == tab,
                count: 0,
                attention: false,
            })
            .collect(),
            editing_bar: !arrange,
            mesh_tools: mode == Mode::Mesh,
            canvas_chrome: mode != Mode::Mesh,
            side_tabs: vec![
                side_tab(SideTab::Properties, "Properties", true),
                side_tab(SideTab::Model, "Model", arrange),
                side_tab(SideTab::Review, "Review", true),
            ],
            side,
            dock_tabs,
            dock_open: chosen.dock_open,
            dock,
            focus: chosen.focus,
            sweep: self.sweep_button(),
            clip_stop: self.playing().map(|clip| ClipStop {
                icon: "stop",
                label: format!("Stop {}", clip.name),
                title: format!("Stop the animation “{}”", clip.name),
            }),
            motion: self.motion_toggle(),
            reset_pose: mode != Mode::Mesh,
            viewing,
            side_inert: viewing && side != SidePanel::Review,
            versions: !self.read_only(),
            save_version: !viewing,
        }
    }

    /// Shows a tab of the left-hand panel.
    pub fn choose_left_tab(&mut self, tab: LeftTab) {
        self.panels_mut().workspace.left = tab;
    }

    /// Shows a tab of the right-hand panel; `false` for one the mode does
    /// not offer.
    pub fn choose_side_tab(&mut self, tab: SideTab) -> bool {
        if tab == SideTab::Model && self.mode() != Mode::Arrange {
            return false;
        }
        self.panels_mut().workspace.side = tab;
        true
    }

    /// Shows a dock tab, opening the dock; `false` for one the mode does
    /// not offer.
    pub fn choose_dock_tab(&mut self, tab: DockTab) -> bool {
        let offered =
            self.mode() != Mode::Record || matches!(tab, DockTab::Params | DockTab::Bindings);
        if !offered {
            return false;
        }
        let chosen = &mut self.panels_mut().workspace;
        chosen.dock = tab;
        chosen.dock_open = true;
        true
    }

    pub fn set_dock_open(&mut self, open: bool) {
        self.panels_mut().workspace.dock_open = open;
    }

    /// Shift F.
    pub fn toggle_focus(&mut self) {
        let chosen = &mut self.panels_mut().workspace;
        chosen.focus = !chosen.focus;
    }

    /// Opens the review tab from outside the panel, as the toolbar's review
    /// status does; focus mode ends so the panel shows.
    pub fn show_review(&mut self) {
        let chosen = &mut self.panels_mut().workspace;
        chosen.side = SideTab::Review;
        chosen.focus = false;
    }

    /// Record mode opens the dock on its key shelf; arrange mode returns
    /// it to the params (CatchlightEditor.tsx:557-562).
    pub(crate) fn workspace_mode_changed(&mut self) {
        let mode = self.mode();
        let chosen = &mut self.panels_mut().workspace;
        match mode {
            Mode::Record => {
                chosen.dock = DockTab::Bindings;
                chosen.dock_open = true;
            }
            Mode::Arrange => chosen.dock = DockTab::Params,
            Mode::Mesh => {}
        }
    }
}
