//! The review room: the window's default, where the person looks at the
//! character an agent authors and talks with that agent. Nothing the person
//! does here changes the model. The Manual mode switch brings today's
//! authoring tools back beside it; manual edits are drafted as threads that
//! tell the agent what changed.

pub mod alerts;
pub mod checks;
pub mod clips;
pub mod connect;
mod drafts;
pub mod drawing;
pub mod history;
pub mod inspect;
mod memory;
pub mod nudge;
pub mod places;
pub mod pose;
pub mod round;
pub mod rounds;
pub mod settings;
pub mod shelf;
pub mod usage;
pub mod view;

use catchlight_editor_protocol::{ErrorCode, Review, ReviewClipInfo, SessionId};
use catchlight_editor_view::room::Facts;

use crate::chrome::WindowAction;
use crate::modes::Mode;
use crate::{MeshMode, Refusal, Workbench};

pub use alerts::DesktopNotification;
pub use connect::{ConnectCard, DoorAddress, PreferencesView};
pub use memory::{Remembered, WindowMemory};
pub use settings::SettingsView;
pub use usage::UsageFile;

/// Why manual mode stays on: leaving it would drop a mesh draft.
pub const MESH_DRAFT_OPEN: &str =
    "Apply or discard your mesh changes before turning Manual mode off.";

/// Why an authoring action waits for manual mode.
pub const MANUAL_ONLY: &str = "Turn on Manual mode to edit the model by hand.";

/// The look tools at the viewport's top-left corner. Neither edits the
/// model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LookTool {
    /// Camera navigation and selection; on a paused review clip a press
    /// leaves a point spot and a drag a box.
    #[default]
    Look,
    /// Drags the art into the shape it should take at a paused moment or
    /// a pose, as scratch a comment carries ([`nudge`]).
    Nudge,
}

/// What Inspect, atop the left panel, shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum InspectTab {
    /// The model's tree and the selection's properties.
    #[default]
    Model,
    /// Every edit, with who made it and why ([`Workbench::history_view`]).
    History,
}

/// The review room's instruments, the tabs under Inspect in the left
/// panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Instrument {
    /// The clip timeline: the round's review clips and the model's
    /// animations, played, paused, stepped, slowed and looped.
    #[default]
    Clip,
    /// Posing by hand: the standard controls, expressions and visemes
    /// first, every param under "All".
    Pose,
}

/// The review room's window state, kept across model tabs as the tabs the
/// person chose are.
#[derive(Debug, Default)]
pub(crate) struct Room {
    pub manual: bool,
    pub look: LookTool,
    /// Inspect, atop the left panel, is unfolded.
    pub inspect: bool,
    /// The left panel's width the person chose, in logical pixels.
    pub left_panel: Option<u32>,
    pub inspect_tab: InspectTab,
    pub instrument: Instrument,
    /// The connect card is open.
    pub connecting: bool,
    /// The person's design preferences, read as the card opens; `None`
    /// while this Editor keeps none.
    pub preferences: Option<String>,
    /// The connect card shows the skill's install command.
    pub skill_open: bool,
    pub door: Option<DoorAddress>,
    pub memory: Option<WindowMemory>,
    pub drafts: drafts::Drafted,
    /// Where the app last placed the viewport.
    pub placed: Option<view::Placed>,
    /// The person turned off desktop notifications of rounds.
    pub quiet: bool,
    pub alerts: alerts::Alerts,
    pub usage: usage::Usage,
    /// The settings dialog is open.
    pub settings: bool,
    /// Where the connect card looks for the CLI and the skill.
    pub setup: connect::Environment,
    /// What the connect card found installed as it last opened.
    pub found: Option<connect::Found>,
    pub nudge: nudge::NudgeChoices,
    /// The person unfolded the Brief at the head of the right panel.
    pub brief_open: bool,
    /// The right panel's width the person chose, in logical pixels.
    pub right_panel: Option<u32>,
    /// The person turned off compressing an exported model's textures.
    pub uncompressed_exports: bool,
}

