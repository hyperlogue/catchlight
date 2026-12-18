//! What the editor around the viewport offers in each mode: which side
//! panel and dock tabs there are, what each shows, and what the mode puts
//! in their place. The views render [`Workspace`] and hold no rule of
//! their own (packages/editor-web/src/editor/CatchlightEditor.tsx and
//! stage.tsx).

use super::Mode;
use crate::chrome::{ArtworkImport, Control, WindowAction};
use crate::panels::official::EmptyState;
use crate::panels::params::{MotionToggle, SweepButton};
use crate::panels::structure::MESH_HOLDS;
use crate::panels::structure::{DELETE_NODE, DUPLICATE_NODE};
use catchlight_editor_protocol::SessionId;

use crate::{Replica, Workbench};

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
    /// Every edit, with who made it and why, as Inspect's History shows
    /// it outside manual mode.
    History,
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
    Scene,
}

/// The tabs the person chose and focus mode: the window's, as the web
/// keeps them in its `Workspace` component, so they hold across model tabs
/// and with no model open. A mode or a version on show may override what
/// shows while it lasts; the choice stays.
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
    Scene,
    /// [`Replica::record_dock`]'s key shelf, in place of the bindings.
    RecordKeys,
    /// The review room's Pose instrument ([`Replica::pose_view`]).
    Pose,
    /// The review room's Clip instrument, the clip timeline
    /// ([`Workbench::clip_timeline`]).
    Timeline,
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
    /// The review room around the viewport, outside manual mode: the look
    /// tools' rail, Inspect, and the Clip and Pose instruments in the dock.
    /// The side panel is the conversation, and nothing here edits.
    pub room: Option<crate::room::RoomLayout>,
}

/// History is offered while a model is open.
fn left_tabs(chosen: LeftTab, history: bool) -> Vec<TabButton<LeftTab>> {
    let chosen = match chosen {
        LeftTab::History if !history => LeftTab::Structure,
        tab => tab,
    };
    [
        (LeftTab::Structure, "Structure"),
        (LeftTab::Artwork, "Artwork"),
        (LeftTab::History, "History"),
    ]
    .into_iter()
    .filter(|(tab, _)| history || *tab != LeftTab::History)
    .map(|(tab, label)| TabButton {
        tab,
        label,
        enabled: true,
        active: chosen == tab,
        count: 0,
        attention: false,
    })
    .collect()
}

/// Review counts the agent's `replied` threads and the `unsent` comments;
/// outside arrange mode the model tab is offered to no one and properties
/// shows in its place.
fn side_tabs(
    chosen: SideTab,
    mode: Mode,
    replied: usize,
    unsent: usize,
) -> Vec<TabButton<SideTab>> {
    let arrange = mode == Mode::Arrange;
    let active = match chosen {
        SideTab::Model if !arrange => SideTab::Properties,
        side => side,
    };
    let tab = |tab, label, enabled| TabButton {
        tab,
        label,
        enabled,
        active: active == tab,
        count: if tab == SideTab::Review {
            replied + unsent
        } else {
            0
        },
        attention: tab == SideTab::Review && replied > 0,
    };
    vec![
        tab(SideTab::Properties, "Properties", true),
        tab(SideTab::Model, "Model", arrange),
        tab(SideTab::Review, "Review", true),
    ]
}

fn dock_tabs(chosen: DockTab, mode: Mode) -> Vec<TabButton<DockTab>> {
    let tab = |tab, label| TabButton {
        tab,
        label,
        enabled: true,
        active: chosen == tab,
        count: 0,
        attention: false,
    };
    let mut tabs = vec![
        tab(DockTab::Params, "Params"),
        tab(
            DockTab::Bindings,
            if mode == Mode::Record {
                "Keypoints"
            } else {
                "Bindings"
            },
        ),
    ];
    if mode != Mode::Record {
        tabs.extend([
            tab(DockTab::Controls, "Controls"),
            tab(DockTab::Expressions, "Expressions"),
            tab(DockTab::Animations, "Animations"),
            tab(DockTab::Scene, "Scene"),
        ]);
    }
    tabs
}

