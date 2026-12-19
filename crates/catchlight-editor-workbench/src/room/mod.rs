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
pub mod usage;
pub mod view;

use catchlight_editor_protocol::{ErrorCode, Review, ReviewClipInfo, SessionId};
use catchlight_editor_room::Facts;

use crate::chrome::WindowAction;
use crate::modes::Mode;
use crate::{MeshMode, Refusal, Workbench};

pub use alerts::DesktopNotification;
pub use connect::{ConnectCard, DoorAddress, TasteNote};
pub use memory::{Remembered, WindowMemory};
pub use settings::SettingsView;
pub use usage::UsageFile;

/// Why manual mode stays on: leaving it would drop a mesh draft.
pub const MESH_DRAFT_OPEN: &str =
    "Apply or discard your mesh changes before turning Manual mode off.";

/// Why an authoring action waits for manual mode.
pub const MANUAL_ONLY: &str = "Turn on Manual mode to edit the model by hand.";

/// The look tools on the review room's left rail. None of them edits the
/// model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LookTool {
    /// Camera navigation and selection.
    #[default]
    Look,
    /// Drags the art into the shape it should take at a paused moment or
    /// a pose, as scratch a comment carries ([`nudge`]).
    Nudge,
    /// The model's tree and the selection's properties, read-only.
    Inspect,
}

/// What Inspect shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum InspectTab {
    /// The model's tree and the selection's properties.
    #[default]
    Model,
    /// Every edit, with who made it and why ([`Workbench::history_view`]).
    History,
}

/// The review room's instruments, in the dock under the viewport.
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
    pub inspect_tab: InspectTab,
    pub instrument: Instrument,
    /// The connect card is open.
    pub connecting: bool,
    /// The person's taste note, read as the card opens; `None` while this
    /// Editor keeps none.
    pub taste: Option<String>,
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
}

/// The Manual mode switch in the top bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualSwitch {
    pub label: &'static str,
    pub on: bool,
    pub title: &'static str,
}

/// One button of the review room's left rail.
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

/// What the review room lays out around the viewport, outside manual mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomLayout {
    pub rail: [RailButton; 3],
    /// Inspect shows beside the rail.
    pub inspect: bool,
    /// Inspect's Model and History tabs.
    pub inspect_tabs: Vec<crate::modes::workspace::TabButton<InspectTab>>,
    pub inspect_tab: InspectTab,
    pub instruments: Vec<crate::modes::workspace::TabButton<Instrument>>,
    pub instrument: Instrument,
    /// Over the viewport while Nudge is the look tool.
    pub nudge: Option<nudge::NudgeBar>,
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
            rail: [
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
                rail(
                    LookTool::Inspect,
                    WindowAction::Inspect,
                    "Inspect",
                    "search",
                    "Inspect: the model's tree and properties, read-only (I)",
                ),
            ],
            inspect: self.look == LookTool::Inspect,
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
                "Edits you make by hand are drafted as comments for your agent. Turn off to \
                 review only."
            } else {
                "Turn on to edit the model by hand. Your agent hears what you changed."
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
        };
        if let Some(memory) = &self.room.memory
            && let Err(error) = memory.write(remembered)
        {
            tracing::warn!(%error, "the window's state could not be remembered");
        }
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

    /// Picks a look tool on the rail.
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

    /// Shows Inspect's model or its history.
    pub fn choose_inspect_tab(&mut self, tab: InspectTab) {
        self.room.inspect_tab = tab;
        self.changes.bump();
    }

    /// Shows an instrument in the dock, opening it. Posing by hand takes
    /// the puppet back from a clip holding it.
    pub fn choose_instrument(&mut self, instrument: Instrument) {
        if instrument == Instrument::Pose
            && let Some(session) = self.active()
        {
            self.release_clip(session).ok();
        }
        self.room.instrument = instrument;
        self.chosen.dock_open = true;
        self.changes.bump();
    }

    /// The review room's layout, outside manual mode; `None` in manual mode.
    #[must_use]
    pub fn room_layout(&self) -> Option<RoomLayout> {
        (!self.room.manual).then(|| RoomLayout {
            nudge: self.nudge_bar(),
            ..self.room.layout()
        })
    }
}