/// The Manual mode button in the top bar: an icon alone, lit while on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualSwitch {
    /// What the button is, for its tooltip and for assistive technology.
    pub label: &'static str,
    pub on: bool,
    /// The tooltip: the state, then what pressing it does.
    pub title: &'static str,
}

/// One of the look tools at the viewport's top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RailButton {
    pub tool: LookTool,
    pub action: WindowAction,
    pub label: &'static str,
    pub icon: &'static str,
    /// Its shortcut, said in the tooltip.
    pub title: &'static str,
    pub active: bool,
}

/// What the review room lays out around the viewport, outside manual mode:
/// the left panel with Inspect folded atop the Clip and Pose tabs, the
/// look tools over the viewport, and the held clip's rail under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomLayout {
    pub tools: [RailButton; 2],
    /// Inspect is unfolded.
    pub inspect: bool,
    /// Inspect's header's tooltip.
    pub inspect_title: &'static str,

    /// Inspect's Model and History tabs.
    pub inspect_tabs: Vec<crate::modes::workspace::TabButton<InspectTab>>,
    pub inspect_tab: InspectTab,
    pub instruments: Vec<crate::modes::workspace::TabButton<Instrument>>,
    pub instrument: Instrument,
    /// Over the viewport while Nudge is the look tool.
    pub nudge: Option<nudge::NudgeBar>,
    /// A clip is held: its title, transport and timeline show in the rail
    /// under the viewport. With none, there is no rail.
    pub clip_rail: bool,
}

/// The window actions only manual mode takes: they change the model by
/// hand, or open what does.
#[must_use]
pub const fn authoring(action: WindowAction) -> bool {
    matches!(
        action,
        WindowAction::ImportArtwork
            | WindowAction::Redo
            | WindowAction::Duplicate
            | WindowAction::Delete
            | WindowAction::SetMode(_)
    )
}

impl Room {
    pub(crate) fn layout(&self) -> RoomLayout {
        let rail = |tool, action, label, icon, title| RailButton {
            tool,
            action,
            label,
            icon,
            title,
            active: self.look == tool,
        };
        let inspect_tab = |tab, label| crate::modes::workspace::TabButton {
            tab,
            label,
            enabled: true,
            active: self.inspect_tab == tab,
            count: 0,
            attention: false,
        };
        let instrument = |tab, label| crate::modes::workspace::TabButton {
            tab,
            label,
            enabled: true,
            active: self.instrument == tab,
            count: 0,
            attention: false,
        };
        RoomLayout {
            tools: [
                rail(
                    LookTool::Look,
                    WindowAction::Look,
                    "Look",
                    "select",
                    "Look: move the camera and pick parts (V)",
                ),
                rail(
                    LookTool::Nudge,
                    WindowAction::Nudge,
                    "Nudge",
                    "arrow",
                    "Nudge: drag the art into the shape you want, for a comment (N)",
                ),
            ],
            inspect: self.inspect,
            inspect_title: "Read-only: the parts and the history. Comment on anything to ask \
                            your agent for a change.",
            inspect_tabs: vec![
                inspect_tab(InspectTab::Model, "Model"),
                inspect_tab(InspectTab::History, "History"),
            ],
            inspect_tab: self.inspect_tab,
            instruments: vec![
                instrument(Instrument::Clip, "Clip"),
                instrument(Instrument::Pose, "Pose"),
            ],
            instrument: self.instrument,
            nudge: None,
            clip_rail: false,
        }
    }
}

/// The labels the host gave versions it saved on its own before it marked
/// them, for projects saved then.
pub(crate) const AUTOMATIC_LABELS: &[&str] =
    &[catchlight_editor_server::character_job::BEFORE_RERIG];

