//! The command palette: the commands the window offers in its current
//! state, then the model's nodes, filtered as the person types. The view
//! holds the typed text and the highlighted row and shows what
//! [`Workbench::palette`] gives (the web's `CommandPalette` in
//! packages/editor-web/src/editor/dialogs.tsx, fed by the `commands` list in
//! CatchlightEditor.tsx).

use catchlight_editor_protocol::{ErrorCode, NodeId, TreeNode};

use crate::chrome::{Ran, Shortcut, WindowAction, shortcut};
use crate::panels::review::Counts;
use crate::panels::review::view::kind_icon;
use crate::panels::structure::{editable, kind_label, root_of, tree_of};
use crate::{Mode, Refusal, Replica, Workbench};

/// What choosing a row does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteRun {
    Action(WindowAction),
    /// Selects the node in the model on show.
    Select(NodeId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    /// Names the row across queries and revisions, so a highlight can stay
    /// on it as the list changes.
    pub id: String,
    pub label: String,
    pub detail: String,
    pub icon: &'static str,
    pub shortcut: Option<Shortcut>,
    /// A disabled command is never among the results.
    pub enabled: bool,
    pub run: PaletteRun,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    pub title: &'static str,
    pub placeholder: &'static str,
    /// The field's and the list's accessible names.
    pub field_label: &'static str,
    pub list_label: &'static str,
    /// Enabled commands, then nodes in tree order, each matching the query.
    pub results: Vec<PaletteEntry>,
    /// The empty state's title and text, when nothing matches.
    pub empty: Option<(&'static str, &'static str)>,
}

fn command(
    action: WindowAction,
    label: &str,
    detail: &str,
    icon: &'static str,
    enabled: bool,
) -> PaletteEntry {
    PaletteEntry {
        id: format!("action {action:?}"),
        label: label.to_owned(),
        detail: detail.to_owned(),
        icon,
        shortcut: shortcut(action),
        enabled,
        run: PaletteRun::Action(action),
    }
}

fn nodes(node: &TreeNode, into: &mut Vec<PaletteEntry>) {
    into.push(PaletteEntry {
        id: format!("node {}", node.id),
        label: node.name.clone(),
        detail: kind_label(node.kind).to_owned(),
        icon: kind_icon(node.kind),
        shortcut: None,
        enabled: true,
        run: PaletteRun::Select(node.id.clone()),
    });
    for child in &node.children {
        nodes(child, into);
    }
}

/// The web's match: the query, ignoring case, anywhere in the label and
/// detail joined by a space. The order stays as listed.
fn matches(entry: &PaletteEntry, query: &str) -> bool {
    format!("{} {}", entry.label, entry.detail)
        .to_lowercase()
        .contains(&query.to_lowercase())
}

impl Workbench {
    #[must_use]
    pub const fn palette_open(&self) -> bool {
        self.palette
    }

    /// Escape, or a click outside.
    pub fn close_palette(&mut self) {
        if self.palette {
            self.palette = false;
            self.changes.bump();
        }
    }

