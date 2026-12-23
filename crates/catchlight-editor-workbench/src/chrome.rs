//! The window around the panels as plain data: the toolbar, the menus, the
//! status bar, the canvas's chrome and the prompts' wording. Views render
//! these and hold only UI state such as sizes, scroll and typed text.
//!
//! The React editor's assembled window is the record of what each shows and
//! when (packages/editor-web/src/editor/CatchlightEditor.tsx).

use catchlight_editor_protocol::{ErrorCode, ReadOnly, SessionId};
use catchlight_editor_server::character_job::DRAWING;
use catchlight_extension_humanoid::names::part_label;

use crate::modes::record::ModeButton;
use crate::modes::workspace::Workspace;
use crate::panels::Question;
use crate::panels::character_job::Target;
use crate::panels::review::ReviewStatus;
use crate::panels::structure::{editable, movable_selection};
use crate::panels::versions::Trigger;
use crate::panels::versions::VIEWING_STATE;
use crate::prompts::{Answer, Prompt, PromptKind};
use crate::room::view::CompareButton;
use crate::room::{LookTool, ManualSwitch};
use crate::tools::Tool;
use crate::{Mode, Refusal, Replica, Workbench};

/// Why undo and redo wait.
pub const HISTORY_WAITS: &str = "Undo and redo wait until the artwork import finishes.";

/// A key with its modifiers, printed for the platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Shortcut {
    /// Command on macOS, Control elsewhere.
    pub command: bool,
    pub shift: bool,
    /// Option on macOS.
    pub alt: bool,
    pub key: &'static str,
}

impl Shortcut {
    pub(crate) const fn key(key: &'static str) -> Self {
        Self {
            command: false,
            shift: false,
            alt: false,
            key,
        }
    }

    const fn command(key: &'static str) -> Self {
        Self {
            command: true,
            shift: false,
            alt: false,
            key,
        }
    }

    const fn shift(self) -> Self {
        Self {
            shift: true,
            ..self
        }
    }

    const fn alt(self) -> Self {
        Self { alt: true, ..self }
    }

    /// As in "⇧ ⌘ Z" on macOS or "Shift Ctrl Z" elsewhere.
    #[must_use]
    pub fn text(self, mac: bool) -> String {
        let mut parts = Vec::new();
        if self.alt {
            parts.push(if mac { "⌥" } else { "Alt" });
        }
        if self.shift {
            parts.push(if mac { "⇧" } else { "Shift" });
        }
        if self.command {
            parts.push(if mac { "⌘" } else { "Ctrl" });
        }
        parts.push(self.key);
        parts.join(" ")
    }
}

/// What a window control does; the view calls the workbench's entry point
/// for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WindowAction {
    NewModel,
    OpenModel,
    /// Opens the character jobs panel on a new character's drawing.
    NewFromDrawing,
    /// Opens the character jobs panel on a new character's layers.
    ImportLayers,
    /// Opens the recent projects' dialog.
    RecentProjects,
    ImportArtwork,
    /// Makes sure the edits are saved, or asks where to keep a model kept
    /// nowhere.
    Save,
    /// Keeps the model in a new `.clp` Project the window asks for.
    SaveAs,
    /// Writes the model as a `.clm` the window asks for.
    ExportModel,
    /// [`Workbench::edit_copy`] of a `.clm` model shown read-only.
    EditCopy,
    ExportPreview,
    Undo,
    Redo,
    Duplicate,
    Delete,
    ZoomOut,
    ZoomIn,
    Fit,
    ToggleGrid,
    SelectTool,
    HandTool,
    /// Shows the review tab of the right-hand panel.
    ShowReview,
    /// [`Workbench::toggle_focus`].
    FocusMode,
    /// The guarded [`Workbench::close`] of the active tab.
    CloseTab,
    /// Opens the versions menu's field that saves Live as a new version.
    NewVersion,
    /// The guarded [`Workbench::set_mode`].
    SetMode(Mode),
    /// [`Replica::reset_pose`].
    ResetPose,
    /// Opens the review composer on the selection, or on the model.
    Comment,
    /// The keyboard shortcuts, as a prompt.
    ShowShortcuts,
    /// Sends the review's unsent comments to the agent.
    SendReview,
    /// Stops showing a saved version.
    BackToCurrent,
    /// Restores the saved version on show.
    RestoreVersion,
    /// Opens the command palette ([`Workbench::palette`]).
    CommandPalette,
    /// [`Workbench::set_manual_mode`], flipped.
    ToggleManual,
    /// [`Workbench::set_compress_exports`], flipped.
    ToggleCompressExports,
    /// The review room's Look tool: camera and selection.
    Look,
    /// The review room's Nudge tool: the art dragged into shape as
    /// scratch, for a comment.
    Nudge,
    /// The review room's Inspect tool: the tree and properties, read-only.
    Inspect,
    /// Opens the connect card ([`Workbench::connect_card`]).
    ConnectAgent,
    /// Opens the window's settings ([`Workbench::settings_view`]).
    Settings,
    /// Writes the live model as a `.clm` the window asks for, when a
    /// version is accepted and Export model writes that.
    ExportLive,
}

/// Every action's shortcut, fixed for the life of the program. Command
/// shortcuts are the window's key bindings; plain keys reach
/// [`Workbench::key_down`], which uses them by mode and gesture.
pub const SHORTCUTS: [(WindowAction, Shortcut); 23] = [
    (WindowAction::OpenModel, Shortcut::command("O")),
    (WindowAction::Save, Shortcut::command("S")),
    (WindowAction::SaveAs, Shortcut::command("S").shift()),
    (WindowAction::NewVersion, Shortcut::command("S").alt()),
    (WindowAction::CloseTab, Shortcut::command("W")),
    (WindowAction::Undo, Shortcut::command("Z")),
    (WindowAction::Redo, Shortcut::command("Z").shift()),
    (WindowAction::Duplicate, Shortcut::command("D")),
    (WindowAction::Delete, Shortcut::key("⌫")),
    (WindowAction::SetMode(Mode::Mesh), Shortcut::key("M")),
    (WindowAction::SetMode(Mode::Record), Shortcut::key("R")),
    (WindowAction::SelectTool, Shortcut::key("V")),
    (WindowAction::HandTool, Shortcut::key("H")),
    (WindowAction::Nudge, Shortcut::key("N")),
    (WindowAction::Inspect, Shortcut::key("I")),
    (WindowAction::Fit, Shortcut::key("F")),
    (WindowAction::FocusMode, Shortcut::key("F").shift()),
    (WindowAction::ToggleGrid, Shortcut::key("G")),
    (WindowAction::ZoomIn, Shortcut::key("+")),
    (WindowAction::ZoomOut, Shortcut::key("-")),
    (WindowAction::Comment, Shortcut::key("C")),
    (WindowAction::ShowShortcuts, Shortcut::key("?")),
    (WindowAction::CommandPalette, Shortcut::command("K")),
];

