//! The window around the panels as plain data: the toolbar, the menus, the
//! status bar, the canvas's chrome and the prompts' wording. Views render
//! these and hold only UI state such as sizes, scroll and typed text.
//!
//! The React editor's assembled window is the record of what each shows and
//! when (packages/editor-web/src/editor/CatchlightEditor.tsx).

use catchlight_editor_protocol::{ErrorCode, SessionId};

use crate::modes::record::ModeButton;
use crate::modes::workspace::Workspace;
use crate::panels::Question;
use crate::panels::review::ReviewStatus;
use crate::panels::structure::{editable, movable_selection};
use crate::panels::versions::Trigger;
use crate::panels::versions::VIEWING_STATE;
use crate::prompts::{Answer, Prompt, PromptKind};
use crate::tools::Tool;
use crate::{Mode, Refusal, Replica, Workbench};

/// Why undo and redo wait.
pub const HISTORY_WAITS: &str = "Undo and redo wait until the artwork import finishes.";

/// A key with its modifiers, printed for the platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcut {
    /// Command on macOS, Control elsewhere.
    pub command: bool,
    pub shift: bool,
    /// Option on macOS.
    pub alt: bool,
    pub key: &'static str,
}

impl Shortcut {
    const fn key(key: &'static str) -> Self {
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
    ImportLayers,
    ImportArtwork,
    Save,
    SaveAs,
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
    /// [`Replica::toggle_focus`].
    FocusMode,
    /// The guarded [`Workbench::close`] of the active tab.
    CloseTab,
    /// Opens the versions menu's save field.
    SaveVersion,
    /// The guarded [`Workbench::set_mode`].
    SetMode(Mode),
    /// [`Replica::reset_pose`].
    ResetPose,
}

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
    const fn new(action: WindowAction, label: &'static str, icon: &'static str) -> Self {
        Self {
            action,
            label,
            icon,
            enabled: true,
            pressed: None,
            shortcut: None,
        }
    }

    const fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }

    const fn pressed(self, pressed: bool) -> Self {
        Self {
            pressed: Some(pressed),
            ..self
        }
    }

    const fn shortcut(self, shortcut: Shortcut) -> Self {
        Self {
            shortcut: Some(shortcut),
            ..self
        }
    }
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
    /// Shows the unsaved mark.
    pub dirty: bool,
    pub current: bool,
    /// The close button's label, as in "Close lan".
    pub close_label: String,
}