    /// Every command, in the web's order, with whether it can run now.
    #[must_use]
    pub fn palette_commands(&self) -> Vec<PaletteEntry> {
        let active = self.active();
        let open = active.is_some();
        let replica = active.and_then(|s| self.replica(s));
        let workspace = active.and_then(|s| self.workspace(s));
        let mode = replica.map(Replica::mode);
        let viewing = replica.is_some_and(Replica::viewing_version);
        let unsent = replica.map_or(0, |r| Counts::of(&r.review()).unsent);
        let mesh_enabled = replica.is_some_and(|r| r.mode_buttons()[1].enabled);
        let mesh = mode == Some(Mode::Mesh);
        let mut commands = vec![
            command(
                WindowAction::OpenModel,
                "Open model…",
                "Open a .clp project or a .clm model",
                "group",
                true,
            ),
            command(
                WindowAction::NewModel,
                "New model",
                "Start with an empty canvas",
                "plus",
                true,
            ),
            command(
                WindowAction::Save,
                "Save model",
                "Keep every edit in a .clp project",
                "save",
                self.can_save(active),
            ),
            if self.manual_mode() {
                command(
                    WindowAction::NewFromDrawing,
                    "New Character from Drawing…",
                    "Split one drawing into layers and rig it",
                    "spark",
                    true,
                )
            } else {
                command(
                    WindowAction::NewFromDrawing,
                    "New Character…",
                    "Give your agent a drawing or layers and a few words",
                    "spark",
                    true,
                )
            },
            command(
                WindowAction::RecentProjects,
                "Recent Projects…",
                "Reopen a project you saved or opened lately",
                "history",
                true,
            ),
            command(
                WindowAction::ImportLayers,
                "Import Layers…",
                "Rig a See-through PSD or folder of layers",
                "composite",
                true,
            ),
            command(
                WindowAction::ImportArtwork,
                "Import artwork…",
                "PNG, TGA or WebP images",
                "upload",
                active.is_some_and(|s| editable(self, s).is_ok()),
            ),
            command(
                WindowAction::ExportPreview,
                "Export preview",
                "Save the current view as PNG",
                "download",
                active.is_some_and(|s| self.export_view(s).enabled),
            ),
            command(
                WindowAction::Fit,
                "Fit model in view",
                "Frame the complete model",
                "fit",
                open,
            ),
            command(
                WindowAction::ResetPose,
                "Reset pose",
                "Restore every param to its default",
                "reset",
                workspace.as_ref().is_some_and(|w| w.reset_pose),
            ),
            command(
                WindowAction::Undo,
                "Undo",
                "Undo the last model edit",
                "undo",
                active.is_some_and(|s| self.can_undo(s)),
            ),
            command(
                WindowAction::Redo,
                "Redo",
                "Restore an undone edit",
                "redo",
                active.is_some_and(|s| self.can_redo(s)),
            ),
            PaletteEntry {
                // The web's entry toggles: from mesh mode it goes back.
                run: PaletteRun::Action(WindowAction::SetMode(if mesh {
                    Mode::Arrange
                } else {
                    Mode::Mesh
                })),
                ..command(
                    WindowAction::SetMode(Mode::Mesh),
                    "Edit mesh on artwork",
                    "Place vertices without stretching the image",
                    "mesh",
                    mesh_enabled,
                )
            },
            command(
                WindowAction::Comment,
                if replica.and_then(Replica::selection).is_some() {
                    "Comment on selection"
                } else {
                    "Comment on the model"
                },
                "Start a review thread for your agent",
                "comment",
                open,
            ),
            command(
                WindowAction::SendReview,
                "Send review to agent",
                &if unsent > 0 {
                    format!("{unsent} unsent")
                } else {
                    "Nothing new to send".to_owned()
                },
                "send",
                unsent > 0,
            ),
            command(
                WindowAction::ShowReview,
                "Show review",
                "Threads and agent status",
                "comment",
                open,
            ),
            command(
                WindowAction::NewVersion,
                "New version…",
                "Keep the model as it is now, to come back to",
                "history",
                workspace.as_ref().is_some_and(|w| w.save_version),
            ),
        ];
        if viewing {
            commands.extend([
                command(
                    WindowAction::BackToCurrent,
                    "Back to Live",
                    "Stop viewing the saved version",
                    "history",
                    true,
                ),
                command(
                    WindowAction::RestoreVersion,
                    "Restore this version",
                    "Replace the model with it, as one undoable edit",
                    "history",
                    true,
                ),
            ]);
        }
        let manual = self.manual_mode();
        commands.extend([
            command(
                WindowAction::ToggleManual,
                if manual {
                    "Turn Manual mode off"
                } else {
                    "Turn Manual mode on"
                },
                "Edit the model by hand beside the review",
                "pen",
                true,
            ),
            command(
                WindowAction::ToggleCompressExports,
                if self.compress_exports() {
                    "Turn export compression off"
                } else {
                    "Turn export compression on"
                },
                "Store an exported model's textures as WebP, about a quarter of the size",
                "composite",
                true,
            ),
            command(
                WindowAction::ConnectAgent,
                "Connect an agent…",
                "Attach Claude Code, Codex or Antigravity",
                "spark",
                true,
            ),
            command(
                WindowAction::Settings,
                "Settings…",
                "Notifications, and how much manual mode is used",
                "settings",
                true,
            ),
        ]);
        commands.push(command(
            WindowAction::FocusMode,
            "Toggle focus mode",
            "Make room for the canvas",
            "panel",
            open,
        ));
        if !manual {
            commands.retain(|entry| match entry.run {
                PaletteRun::Action(action) => !crate::room::authoring(action),
                PaletteRun::Select(_) => true,
            });
            for entry in &mut commands {
                if entry.run == PaletteRun::Action(WindowAction::Undo) {
                    entry.label = self.go_back_label(active);
                    "Restore the newest saved version".clone_into(&mut entry.detail);
                    entry.enabled = active.is_some_and(|s| self.newest_version(s).is_some());
                }
            }
            commands.splice(
                commands.len() - 1..commands.len() - 1,
                [
                    command(
                        WindowAction::Look,
                        "Look",
                        "Move the camera and pick parts",
                        "select",
                        open,
                    ),
                    command(
                        WindowAction::Nudge,
                        "Nudge",
                        "Drag the art into the shape you want, for a comment",
                        "arrow",
                        open,
                    ),
                    command(
                        WindowAction::Inspect,
                        "Inspect",
                        "The model's tree and properties, read-only",
                        "search",
                        open,
                    ),
                ],
            );
        }
        commands
    }