/// The action's shortcut in [`SHORTCUTS`].
#[must_use]
pub fn shortcut(action: WindowAction) -> Option<Shortcut> {
    SHORTCUTS
        .iter()
        .find(|(of, _)| *of == action)
        .map(|&(_, shortcut)| shortcut)
}

/// One line of the shortcuts prompt: what, and the keys that do it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpRow {
    /// The heading the row sits under; rows come grouped, in order.
    pub group: &'static str,
    pub label: &'static str,
    /// Alternatives, each printed with [`Shortcut::text`].
    pub keys: Vec<Shortcut>,
    /// Said after the keys, as "+ drag".
    pub then: Option<&'static str>,
}

/// The web's shortcuts dialog (dialogs.tsx `Shortcuts`), its rows under
/// headings of their own, with a row for every other key the workbench and
/// the structure tree take.
fn help_rows() -> Vec<HelpRow> {
    let row = |group, label, actions: &[WindowAction]| HelpRow {
        group,
        label,
        keys: actions.iter().copied().filter_map(shortcut).collect(),
        then: None,
    };
    let keys = |group, label, keys: &[&'static str]| HelpRow {
        group,
        label,
        keys: keys.iter().map(|key| Shortcut::key(key)).collect(),
        then: None,
    };
    let (tools, modes, review, files, edits) = ("Tools", "Modes", "Review", "Files", "Editing");
    vec![
        row(tools, "Select and move", &[WindowAction::SelectTool]),
        row(tools, "Hand tool", &[WindowAction::HandTool]),
        HelpRow {
            then: Some("+ drag"),
            ..keys(tools, "Pan temporarily", &["Space"])
        },
        row(tools, "Fit the model", &[WindowAction::Fit]),
        row(
            tools,
            "Zoom in / out",
            &[WindowAction::ZoomIn, WindowAction::ZoomOut],
        ),
        row(tools, "Focus mode", &[WindowAction::FocusMode]),
        row(tools, "Grid overlay", &[WindowAction::ToggleGrid]),
        row(
            tools,
            "Find a command or node",
            &[WindowAction::CommandPalette],
        ),
        row(tools, "Keyboard shortcuts", &[WindowAction::ShowShortcuts]),
        row(
            modes,
            "Edit mesh on artwork",
            &[WindowAction::SetMode(Mode::Mesh)],
        ),
        row(
            modes,
            "Open / toggle recording",
            &[WindowAction::SetMode(Mode::Record)],
        ),
        keys(modes, "Leave mesh mode / stop recording", &["Escape"]),
        row(review, "Comment for your agent", &[WindowAction::Comment]),
        row(
            review,
            "Nudge the art into shape for a comment",
            &[WindowAction::Nudge],
        ),
        row(
            review,
            "Inspect the model, read-only",
            &[WindowAction::Inspect],
        ),
        HelpRow {
            keys: vec![Shortcut::command("Z")],
            ..keys(
                review,
                "Go back to the newest version, outside Manual mode",
                &[],
            )
        },
        row(files, "Save model", &[WindowAction::Save]),
        row(files, "New version", &[WindowAction::NewVersion]),
        row(files, "Save as", &[WindowAction::SaveAs]),
        row(files, "Open model", &[WindowAction::OpenModel]),
        row(files, "Close tab", &[WindowAction::CloseTab]),
        row(
            edits,
            "Undo / redo",
            &[WindowAction::Undo, WindowAction::Redo],
        ),
        row(edits, "Duplicate selection", &[WindowAction::Duplicate]),
        row(edits, "Delete selection", &[WindowAction::Delete]),
        // Mesh mode's canvas takes it (mesh-editor.tsx:358); the web's
        // dialog does not list it.
        HelpRow {
            keys: vec![Shortcut::command("A")],
            ..keys(edits, "Select every mesh vertex", &[])
        },
        keys(edits, "Nudge selection on canvas", &["↑", "↓", "←", "→"]),
        HelpRow {
            keys: vec![Shortcut::key("arrow").shift()],
            ..keys(edits, "Larger nudge", &[])
        },
        HelpRow {
            keys: vec![Shortcut::key("Tab"), Shortcut::key("Tab").shift()],
            ..keys(edits, "Next / previous gizmo handle", &[])
        },
        // The structure tree takes it (catchlight-ui's tree).
        HelpRow {
            then: Some("/ double-click"),
            ..keys(edits, "Rename a tree node", &["F2"])
        },
        keys(edits, "Cancel / clear selection", &["Escape"]),
    ]
}

/// The notice when a system file dialog could not open.
#[must_use]
pub fn file_dialog_failed(error: &str) -> String {
    format!("The file dialog could not open: {error}")
}

impl Workbench {
    /// Says a system file dialog could not open, as on Linux without a
    /// desktop portal; every caller of a dialog posts this one notice.
    pub fn file_dialog_failed(&mut self, session: Option<SessionId>, error: &str) {
        self.notify(
            crate::notices::NoticeLevel::Error,
            session,
            file_dialog_failed(error),
        );
    }
}

/// What [`Workbench::window_action`] left to the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ran {
    Done,
    /// The window asks for a file or shows its own view first: a model to
    /// open, where to save a copy, artwork to import, or the new version
    /// field of the versions menu.
    Window,
}

/// Why nothing else is taken while a prompt waits: the web's dialogs are
/// modal.
pub const PROMPT_WAITS: &str = "Answer the open dialog first.";

/// A button or menu item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Control {
    pub action: WindowAction,
    pub label: &'static str,
    pub icon: &'static str,
    pub enabled: bool,
    /// For a toggle, whether it is on; `None` otherwise.
    pub pressed: Option<bool>,
    pub shortcut: Option<Shortcut>,
}