impl Workbench {
    /// What the shared room rules read, from what the host last listed.
    pub(crate) fn room_facts<'a>(
        &'a self,
        list: &'a crate::panels::versions::Listed,
        review: &'a Review,
        clips: &'a [ReviewClipInfo],
    ) -> Facts<'a> {
        Facts {
            versions: &list.versions,
            accepted: list.accepted,
            review,
            clips,
            viewer: self.reviewer(),
            automatic_labels: AUTOMATIC_LABELS,
        }
    }

    /// Manual mode is on: today's authoring tools show beside the review
    /// room.
    #[must_use]
    pub const fn manual_mode(&self) -> bool {
        self.room.manual
    }

    /// The switch as the top bar shows it.
    #[must_use]
    pub const fn manual_switch(&self) -> ManualSwitch {
        ManualSwitch {
            label: "Manual mode",
            on: self.room.manual,
            title: if self.room.manual {
                "Manual mode: edit by hand · on"
            } else {
                "Manual mode: edit by hand · off"
            },
        }
    }

    /// Where the window's state is remembered; the switch takes what was
    /// remembered there.
    pub fn set_window_memory(&mut self, memory: Option<WindowMemory>) {
        let remembered = memory
            .as_ref()
            .map_or_else(Remembered::default, WindowMemory::read);
        self.room.memory = memory;
        self.room.quiet = !remembered.notify_rounds;
        self.room.left_panel = remembered.left_panel;
        self.room.brief_open = remembered.brief_open;
        self.room.right_panel = remembered.right_panel;
        self.room.uncompressed_exports = !remembered.compress_exports;
        if remembered.manual_mode != self.room.manual {
            // Remembered, so nothing is left in an editing mode to refuse.
            self.switch_manual(remembered.manual_mode, false).ok();
        }
    }

    /// Writes what the window remembers as it stands.
    pub(crate) fn remember_window(&self) {
        let remembered = Remembered {
            manual_mode: self.room.manual,
            notify_rounds: !self.room.quiet,
            left_panel: self.room.left_panel,
            brief_open: self.room.brief_open,
            right_panel: self.room.right_panel,
            compress_exports: !self.room.uncompressed_exports,
        };
        if let Some(memory) = &self.room.memory
            && let Err(error) = memory.write(remembered)
        {
            tracing::warn!(%error, "the window's state could not be remembered");
        }
    }

    /// Export model stores textures as WebP; it starts so.
    #[must_use]
    pub const fn compress_exports(&self) -> bool {
        !self.room.uncompressed_exports
    }

    /// Turns compressing an exported model's textures on or off, remembering
    /// it for every model and the next run.
    pub fn set_compress_exports(&mut self, on: bool) {
        if on == self.compress_exports() {
            return;
        }
        self.room.uncompressed_exports = !on;
        self.remember_window();
        self.changes.bump();
    }

    /// Folds or unfolds the Brief at the head of the side panel, remembering
    /// it for every model and the next run.
    pub fn fold_brief(&mut self, folded: bool) {
        if self.room.brief_open != folded {
            return;
        }
        self.room.brief_open = !folded;
        self.remember_window();
        self.changes.bump();
    }

    /// The Brief shows one line; it starts so.
    #[must_use]
    pub const fn brief_folded(&self) -> bool {
        !self.room.brief_open
    }

    /// The side panel's width the person last dragged it to, in logical
    /// pixels, as remembered; `None` until they do.
    #[must_use]
    pub const fn right_panel_width(&self) -> Option<u32> {
        self.room.right_panel
    }

    /// Remembers the side panel's width, in logical pixels.
    pub fn remember_right_panel(&mut self, width: u32) {
        if self.room.right_panel == Some(width) {
            return;
        }
        self.room.right_panel = Some(width);
        self.remember_window();
    }

    /// Turns manual mode on or off, remembering it. Off, every tab goes
    /// back to arranging; a mesh draft with unapplied changes keeps it on.
    pub fn set_manual_mode(&mut self, on: bool) -> Result<(), Refusal> {
        self.switch_manual(on, true)
    }

    /// As [`Self::set_manual_mode`]; `by_person` counts a switch on in the
    /// manual mode use, where a remembered state does not.
    fn switch_manual(&mut self, on: bool, by_person: bool) -> Result<(), Refusal> {
        if on == self.room.manual {
            return Ok(());
        }
        if on {
            // Manual edits go to the live model, so it is what shows.
            let comparing: Vec<SessionId> = self
                .replicas
                .iter()
                .filter(|(_, replica)| replica.panels.view.compare.is_some())
                .map(|(&session, _)| session)
                .collect();
            for session in comparing {
                self.end_compare(session, None);
                self.lay_out_view(session);
            }
        } else {
            let drafted = self
                .replicas
                .values()
                .any(|replica| replica.mesh().is_some_and(MeshMode::dirty));
            if drafted {
                return Err(Refusal::new(ErrorCode::BadRequest, MESH_DRAFT_OPEN));
            }
            let editing: Vec<SessionId> = self
                .replicas
                .iter()
                .filter(|(_, replica)| replica.mode() != Mode::Arrange)
                .map(|(&session, _)| session)
                .collect();
            for session in editing {
                self.enter_mode(session, Mode::Arrange)?;
            }
            self.set_tool(crate::Tool::Select);
        }
        self.room.manual = on;
        self.looks_only_everywhere();
        self.follow_nudge();
        self.remember_window();
        self.manual_switched(on, by_person);
        self.changes.bump();
        Ok(())
    }

    /// Refuses an authoring action outside manual mode.
    pub(crate) fn manual_only(&self, action: WindowAction) -> Result<(), Refusal> {
        if self.room.manual || !authoring(action) {
            return Ok(());
        }
        Err(Refusal::new(ErrorCode::BadRequest, MANUAL_ONLY))
    }

    /// Picks a look tool.
    pub fn choose_look_tool(&mut self, tool: LookTool) {
        self.room.look = tool;
        self.chosen.focus = false;
        self.follow_nudge();
        self.changes.bump();
    }

    #[must_use]
    pub const fn look_tool(&self) -> LookTool {
        self.room.look
    }

    /// Shows Inspect's model or its history, unfolding it.
    pub fn choose_inspect_tab(&mut self, tab: InspectTab) {
        self.room.inspect_tab = tab;
        self.room.inspect = true;
        self.changes.bump();
    }

    /// Unfolds or folds Inspect atop the left panel.
    pub fn set_inspect_open(&mut self, open: bool) {
        if self.room.inspect != open {
            self.room.inspect = open;
            self.changes.bump();
        }
    }

    /// Inspect's key and its View menu entry.
    pub fn toggle_inspect(&mut self) {
        self.set_inspect_open(!self.room.inspect);
    }

    #[must_use]
    pub const fn inspect_open(&self) -> bool {
        self.room.inspect
    }

    /// The review room's left panel's width as last chosen, in logical
    /// pixels; `None` for its default.
    #[must_use]
    pub const fn left_panel_width(&self) -> Option<u32> {
        self.room.left_panel
    }

    /// Remembers the left panel's width across runs.
    pub fn remember_left_panel(&mut self, width: u32) {
        if self.room.left_panel != Some(width) {
            self.room.left_panel = Some(width);
            self.remember_window();
        }
    }

    /// Shows an instrument's tab in the left panel. Posing by hand takes
    /// the puppet back from a clip holding it, so the clip's rail goes.
    pub fn choose_instrument(&mut self, instrument: Instrument) {
        if instrument == Instrument::Pose
            && let Some(session) = self.active()
        {
            self.release_clip(session).ok();
        }
        self.room.instrument = instrument;
        self.changes.bump();
    }

    /// The review room's layout, outside manual mode; `None` in manual mode.
    #[must_use]
    pub fn room_layout(&self) -> Option<RoomLayout> {
        (!self.room.manual).then(|| RoomLayout {
            nudge: self.nudge_bar(),
            clip_rail: self
                .active()
                .is_some_and(|session| self.holds_clip(session)),
            ..self.room.layout()
        })
    }
}