    /// The palette for what the person typed, while it is open.
    #[must_use]
    pub fn palette(&self, query: &str) -> Option<Palette> {
        if !self.palette {
            return None;
        }
        let mut entries: Vec<PaletteEntry> = self
            .palette_commands()
            .into_iter()
            .filter(|entry| entry.enabled)
            .collect();
        let shown = self.active().and_then(|s| self.shown(s));
        if let Some(tree) = shown.and_then(tree_of)
            && let Some(root) = root_of(&tree)
        {
            nodes(root, &mut entries);
        }
        let results: Vec<PaletteEntry> = entries
            .into_iter()
            .filter(|entry| matches(entry, query))
            .collect();
        Some(Palette {
            title: "Command palette",
            placeholder: "Search commands, tools, and nodes…",
            field_label: "Search commands and nodes",
            list_label: "Commands and nodes",
            empty: results.is_empty().then_some((
                "No matches",
                "Try a node name or an action like “fit” or “save”.",
            )),
            results,
        })
    }

    /// Closes the palette and runs the chosen row. Choosing a node in mesh
    /// mode first goes back to arrange mode, as the web's guard does; with
    /// unapplied mesh changes that asks, and the node is chosen again after.
    pub fn run_palette(&mut self, run: &PaletteRun) -> Result<Ran, Refusal> {
        self.close_palette();
        match run {
            PaletteRun::Action(action) => self.window_action(*action),
            PaletteRun::Select(node) => {
                let session = self
                    .active()
                    .ok_or_else(|| Refusal::new(ErrorCode::NoSession, "no model is open"))?;
                if self.viewing(session).is_some() || self.comparing(session).is_some() {
                    self.select_shown(session, Some(node.clone()))?;
                    return Ok(Ran::Done);
                }
                self.no_prompt(Some(session))?;
                if self.replica(session).map(Replica::mode) == Some(Mode::Mesh) {
                    self.set_mode(session, Mode::Arrange)?;
                    if self.replica(session).map(Replica::mode) == Some(Mode::Mesh) {
                        return Ok(Ran::Done);
                    }
                }
                self.select(session, Some(node.clone()))?;
                Ok(Ran::Done)
            }
        }
    }
}