impl Control {
    pub(crate) fn new(action: WindowAction, label: &'static str, icon: &'static str) -> Self {
        Self {
            action,
            label,
            icon,
            enabled: true,
            pressed: None,
            shortcut: shortcut(action),
        }
    }

    pub(crate) const fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }

    const fn pressed(self, pressed: bool) -> Self {
        Self {
            pressed: Some(pressed),
            ..self
        }
    }
}

/// The "Import artwork" button under the node tree, beside duplicate and
/// delete, and again under the artwork list. Both run
/// [`WindowAction::ImportArtwork`], whose file dialog the window opens with
/// [`Self::dialog`] and [`Self::extensions`] (the hidden artwork input in
/// `CatchlightEditor.tsx`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtworkImport {
    pub control: Control,
    /// The button's tooltip; the web's buttons have none, their label says
    /// it all.
    pub title: Option<&'static str>,
    /// The title of the file dialog the action opens.
    pub dialog: &'static str,
    pub extensions: &'static [&'static str],
}

/// The system dialog that picks a model to open (`file-open.tsx`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelOpen {
    /// The dialog's title.
    pub dialog: &'static str,
    pub extensions: &'static [&'static str],
}

/// The system dialog that asks where to keep a model as a Project, or
/// where to export it: beside its file, or in the current directory for one
/// never saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSave {
    pub directory: std::path::PathBuf,
    /// The name it suggests.
    pub file_name: String,
    pub extensions: &'static [&'static str],
}

/// The File and Edit menus, each a list of groups with a rule between them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menus {
    pub file: Vec<Vec<Control>>,
    pub edit: Vec<Vec<Control>>,
    /// The web has no View menu: its modes, canvas tools and command
    /// palette entries for the viewport, gathered.
    pub view: Vec<Vec<Control>>,
}

/// One open model's tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelTab {
    pub session: SessionId,
    pub title: String,
    /// Shows the unsaved mark: edits kept nowhere, or that its Project
    /// will not take. Not for the moment before a Project saves them.
    pub dirty: bool,
    pub current: bool,
    /// The close button's label, as in "Close lan".
    pub close_label: String,
}

/// Whether the model's edits are kept, in the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveState {
    pub text: String,
    /// Shows the unsaved mark.
    pub dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toolbar {
    pub tabs: Vec<ModelTab>,
    /// "New model", beside the tabs.
    pub new_model: Control,
    /// Only in manual mode; outside it, going back to a version stands in
    /// for undo ([`Workbench::go_back`]).
    pub undo: Option<Control>,
    pub redo: Option<Control>,
    /// The versions menu's trigger, where Live or a saved version is
    /// chosen; the list is [`Workbench::versions_view`]. Only for a live
    /// model.
    pub versions: Option<Trigger>,
    /// Opens Compare's menu ([`Workbench::compare_button`]).
    pub compare: Option<CompareButton>,
    /// The agent's state and the send button; opening it is
    /// [`WindowAction::ShowReview`].
    pub review: Option<ReviewStatus>,
    pub manual: ManualSwitch,
    /// Only for a `.clm` model shown read-only.
    pub edit_copy: Option<Control>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusBar {
    /// The model's title, or "No model open".
    pub title: String,
    /// The selected part's name, after the title.
    pub selection: Option<String>,
    /// Whether the model's edits are kept; `None` with no model open,
    /// which the title says already.
    pub save: Option<SaveState>,
}

/// The viewport's hint: a key, then what it and the wheel do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanvasHint {
    pub key: &'static str,
    pub key_text: &'static str,
    pub wheel_text: &'static str,
    /// Mesh mode's canvas covers the viewport: the hint sits above it at
    /// the left edge instead, in smaller type. A narrow viewport shows none
    /// in any mode.
    pub over_mesh: bool,
}

/// The card over an empty viewport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Welcome {
    pub eyebrow: &'static str,
    /// Two lines, the second emphasized.
    pub headline: [&'static str; 2],
    /// The card takes a dropped drawing; these say so.
    pub drop_title: &'static str,
    pub drop_text: &'static str,
    /// The one highlighted action.
    pub create: Control,
    pub actions: [Control; 3],
    pub footnote: &'static str,
}

/// Shown while files are dragged over the viewport.
pub const DROP_HINT: (&str, &str) = (
    "Drop files to open or import",
    "Model files, See-through layers or PNG / TGA artwork",
);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoomTools {
    pub zoom_out: Control,
    /// As in "100%"; pressing it fits.
    pub readout: String,
    pub readout_title: &'static str,
    pub zoom_in: Control,
    pub fit: Control,
}

/// Everything drawn over and around the viewport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanvasChrome {
    pub modes: Option<[ModeButton; 3]>,
    /// "SCENE / " and the selected node's name, or the model's title;
    /// `None` while mesh mode's canvas covers it, and in the review room.
    pub scene_label: Option<String>,
    /// Select and Hand; `None` while mesh mode's canvas covers them.
    pub tools: Option<[Control; 2]>,
    /// The review room's Look and Nudge, at the viewport's top-left
    /// corner; `None` in manual mode.
    pub look: Option<[Control; 2]>,
    pub grid: Control,
    /// Beside the grid toggle.
    pub focus: Control,
    pub zoom: ZoomTools,
    pub hint: Option<CanvasHint>,
    /// With no model open.
    pub welcome: Option<Welcome>,
}

/// How a prompt's answer button looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Emphasis {
    Plain,
    Primary,
    Danger,
}

/// What pressing an answer button does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Answer(Answer),
    /// Show the system's save dialog, then answer with
    /// [`Answer::Location`], or [`Answer::Cancel`] if it is dismissed.
    SaveDialog,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerButton {
    pub choice: Choice,
    pub label: &'static str,
    pub emphasis: Emphasis,
    pub enabled: bool,
}

/// A prompt as a dialog shows it. Closing the dialog answers
/// [`Self::dismiss`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptWording {
    pub title: &'static str,
    pub text: String,
    pub warning: Option<&'static str>,
    /// In the order the web lays them out.
    pub answers: Vec<AnswerButton>,
    pub dismiss: Answer,
    /// The save dialog's starting file name.
    pub file_name: Option<String>,
    /// The file types the save dialog offers, as in "png".
    pub extensions: &'static [&'static str],
    /// The keyboard shortcuts prompt's rows.
    pub help: Vec<HelpRow>,
}