/// The line beside the save button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveState {
    pub text: &'static str,
    /// Shows the unsaved mark.
    pub dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toolbar {
    pub tabs: Vec<ModelTab>,
    /// "New model", beside the tabs.
    pub new_model: Control,
    pub undo: Control,
    pub redo: Control,
    /// The saved-versions menu's trigger; the list is
    /// [`Workbench::versions_view`]. Only for a live model.
    pub versions: Option<Trigger>,
    /// The agent's state and the send button; opening it is
    /// [`WindowAction::ShowReview`].
    pub review: Option<ReviewStatus>,
    pub save_state: SaveState,
    pub save: Control,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusBar {
    /// The model's title, or "No model open".
    pub title: String,
    /// "selected" and the node's last path segment, or "Nothing selected".
    pub selection: String,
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
    /// `None` while mesh mode's canvas covers it.
    pub scene_label: Option<String>,
    /// Select and Hand; `None` while mesh mode's canvas covers them.
    pub tools: Option<[Control; 2]>,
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
}

const fn button(choice: Choice, label: &'static str, emphasis: Emphasis) -> AnswerButton {
    AnswerButton {
        choice,
        label,
        emphasis,
        enabled: true,
    }
}

/// A storage key's last segment, or the title with the model extension
/// (packages/editor-web/src/lib/file-save.tsx:99).
fn file_name(file: Option<&str>, title: &str) -> String {
    file.and_then(|key| key.rsplit('/').next())
        .filter(|name| !name.is_empty())
        .map_or_else(
            || {
                if title.is_empty() {
                    "untitled.clm".to_owned()
                } else if title.ends_with(".clm") {
                    title.to_owned()
                } else {
                    format!("{title}.clm")
                }
            },
            str::to_owned,
        )
}

impl Replica {
    /// Whether the dot grid is on: the backdrop, or in mesh mode the
    /// backdrop it returns to.
    #[must_use]
    pub fn grid_shown(&self) -> bool {
        let background = self.mesh().map_or_else(
            || self.scene().lock().background(),
            |mesh| mesh.stash.background,
        );
        background == crate::Background::Dots
    }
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
    fn live(&self, session: Option<SessionId>) -> bool {
        session
            .and_then(|s| self.replica(s))
            .is_some_and(|r| !r.viewing_version())
    }

    /// The line beside the save button for a session, or none open.
    #[must_use]
    pub fn save_state(&self, session: Option<SessionId>) -> SaveState {
        let Some(session) = session else {
            return SaveState {
                text: "No model open",
                dirty: false,
            };
        };
        let draft = self
            .replica(session)
            .and_then(Replica::mesh)
            .is_some_and(crate::MeshMode::dirty);
        let dirty = self.tab(session).is_ok_and(|tab| tab.dirty);
        SaveState {
            text: if self.viewing(session).is_some() {
                VIEWING_STATE
            } else if draft {
                "Mesh draft · not applied"
            } else if dirty {
                "Unsaved changes"
            } else {
                "All changes saved"
            },
            dirty: draft || dirty,
        }
    }

    fn undo_control(&self, active: Option<SessionId>) -> (Control, Control) {
        let can = |f: fn(&Self, SessionId) -> bool| active.is_some_and(|s| f(self, s));
        (
            Control::new(WindowAction::Undo, "Undo", "undo")
                .enabled(can(Self::can_undo))
                .shortcut(Shortcut::command("Z")),
            Control::new(WindowAction::Redo, "Redo", "redo")
                .enabled(can(Self::can_redo))
                .shortcut(Shortcut::command("Z").shift()),
        )
    }

    /// The toolbar for the active session.
    #[must_use]
    pub fn toolbar(&self) -> Toolbar {
        let active = self.active();
        let (undo, redo) = self.undo_control(active);
        Toolbar {
            tabs: self
                .tabs()
                .iter()
                .map(|tab| ModelTab {
                    session: tab.session,
                    title: tab.title.clone(),
                    dirty: tab.dirty,
                    current: active == Some(tab.session),
                    close_label: format!("Close {}", tab.title),
                })
                .collect(),
            new_model: Control::new(WindowAction::NewModel, "New model", "plus"),
            undo,
            redo,
            versions: active
                .filter(|&s| self.replica(s).is_some_and(|r| r.workspace().versions))
                .and_then(|s| self.versions_view(s, 0))
                .map(|view| view.trigger),
            review: active.map(|s| self.review_status(s)),
            save_state: self.save_state(active),
            save: Control::new(WindowAction::Save, "Save model", "save")
                .enabled(self.live(active))
                .shortcut(Shortcut::command("S")),
        }
    }

    /// The menu bar for the active session: File and Edit as the web has
    /// them, with its command palette's entries a desktop menu bar carries.
    #[must_use]
    pub fn menus(&self) -> Menus {
        let active = self.active();
        let replica = active.and_then(|s| self.replica(s));
        let workspace = replica.map(Replica::workspace);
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
        Menus {
            file: vec![
                vec![
                    Control::new(WindowAction::NewModel, "New model", "plus"),
                    Control::new(WindowAction::OpenModel, "Open model…", "group")
                        .shortcut(Shortcut::command("O")),
                    Control::new(WindowAction::ImportLayers, "Import from layers…", "spark"),
                    Control::new(WindowAction::ImportArtwork, "Import artwork…", "upload")
                        .enabled(active.is_some_and(|s| editable(self, s).is_ok())),
                ],
                vec![
                    Control::new(WindowAction::Save, "Save", "save")
                        .enabled(self.live(active))
                        .shortcut(Shortcut::command("S")),
                    Control::new(WindowAction::SaveAs, "Save as…", "save")
                        .enabled(open)
                        .shortcut(Shortcut::command("S").shift()),
                    Control::new(WindowAction::SaveVersion, "Save version…", "history")
                        .enabled(workspace.as_ref().is_some_and(|w| w.save_version))
                        .shortcut(Shortcut::command("S").alt()),
                    export,
                ],
                vec![
                    Control::new(WindowAction::CloseTab, "Close tab", "close")
                        .enabled(open)
                        .shortcut(Shortcut::command("W")),
                ],
            ],
            edit: vec![
                vec![undo, redo],
                vec![
                    Control::new(WindowAction::Duplicate, "Duplicate", "duplicate")
                        .enabled(movable)
                        .shortcut(Shortcut::command("D")),
                    Control::new(WindowAction::Delete, "Delete", "trash")
                        .enabled(movable)
                        .shortcut(Shortcut::key("⌫")),
                ],
            ],
            view: self.view_menu(replica, workspace.as_ref()),
        }
    }

    fn view_menu(
        &self,
        replica: Option<&Replica>,
        workspace: Option<&Workspace>,
    ) -> Vec<Vec<Control>> {
        let chrome = self.canvas_chrome();
        let modes = replica.map(Replica::mode_buttons);
        let mode = |index: usize, mode, label, key| {
            let button = modes.as_ref().map(|m| &m[index]);
            let control = Control::new(
                WindowAction::SetMode(mode),
                label,
                button.map_or("", |b| b.icon),
            )
            .enabled(button.is_some_and(|b| b.enabled))
            .pressed(button.is_some_and(|b| b.pressed));
            match key {
                Some(key) => control.shortcut(Shortcut::key(key)),
                None => control,
            }
        };
        let tools = chrome.tools.unwrap_or_else(|| {
            [
                Control::new(WindowAction::SelectTool, "Select and move", "select")
                    .enabled(false)
                    .shortcut(Shortcut::key("V")),
                Control::new(WindowAction::HandTool, "Pan", "hand")
                    .enabled(false)
                    .shortcut(Shortcut::key("H")),
            ]
        });
        let open = replica.is_some();
        vec![
            vec![
                mode(0, Mode::Arrange, "Arrange the model", None),
                mode(1, Mode::Mesh, "Edit mesh on artwork", Some("M")),
                mode(2, Mode::Record, "Record parameter keypoints", Some("R")),
            ],
            tools.to_vec(),
            vec![
                Control::new(WindowAction::Fit, "Fit model in view", "fit")
                    .enabled(open)
                    .shortcut(Shortcut::key("F")),
                chrome.zoom.zoom_in.enabled(open),
                chrome.zoom.zoom_out.enabled(open),
                chrome.grid.enabled(open && chrome.grid.enabled),
            ],
            vec![
                chrome.focus,
                Control::new(WindowAction::ShowReview, "Show review", "comment").enabled(open),
            ],
            vec![
                Control::new(WindowAction::ResetPose, "Reset pose", "reset")
                    .enabled(workspace.is_some_and(|w| w.reset_pose)),
            ],
        ]
    }

    /// The status bar for the active session.
    #[must_use]
    pub fn status_bar(&self) -> StatusBar {
        let active = self.active();
        let title = active
            .and_then(|s| self.tab(s).ok())
            .map_or_else(|| "No model open".to_owned(), |tab| tab.title.clone());
        let selected = active
            .and_then(|s| self.shown(s))
            .and_then(Replica::selection)
            .map(ToString::to_string);
        StatusBar {
            title,
            selection: selected.map_or_else(
                || "Nothing selected".to_owned(),
                |node| format!("selected {}", node.rsplit('/').next().unwrap_or(&node)),
            ),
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
        let tool = shown.map_or(Tool::Select, Replica::tool);
        let scene_label = shown.filter(|_| !covered).map(|r| {
            let name = r
                .selection()
                .and_then(|node| r.node_info(node))
                .map_or_else(|| r.title().to_owned(), |info| info.name);
            format!("SCENE / {name}")
        });
        CanvasChrome {
            modes: replica.map(Replica::mode_buttons),
            scene_label,
            tools: (!covered).then(|| {
                [
                    Control::new(WindowAction::SelectTool, "Select and move", "select")
                        .pressed(tool == Tool::Select)
                        .shortcut(Shortcut::key("V")),
                    Control::new(WindowAction::HandTool, "Pan", "hand")
                        .pressed(tool == Tool::Hand)
                        .shortcut(Shortcut::key("H")),
                ]
            }),
            grid: Control::new(WindowAction::ToggleGrid, "Show grid", "grid")
                .pressed(shown.is_none_or(Replica::grid_shown))
                .enabled(!mesh)
                .shortcut(Shortcut::key("G")),
            focus: Control::new(WindowAction::FocusMode, "Focus mode", "panel")
                .pressed(replica.is_some_and(|r| r.workspace().focus))
                .enabled(replica.is_some())
                .shortcut(Shortcut::key("F").shift()),
            zoom: ZoomTools {
                zoom_out: Control::new(WindowAction::ZoomOut, "Zoom out", "minus")
                    .shortcut(Shortcut::key("-")),
                readout: format!("{}%", shown.map_or(100, Replica::zoom_percent)),
                readout_title: "Fit model in view",
                zoom_in: Control::new(WindowAction::ZoomIn, "Zoom in", "plus")
                    .shortcut(Shortcut::key("+")),
                fit: Control::new(WindowAction::Fit, "Fit model", "fit")
                    .enabled(replica.is_some())
                    .shortcut(Shortcut::key("F")),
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
                actions: [
                    Control::new(WindowAction::NewModel, "Create a model", "plus"),
                    Control::new(WindowAction::OpenModel, "Open a model", "group"),
                    Control::new(WindowAction::ImportLayers, "Import from layers", "spark"),
                ],
                footnote: "Or drop a .clm file or a See-through PSD anywhere on the canvas",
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
                answers: vec![
                    button(answer(Answer::Save), "Save and close", Primary),
                    button(answer(Answer::KeepEditing), "Keep editing", Plain),
                    button(answer(Answer::Discard), "Close without saving", Danger),
                ],
                dismiss: Answer::KeepEditing,
                file_name: None,
                extensions: &[],
            },
            PromptKind::SaveLocation { session, title } => PromptWording {
                title: "Save a copy",
                text: "Your .clm file contains the complete model and its artwork.".to_owned(),
                warning: None,
                answers: vec![
                    button(Choice::SaveDialog, "Save model", Primary),
                    button(answer(Answer::Cancel), "Cancel", Plain),
                ],
                dismiss: Answer::Cancel,
                file_name: Some(file_name(
                    self.tab(*session).ok().and_then(|tab| tab.file.as_deref()),
                    title,
                )),
                extensions: &["clm"],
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
                }
            }
            PromptKind::Panel { question, .. } => match question {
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
                },
            },
        }
    }
}