impl Replica {
    /// What the editor around this replica offers and shows under the
    /// window's choice.
    fn workspace_in(&self, chosen: Chosen, room: Option<crate::room::RoomLayout>) -> Workspace {
        let mode = self.mode();
        let arrange = mode == Mode::Arrange;
        let viewing = self.viewing_version();
        let review = crate::panels::review::Counts::of(&self.review());
        let side = match (chosen.side, mode) {
            _ if room.is_some() => SidePanel::Review,
            (SideTab::Review, _) => SidePanel::Review,
            (_, Mode::Mesh) => SidePanel::MeshInspector,
            (_, Mode::Record) => SidePanel::RecordInspector,
            (SideTab::Properties, Mode::Arrange) => SidePanel::Properties,
            (SideTab::Model, Mode::Arrange) => SidePanel::Model,
        };
        let dock = match (mode, chosen.dock) {
            _ if room.is_some() => match room.as_ref().map(|r| r.instrument) {
                Some(crate::room::Instrument::Pose) => DockPanel::Pose,
                _ => DockPanel::Timeline,
            },
            (Mode::Mesh, _) => DockPanel::Held(MESH_HOLDS),
            (_, DockTab::Params) => DockPanel::Params,
            (Mode::Record, _) => DockPanel::RecordKeys,
            (_, DockTab::Bindings) => DockPanel::Bindings,
            (_, DockTab::Controls) => DockPanel::Controls,
            (_, DockTab::Expressions) => DockPanel::Expressions,
            (_, DockTab::Animations) => DockPanel::Animations,
            (_, DockTab::Scene) => DockPanel::Scene,
        };
        Workspace {
            mode,
            structure_inert: mode == Mode::Mesh || viewing,
            left_tabs: left_tabs(chosen.left, true),
            editing_bar: !arrange,
            mesh_tools: mode == Mode::Mesh,
            canvas_chrome: mode != Mode::Mesh,
            side_tabs: side_tabs(chosen.side, mode, review.replied, review.unsent),
            side,
            dock_tabs: dock_tabs(chosen.dock, mode),
            dock_open: chosen.dock_open,
            dock,
            focus: chosen.focus,
            sweep: self.sweep_button(),
            clip_stop: self.playing_clip().map(|clip| ClipStop {
                icon: "stop",
                label: format!("Stop {clip}"),
                title: format!("Stop the animation “{clip}”"),
            }),
            motion: self.motion_toggle(),
            reset_pose: mode != Mode::Mesh,
            viewing,
            side_inert: viewing && side != SidePanel::Review,
            versions: !self.read_only(),
            save_version: !viewing,
            room,
        }
    }
}

/// The window with no model open: the web keeps drawing the side panels'
/// and the dock's chrome around empty bodies, with every action off
/// (`CatchlightEditor.tsx` without a session).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoModel {
    pub left_tabs: Vec<TabButton<LeftTab>>,
    pub left: NoModelLeft,
    pub side_tabs: Vec<TabButton<SideTab>>,
    pub side: EmptyState,
    pub dock_tabs: Vec<TabButton<DockTab>>,
    pub dock_open: bool,
    /// The dock's actions: the sweep and reset pose, both off; no clip
    /// plays and no param is driven.
    pub sweep: SweepButton,
    pub reset_pose: bool,
    /// Said in the open dock.
    pub dock: &'static str,
}

/// The left panel's tab with no model open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoModelLeft {
    /// The tree's tools, the empty state and the footer. The search field
    /// still takes text; the add menu's kinds take nothing.
    Structure {
        add_enabled: bool,
        empty: EmptyState,
        import: ArtworkImport,
        duplicate: Control,
        delete: Control,
    },
    /// No search field: the empty state, then the import button.
    Artwork {
        empty: EmptyState,
        import: ArtworkImport,
    },
}