const fn button(choice: Choice, label: &'static str, emphasis: Emphasis) -> AnswerButton {
    AnswerButton {
        choice,
        label,
        emphasis,
        enabled: true,
    }
}

/// The name a save or export dialog suggests: the file's or else the
/// title's stem, with `extension`.
fn file_name(file: Option<&str>, title: &str, extension: &str) -> String {
    let named = file
        .and_then(|key| key.rsplit('/').next())
        .filter(|name| !name.is_empty())
        .unwrap_or(title);
    let stem = std::path::Path::new(named)
        .file_stem()
        .map_or(named, |stem| stem.to_str().unwrap_or(named));
    let stem = if stem.is_empty() { "untitled" } else { stem };
    format!("{stem}.{extension}")
}

impl Workbench {
    /// A job runs that undo and redo wait for, as the web's `actions.busy`
    /// and `editing.busy` hold them ([`JobKind::holds_history`](crate::JobKind::holds_history)).
    #[must_use]
    pub fn busy(&self, session: SessionId) -> bool {
        self.jobs()
            .iter()
            .any(|job| job.session == Some(session) && job.kind.holds_history())
    }

    /// Refuses history while [`Self::busy`]; the web has no message, its
    /// buttons being disabled.
    pub(crate) fn not_busy(&self, session: SessionId) -> Result<(), Refusal> {
        if self.busy(session) {
            return Err(Refusal::new(ErrorCode::BadRequest, HISTORY_WAITS));
        }
        Ok(())
    }

    /// Whether undo is offered: there is something to undo, no saved
    /// version is on show and nothing holds history.
    #[must_use]
    pub fn can_undo(&self, session: SessionId) -> bool {
        self.history_open(session) && self.replica(session).is_some_and(Replica::can_undo)
    }

    #[must_use]
    pub fn can_redo(&self, session: SessionId) -> bool {
        self.history_open(session) && self.replica(session).is_some_and(Replica::can_redo)
    }

    fn history_open(&self, session: SessionId) -> bool {
        !self.busy(session) && !self.replica(session).is_some_and(Replica::viewing_version)
    }

    /// The live tab is open and shows itself, not a saved version.
    pub(crate) fn live(&self, session: Option<SessionId>) -> bool {
        session
            .and_then(|s| self.replica(s))
            .is_some_and(|r| !r.viewing_version())
    }

    /// Whether a session's edits are kept, or that none is open.
    #[must_use]
    pub fn save_state(&self, session: Option<SessionId>) -> SaveState {
        let state = |text: &str, dirty| SaveState {
            text: text.to_owned(),
            dirty,
        };
        let Some(tab) = session.and_then(|s| self.tab(s).ok()) else {
            return state("No model open", false);
        };
        let draft = self
            .replica(tab.session)
            .and_then(Replica::mesh)
            .is_some_and(crate::MeshMode::dirty);
        if self.viewing(tab.session).is_some() {
            return state(VIEWING_STATE, false);
        }
        match &tab.read_only {
            Some(ReadOnly::Model) => return state("Read-only · .clm model", false),
            Some(ReadOnly::OpenElsewhere { .. }) => {
                return state("Read-only · open elsewhere", false);
            }
            None => {}
        }
        if draft {
            return state("Mesh draft · not applied", true);
        }
        if let Some(problem) = &tab.save_problem {
            return state(&format!("Not saved: {problem}"), true);
        }
        match (tab.in_project(), tab.dirty) {
            (true, true) => state("Saving…", false),
            (true, false) => state("All changes saved", false),
            (false, true) => state("Not saved yet", true),
            (false, false) => state("No changes", false),
        }
    }

    /// Save is offered: a live model that takes edits.
    pub(crate) fn can_save(&self, session: Option<SessionId>) -> bool {
        self.live(session)
            && session
                .and_then(|s| self.tab(s).ok())
                .is_some_and(|tab| tab.read_only.is_none())
    }

    /// A `.clm` model shown read-only, which [`Self::edit_copy`] copies.
    fn copies_to_edit(&self, session: Option<SessionId>) -> bool {
        session
            .and_then(|s| self.tab(s).ok())
            .is_some_and(|tab| tab.read_only == Some(ReadOnly::Model))
    }

    fn undo_control(&self, active: Option<SessionId>) -> (Control, Control) {
        let can = |f: fn(&Self, SessionId) -> bool| active.is_some_and(|s| f(self, s));
        (
            Control::new(WindowAction::Undo, "Undo", "undo").enabled(can(Self::can_undo)),
            Control::new(WindowAction::Redo, "Redo", "redo").enabled(can(Self::can_redo)),
        )
    }

    /// The toolbar for the active session.
    #[must_use]
    pub fn toolbar(&self) -> Toolbar {
        let active = self.active();
        let (undo, redo) = self.undo_control(active);
        let manual = self.manual_mode();
        Toolbar {
            tabs: self
                .tabs()
                .iter()
                .map(|tab| ModelTab {
                    session: tab.session,
                    title: tab.title.clone(),
                    dirty: tab.unsaved(),
                    current: active == Some(tab.session),
                    close_label: format!("Close {}", tab.title),
                })
                .collect(),
            new_model: Control::new(WindowAction::NewModel, "New model", "plus"),
            undo: manual.then_some(undo),
            redo: manual.then_some(redo),
            versions: active
                .filter(|&s| self.workspace(s).is_some_and(|w| w.versions))
                .and_then(|s| self.versions_view(s, 0))
                .map(|view| view.trigger),
            compare: active.and_then(|s| self.compare_button(s)),
            review: active.map(|s| self.review_status(s)),
            manual: self.manual_switch(),
            edit_copy: self
                .copies_to_edit(active)
                .then(|| Control::new(WindowAction::EditCopy, "Edit a copy", "duplicate")),
        }
    }

    #[must_use]
    pub const fn model_open(&self) -> ModelOpen {
        ModelOpen {
            dialog: "Open model",
            extensions: &["clp", "clm"],
        }
    }

    /// Where Save as and the where-to-keep-it prompt start; `None` for a
    /// session with no tab. A copy made to edit starts beside the model it
    /// was copied from.
    #[must_use]
    pub fn model_save(&self, session: SessionId) -> Option<ModelSave> {
        self.dialog_at(session, &["clp"])
    }

    /// Where Export model starts; `None` for a session with no tab.
    #[must_use]
    pub fn model_export(&self, session: SessionId) -> Option<ModelSave> {
        self.dialog_at(session, &["clm"])
    }

    fn dialog_at(
        &self,
        session: SessionId,
        extensions: &'static [&'static str],
    ) -> Option<ModelSave> {
        let tab = self.tab(session).ok()?;
        let file = tab.file.as_deref().or_else(|| self.copied_from(session));
        Some(ModelSave {
            directory: file
                .map(std::path::Path::new)
                .and_then(std::path::Path::parent)
                .filter(|dir| !dir.as_os_str().is_empty())
                .map_or_else(
                    || std::path::PathBuf::from("."),
                    std::path::Path::to_path_buf,
                ),
            file_name: file_name(file, &tab.title, extensions[0]),
            extensions,
        })
    }

    /// The artwork import buttons for the active session, shown with no
    /// model open too. They take what the File menu's entry takes: a live
    /// model outside mesh mode.
    #[must_use]
    pub fn artwork_import(&self) -> ArtworkImport {
        let active = self.active();
        ArtworkImport {
            control: Control::new(WindowAction::ImportArtwork, "Import artwork", "upload")
                .enabled(self.can_import_artwork(active)),
            title: None,
            dialog: "Import artwork",
            extensions: &["png", "tga", "webp"],
        }
    }

    fn can_import_artwork(&self, session: Option<SessionId>) -> bool {
        session.is_some_and(|s| editable(self, s).is_ok())
    }

    /// The menu bar for the active session: File and Edit as the web has
    /// them, with its command palette's entries a desktop menu bar carries.
    #[must_use]
    pub fn menus(&self) -> Menus {
        let active = self.active();
        let replica = active.and_then(|s| self.replica(s));
        let workspace = active.and_then(|s| self.workspace(s));
        let open = active.is_some();
        let (undo, redo) = self.undo_control(active);
        let export = active.map(|s| self.export_view(s));
        let export = Control::new(
            WindowAction::ExportPreview,
            export.as_ref().map_or("Export preview…", |e| e.label),
            "download",
        )
        .enabled(export.is_some_and(|e| e.enabled));
        let movable = active.and_then(|s| self.replica(s)).is_some_and(|r| {
            r.mode() == Mode::Arrange && !r.viewing_version() && movable_selection(r).is_some()
        });
        let manual = self.manual_mode();
        let mut opening = vec![
            Control::new(WindowAction::NewModel, "New model", "plus"),
            Control::new(WindowAction::OpenModel, "Open model…", "group"),
            Control::new(
                WindowAction::NewFromDrawing,
                if manual {
                    "New Character from Drawing…"
                } else {
                    "New Character…"
                },
                "spark",
            ),
            Control::new(WindowAction::RecentProjects, "Recent Projects…", "history"),
        ];
        if manual {
            opening.extend([
                Control::new(WindowAction::ImportLayers, "Import Layers…", "composite"),
                Control::new(WindowAction::ImportArtwork, "Import artwork…", "upload")
                    .enabled(self.can_import_artwork(active)),
            ]);
        }
        let mut saving = vec![
            Control::new(WindowAction::Save, "Save", "save").enabled(self.can_save(active)),
            Control::new(WindowAction::SaveAs, "Save as…", "save").enabled(open),
        ];
        match active.and_then(|s| self.accepted_version(s)) {
            Some(version) => saving.extend([
                Control::new(
                    WindowAction::ExportModel,
                    leak_label(format!("Export v{version} (accepted)…")),
                    "download",
                ),
                Control::new(WindowAction::ExportLive, "Export live model…", "download")
                    .enabled(open),
            ]),
            None => saving.push(
                Control::new(WindowAction::ExportModel, "Export model…", "download").enabled(open),
            ),
        }
        saving.extend([
            Control::new(
                WindowAction::ToggleCompressExports,
                "Compress exported textures",
                "composite",
            )
            .pressed(self.compress_exports()),
            Control::new(WindowAction::EditCopy, "Edit a copy", "duplicate")
                .enabled(self.copies_to_edit(active)),
            Control::new(WindowAction::NewVersion, "New version…", "history")
                .enabled(workspace.as_ref().is_some_and(|w| w.save_version)),
            export,
        ]);
        let manual_item =
            Control::new(WindowAction::ToggleManual, "Manual mode", "pen").pressed(manual);
        let settings = Control::new(WindowAction::Settings, "Settings…", "settings");
        let edit = if manual {
            vec![
                vec![undo, redo],
                vec![
                    Control::new(WindowAction::Duplicate, "Duplicate", "duplicate")
                        .enabled(movable),
                    Control::new(WindowAction::Delete, "Delete", "trash").enabled(movable),
                ],
                vec![manual_item, settings],
            ]
        } else {
            vec![
                vec![self.go_back_control(active)],
                vec![manual_item, settings],
            ]
        };
        Menus {
            file: vec![
                opening,
                saving,
                vec![Control::new(WindowAction::CloseTab, "Close tab", "close").enabled(open)],
            ],
            edit,
            view: self.view_menu(replica, workspace.as_ref()),
        }
    }

    /// Undo's place outside manual mode: back to the newest version, on
    /// undo's own shortcut.
    fn go_back_control(&self, active: Option<SessionId>) -> Control {
        let enabled = active.is_some_and(|s| {
            self.live(Some(s)) && !self.busy(s) && self.newest_version(s).is_some()
        });
        Control::new(
            WindowAction::Undo,
            leak_label(self.go_back_label(active)),
            "history",
        )
        .enabled(enabled)
    }

    fn view_menu(
        &self,
        replica: Option<&Replica>,
        workspace: Option<&Workspace>,
    ) -> Vec<Vec<Control>> {
        let chrome = self.canvas_chrome();
        let modes = replica.map(Replica::mode_buttons);
        let mode = |index: usize, mode, label| {
            let button = modes.as_ref().map(|m| &m[index]);
            Control::new(
                WindowAction::SetMode(mode),
                label,
                button.map_or("", |b| b.icon),
            )
            .enabled(button.is_some_and(|b| b.enabled))
            .pressed(button.is_some_and(|b| b.pressed))
        };
        let tools = chrome.tools.unwrap_or_else(|| {
            [
                Control::new(WindowAction::SelectTool, "Select and move", "select").enabled(false),
                Control::new(WindowAction::HandTool, "Pan", "hand").enabled(false),
            ]
        });
        let open = replica.is_some();
        let look = self.look_tool();
        let (modes, tools) = if self.manual_mode() {
            (
                vec![
                    mode(0, Mode::Arrange, "Arrange the model"),
                    mode(1, Mode::Mesh, "Edit mesh on artwork"),
                    mode(2, Mode::Record, "Record parameter keypoints"),
                ],
                tools.to_vec(),
            )
        } else {
            (
                Vec::new(),
                vec![
                    Control::new(WindowAction::Look, "Look", "select")
                        .pressed(look == LookTool::Look)
                        .enabled(open),
                    Control::new(WindowAction::Nudge, "Nudge", "arrow")
                        .pressed(look == LookTool::Nudge)
                        .enabled(open),
                    Control::new(WindowAction::Inspect, "Inspect", "search")
                        .pressed(self.inspect_open())
                        .enabled(open),
                ],
            )
        };
        let mut groups = vec![
            modes,
            tools,
            vec![
                Control::new(WindowAction::Fit, "Fit model in view", "fit").enabled(open),
                chrome.zoom.zoom_in.enabled(open),
                chrome.zoom.zoom_out.enabled(open),
                chrome.grid.enabled(open && chrome.grid.enabled),
            ],
            vec![
                chrome.focus,
                Control::new(WindowAction::ShowReview, "Show review", "comment").enabled(open),
                Control::new(
                    WindowAction::Comment,
                    if replica.and_then(Replica::selection).is_some() {
                        "Comment on selection"
                    } else {
                        "Comment on the model"
                    },
                    "comment",
                )
                .enabled(open),
                Control::new(WindowAction::ShowShortcuts, "Keyboard shortcuts", "help")
                    .enabled(open),
            ],
            vec![
                Control::new(WindowAction::ResetPose, "Reset pose", "reset")
                    .enabled(workspace.is_some_and(|w| w.reset_pose)),
                Control::new(WindowAction::ConnectAgent, "Connect an agent…", "spark"),
            ],
        ];
        groups.retain(|group| !group.is_empty());
        groups
    }

    /// The status bar for the active session.
    #[must_use]
    pub fn status_bar(&self) -> StatusBar {
        let active = self.active();
        let title = active
            .and_then(|s| self.tab(s).ok())
            .map_or_else(|| "No model open".to_owned(), |tab| tab.title.clone());
        let shown = active.and_then(|s| self.shown(s));
        let selection = shown.and_then(|replica| {
            let node = replica.selection()?;
            let name = replica.node_info(node).map_or_else(
                || {
                    let id = node.to_string();
                    id.rsplit('/').next().unwrap_or(&id).to_owned()
                },
                |info| info.name,
            );
            Some(if self.manual_mode() {
                name
            } else {
                part_label(&name)
            })
        });
        StatusBar {
            title,
            selection,
            save: active
                .filter(|&s| self.tab(s).is_ok())
                .map(|s| self.save_state(Some(s))),
        }
    }

    /// The modes, tools, zoom and hints over the active session's viewport.
    #[must_use]
    pub fn canvas_chrome(&self) -> CanvasChrome {
        let active = self.active();
        let replica = active.and_then(|s| self.replica(s));
        let shown = active.and_then(|s| self.shown(s));
        let mesh = replica.is_some_and(|r| r.mode() == Mode::Mesh);
        let covered = replica.is_none() || mesh;
        let tool = self.tool;
        let document = active
            .and_then(|s| self.tab(s).ok())
            .map(|tab| tab.title.clone());
        let manual = self.manual_mode();
        // The review room names the selection in the status bar alone.
        let scene_label = shown.filter(|_| !covered && manual).map(|r| {
            let whole = || match (&document, r.status().viewing) {
                (Some(name), Some(viewing)) => format!("{name} · v{}", viewing.version),
                (Some(name), None) => name.clone(),
                (None, _) => r.title().to_owned(),
            };
            let name = r
                .selection()
                .and_then(|node| r.node_info(node))
                .map_or_else(whole, |info| info.name);
            format!("SCENE / {name}")
        });
        CanvasChrome {
            modes: replica.filter(|_| manual).map(Replica::mode_buttons),
            scene_label,
            tools: (!covered && manual).then(|| {
                [
                    Control::new(WindowAction::SelectTool, "Select and move", "select")
                        .pressed(tool == Tool::Select),
                    Control::new(WindowAction::HandTool, "Pan", "hand").pressed(tool == Tool::Hand),
                ]
            }),
            look: (!covered && !manual).then(|| {
                let look = self.look_tool();
                [
                    Control::new(WindowAction::Look, "Look", "select")
                        .pressed(look == LookTool::Look),
                    Control::new(WindowAction::Nudge, "Nudge", "arrow")
                        .pressed(look == LookTool::Nudge),
                ]
            }),

            grid: Control::new(WindowAction::ToggleGrid, "Show grid", "grid")
                .pressed(self.grid)
                .enabled(!mesh),
            focus: Control::new(WindowAction::FocusMode, "Focus mode", "panel")
                .pressed(replica.is_some() && self.chosen.focus)
                .enabled(replica.is_some()),
            zoom: ZoomTools {
                zoom_out: Control::new(WindowAction::ZoomOut, "Zoom out", "minus"),
                readout: format!("{}%", shown.map_or(100, Replica::zoom_percent)),
                readout_title: "Fit model in view",
                zoom_in: Control::new(WindowAction::ZoomIn, "Zoom in", "plus"),
                fit: Control::new(WindowAction::Fit, "Fit model", "fit").enabled(replica.is_some()),
            },
            hint: replica.map(|_| CanvasHint {
                key: "Space",
                key_text: "+ drag to pan",
                wheel_text: "Scroll to zoom",
                over_mesh: mesh,
            }),
            welcome: replica.is_none().then(|| Welcome {
                eyebrow: "REAL-TIME 2.5D CHARACTER ENGINE",
                headline: ["Your characters,", "brought to life."],
                drop_title: "Drop a character drawing here",
                drop_text: "One picture is enough. Catchlight splits it into layers and rigs it.",
                create: Control::new(
                    WindowAction::NewFromDrawing,
                    "Create from a drawing…",
                    "spark",
                ),
                actions: [
                    Control::new(WindowAction::OpenModel, "Open a model", "group"),
                    Control::new(WindowAction::NewModel, "Start an empty model", "plus"),
                    Control::new(WindowAction::ImportLayers, "Import layers…", "composite"),
                ],
                footnote: "A .clp project, a .clm model or a See-through PSD dropped anywhere \
                           opens too.",
            }),
        }
    }

    /// A prompt's title, text and answers, so every kind renders the same
    /// way.
    #[must_use]
    pub fn prompt_wording(&self, prompt: &Prompt) -> PromptWording {
        use Emphasis::{Danger, Plain, Primary};
        let answer = |a: Answer| Choice::Answer(a);
        match &prompt.kind {
            PromptKind::UnsavedChanges { title, .. } => PromptWording {
                title: "Save your changes?",
                text: format!("“{title}” has changes that haven’t been saved."),
                warning: None,
                answers: if self.quitting {
                    vec![
                        button(answer(Answer::Save), "Save and quit", Primary),
                        button(answer(Answer::KeepEditing), "Keep editing", Plain),
                        button(answer(Answer::Discard), "Quit without saving", Danger),
                    ]
                } else {
                    vec![
                        button(answer(Answer::Save), "Save and close", Primary),
                        button(answer(Answer::KeepEditing), "Keep editing", Plain),
                        button(answer(Answer::Discard), "Close without saving", Danger),
                    ]
                },
                dismiss: Answer::KeepEditing,
                file_name: None,
                extensions: &[],
                help: Vec::new(),
            },
            PromptKind::SaveLocation { session, title } => PromptWording {
                title: "Save the model",
                text: "A .clp project keeps the model and its artwork, and saves itself as \
                       you edit."
                    .to_owned(),
                warning: None,
                answers: vec![
                    button(Choice::SaveDialog, "Save model", Primary),
                    button(answer(Answer::Cancel), "Cancel", Plain),
                ],
                dismiss: Answer::Cancel,
                file_name: Some(
                    self.model_save(*session)
                        .map_or_else(|| file_name(None, title, "clp"), |save| save.file_name),
                ),
                extensions: &["clp"],
                help: Vec::new(),
            },
            PromptKind::CharacterLocation { title, .. } => PromptWording {
                title: "Save the new character",
                text: "A .clp project keeps the character, everything made for it and every \
                       paid reply as it arrives. Choose where it goes before anything is made."
                    .to_owned(),
                warning: None,
                answers: vec![
                    button(Choice::SaveDialog, "Choose where…", Primary),
                    button(answer(Answer::Cancel), "Cancel", Plain),
                ],
                dismiss: Answer::Cancel,
                file_name: Some(file_name(None, title, "clp")),
                extensions: &["clp"],
                help: Vec::new(),
            },
            PromptKind::SaveFailed { title, problem, .. } => PromptWording {
                title: "Your last changes are not saved",
                text: format!("“{title}” could not be saved: {problem}"),
                warning: None,
                answers: vec![
                    button(answer(Answer::KeepEditing), "Keep editing", Plain),
                    button(
                        answer(Answer::Discard),
                        if self.quitting {
                            "Quit without saving"
                        } else {
                            "Close without saving"
                        },
                        Danger,
                    ),
                ],
                dismiss: Answer::KeepEditing,
                file_name: None,
                extensions: &[],
                help: Vec::new(),
            },
            PromptKind::OpenElsewhere { title, holder, .. } => PromptWording {
                title: "Open it here anyway?",
                text: format!(
                    "“{title}” is open in {}. Open it here anyway? If both keep editing, one of \
                     them will fail to save.",
                    crate::workbench::holder_name(holder)
                ),
                warning: None,
                answers: vec![
                    button(answer(Answer::Keep), "Keep read-only", Plain),
                    button(answer(Answer::TakeOver), "Open here anyway", Danger),
                ],
                dismiss: Answer::Keep,
                file_name: None,
                extensions: &[],
                help: Vec::new(),
            },
            PromptKind::MeshDraft { session, .. } => {
                let stale = self
                    .replica(*session)
                    .and_then(Replica::mesh)
                    .is_some_and(crate::MeshMode::stale);
                PromptWording {
                    title: "Finish your mesh edit",
                    text: "Apply your mesh changes before continuing, or discard this draft. \
                           Your artwork and existing poses are preserved when you apply."
                        .to_owned(),
                    warning: stale.then_some(
                        "The model changed while this draft was open. Reload it before applying.",
                    ),
                    answers: vec![
                        button(answer(Answer::KeepEditing), "Keep editing", Plain),
                        button(answer(Answer::Discard), "Discard draft", Plain),
                        AnswerButton {
                            enabled: !stale,
                            ..button(answer(Answer::Apply), "Apply & continue", Primary)
                        },
                    ],
                    dismiss: Answer::KeepEditing,
                    file_name: None,
                    extensions: &[],
                    help: Vec::new(),
                }
            }
            PromptKind::Panel { question, .. } => match question {
                Question::Shortcuts => PromptWording {
                    title: "Keyboard shortcuts",
                    text: "Use Ctrl on Windows and Linux, or ⌘ on macOS.".to_owned(),
                    warning: None,
                    answers: vec![button(answer(Answer::Cancel), "Close", Primary)],
                    dismiss: Answer::Cancel,
                    file_name: None,
                    extensions: &[],
                    help: help_rows(),
                },
                Question::ExportLocation(q) => PromptWording {
                    title: q.title,
                    text: "Save the current view as PNG.".to_owned(),
                    warning: None,
                    answers: vec![
                        button(Choice::SaveDialog, "Export", Primary),
                        button(answer(Answer::Cancel), "Cancel", Plain),
                    ],
                    dismiss: Answer::Cancel,
                    file_name: Some(q.name.clone()),
                    extensions: q.extensions,
                    help: Vec::new(),
                },
                Question::Nonstandard(q) => PromptWording {
                    title: q.title,
                    text: q.text.clone(),
                    warning: None,
                    answers: vec![
                        button(answer(Answer::Cancel), "Cancel", Plain),
                        button(answer(Answer::Keep), q.keep, Primary),
                    ],
                    dismiss: Answer::Cancel,
                    file_name: None,
                    extensions: &[],
                    help: Vec::new(),
                },
                Question::StandardVisemes(q) => PromptWording {
                    title: q.title,
                    text: q.text.clone(),
                    warning: None,
                    answers: vec![
                        button(answer(Answer::Cancel), "Cancel", Plain),
                        button(answer(Answer::Replace), q.replace, Danger),
                        button(answer(Answer::Keep), q.keep, Primary),
                    ],
                    dismiss: Answer::Cancel,
                    file_name: None,
                    extensions: &[],
                    help: Vec::new(),
                },
            },
        }
    }
}