impl Workbench {
    /// What the editor around the session's viewport offers and shows now.
    #[must_use]
    pub fn workspace(&self, session: SessionId) -> Option<Workspace> {
        self.replica(session)
            .map(|replica| replica.workspace_in(self.chosen, self.room_layout()))
    }

    /// The mode the window's tabs follow: the active model's, or arrange
    /// with none open.
    fn shown_mode(&self) -> Mode {
        self.active_replica().map_or(Mode::Arrange, Replica::mode)
    }

    /// Shows a tab of the left-hand panel.
    pub fn choose_left_tab(&mut self, tab: LeftTab) {
        self.chosen.left = tab;
        self.changes.bump();
    }

    /// Shows a tab of the right-hand panel; `false` for one the shown mode
    /// does not offer.
    pub fn choose_side_tab(&mut self, tab: SideTab) -> bool {
        if tab == SideTab::Model && self.shown_mode() != Mode::Arrange {
            return false;
        }
        self.chosen.side = tab;
        self.changes.bump();
        true
    }

    /// Shows a dock tab, opening the dock; `false` for one the shown mode
    /// does not offer.
    pub fn choose_dock_tab(&mut self, tab: DockTab) -> bool {
        let offered =
            self.shown_mode() != Mode::Record || matches!(tab, DockTab::Params | DockTab::Bindings);
        if !offered {
            return false;
        }
        self.chosen.dock = tab;
        self.chosen.dock_open = true;
        self.changes.bump();
        true
    }

    pub fn set_dock_open(&mut self, open: bool) {
        self.chosen.dock_open = open;
        self.changes.bump();
    }

    /// Shift F.
    pub fn toggle_focus(&mut self) {
        self.chosen.focus = !self.chosen.focus;
        self.changes.bump();
    }

    /// Opens the review tab from outside the panel, as the toolbar's review
    /// status does; focus mode ends so the panel shows.
    pub fn show_review(&mut self) {
        self.chosen.side = SideTab::Review;
        self.chosen.focus = false;
        self.changes.bump();
    }

    /// When the shown mode changes, record mode opens the dock on its key
    /// shelf and arrange mode returns it to the params
    /// (CatchlightEditor.tsx:557-562, an effect on the shown mode). Called
    /// after anything that changes a mode or the active tab.
    pub(crate) fn follow_mode(&mut self) {
        let mode = self.shown_mode();
        if mode == self.followed {
            return;
        }
        self.followed = mode;
        match mode {
            Mode::Record => {
                self.chosen.dock = DockTab::Bindings;
                self.chosen.dock_open = true;
            }
            Mode::Arrange => self.chosen.dock = DockTab::Params,
            Mode::Mesh => {}
        }
        self.changes.bump();
    }

    /// The window with no model open; `None` while one is.
    #[must_use]
    pub fn no_model(&self) -> Option<NoModel> {
        if self.active().is_some() {
            return None;
        }
        let chosen = self.chosen;
        let import = self.artwork_import();
        Some(NoModel {
            left_tabs: left_tabs(chosen.left, false),
            left: match chosen.left {
                LeftTab::Structure | LeftTab::History => NoModelLeft::Structure {
                    add_enabled: false,
                    empty: NO_MODEL_STRUCTURE,
                    import,
                    duplicate: Control::new(WindowAction::Duplicate, DUPLICATE_NODE, "duplicate")
                        .enabled(false),
                    delete: Control::new(WindowAction::Delete, DELETE_NODE, "trash").enabled(false),
                },
                LeftTab::Artwork => NoModelLeft::Artwork {
                    empty: NO_MODEL_ARTWORK,
                    import,
                },
            },
            side_tabs: side_tabs(chosen.side, Mode::Arrange, 0, 0),
            side: NO_MODEL_SIDE,
            dock_tabs: dock_tabs(chosen.dock, Mode::Arrange),
            dock_open: chosen.dock_open,
            sweep: SweepButton::stopped(false, None),
            reset_pose: false,
            dock: NO_MODEL_DOCK,
        })
    }
}