impl Workbench {
    /// Runs a window control on the active tab; refused while a prompt
    /// waits. A refusal from the action itself is already a notice where
    /// the action posts one.
    pub fn window_action(&mut self, action: WindowAction) -> Result<Ran, Refusal> {
        let active = self.active();
        self.no_prompt(active)?;
        self.manual_only(action)?;
        let needs = || Refusal::new(ErrorCode::NoSession, "no model is open");
        let session = active.ok_or_else(needs);
        let shown = |wb: &mut Self, change: fn(&mut Replica)| -> Result<Ran, Refusal> {
            let session = active.ok_or_else(needs)?;
            if let Some(replica) = wb.shown_mut(session) {
                change(replica);
            }
            wb.camera_moved(session);
            Ok(Ran::Done)
        };
        let window = |wb: &mut Self, change: fn(&mut Self)| -> Result<Ran, Refusal> {
            active.ok_or_else(needs)?;
            change(wb);
            Ok(Ran::Done)
        };
        let live = |wb: &mut Self, change: fn(&mut Replica)| -> Result<Ran, Refusal> {
            let session = active.ok_or_else(needs)?;
            if let Some(replica) = wb.replica_mut(session) {
                change(replica);
            }
            Ok(Ran::Done)
        };
        match action {
            WindowAction::OpenModel
            | WindowAction::SaveAs
            | WindowAction::ExportModel
            | WindowAction::ImportArtwork
            | WindowAction::NewVersion
            | WindowAction::ExportLive => Ok(Ran::Window),
            WindowAction::NewModel => self.new_tab().map(|()| Ran::Done),
            // Outside manual mode a character starts from its brief, which
            // takes a drawing or layers.
            WindowAction::NewFromDrawing | WindowAction::ImportLayers if !self.manual_mode() => {
                self.open_new_brief();
                Ok(Ran::Done)
            }
            WindowAction::NewFromDrawing => {
                self.open_new_character(Target::File(DRAWING.to_owned()));
                Ok(Ran::Done)
            }
            WindowAction::ImportLayers => {
                self.open_new_character(Target::Layers);
                Ok(Ran::Done)
            }
            WindowAction::RecentProjects => {
                self.open_recent_projects();
                Ok(Ran::Done)
            }
            WindowAction::Save => self.save(session?).map(|_| Ran::Done),
            WindowAction::EditCopy => self.edit_copy(session?).map(|_| Ran::Done),
            WindowAction::ExportPreview => self.export_preview(session?).map(|()| Ran::Done),
            WindowAction::CloseTab => self.close(session?).map(|()| Ran::Done),
            WindowAction::Undo if !self.manual_mode() => {
                self.go_back_to_newest(session?).map(|_| Ran::Done)
            }
            WindowAction::Undo => self.undo(session?).map(|()| Ran::Done),
            WindowAction::Redo => self.redo(session?).map(|()| Ran::Done),
            WindowAction::Duplicate => self.duplicate_selected(session?).map(|()| Ran::Done),
            WindowAction::Delete => self.delete_selected(session?).map(|()| Ran::Done),
            WindowAction::SetMode(mode) => self.set_mode(session?, mode).map(|()| Ran::Done),
            WindowAction::ZoomOut => shown(self, Replica::zoom_out),
            WindowAction::ZoomIn => shown(self, Replica::zoom_in),
            WindowAction::Fit => shown(self, |r| {
                r.fit_view();
            }),
            WindowAction::ToggleGrid => window(self, Self::toggle_grid),
            WindowAction::SelectTool => window(self, |wb| wb.set_tool(Tool::Select)),
            WindowAction::HandTool => window(self, |wb| wb.set_tool(Tool::Hand)),
            WindowAction::ShowReview => window(self, Self::show_review),
            WindowAction::FocusMode => window(self, Self::toggle_focus),
            WindowAction::ResetPose if self.manual_mode() => live(self, Replica::reset_pose),
            WindowAction::ResetPose => {
                self.reset_shown_pose(session?);
                Ok(Ran::Done)
            }
            WindowAction::Comment => {
                let session = session?;
                self.comment_on_selection(session)?;
                window(self, Self::show_review)
            }
            WindowAction::ShowShortcuts => {
                self.ask(session?, Question::Shortcuts);
                Ok(Ran::Done)
            }
            WindowAction::SendReview => self.send_review(session?).map(|_| Ran::Done),
            WindowAction::BackToCurrent => self.back_to_current(session?).map(|()| Ran::Done),
            WindowAction::RestoreVersion => self.restore_version(session?).map(|_| Ran::Done),
            WindowAction::CommandPalette => {
                self.palette = true;
                self.changes.bump();
                Ok(Ran::Done)
            }
            WindowAction::ToggleCompressExports => {
                self.set_compress_exports(!self.compress_exports());
                Ok(Ran::Done)
            }
            WindowAction::ToggleManual => self
                .set_manual_mode(!self.manual_mode())
                .map(|()| Ran::Done)
                .inspect_err(|refusal| {
                    self.notify(
                        crate::notices::NoticeLevel::Warning,
                        active,
                        refusal.message.clone(),
                    );
                }),
            WindowAction::Look => {
                self.choose_look_tool(LookTool::Look);
                Ok(Ran::Done)
            }
            WindowAction::Nudge => {
                self.choose_look_tool(LookTool::Nudge);
                Ok(Ran::Done)
            }
            WindowAction::Inspect => {
                self.toggle_inspect();
                Ok(Ran::Done)
            }
            WindowAction::ConnectAgent => {
                self.open_connect();
                Ok(Ran::Done)
            }
            WindowAction::Settings => {
                self.open_settings();
                Ok(Ran::Done)
            }
        }
    }
}

/// A menu label made at run time, kept for the life of the program as the
/// fixed labels are. Few are made: one per version number named.
fn leak_label(text: String) -> &'static str {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock, PoisonError};
    static LABELS: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut labels = LABELS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(&label) = labels.get(text.as_str()) {
        return label;
    }
    let label: &'static str = Box::leak(text.into_boxed_str());
    labels.insert(label);
    label
}
