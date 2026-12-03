//! The workbench's [`Control`]s as buttons, and what pressing one does.

use catchlight_editor_workbench::chrome::{Control, WindowAction};
use catchlight_editor_workbench::{Replica, Tool};
use catchlight_ui::gpui::{Context, ElementId, Window};
use catchlight_ui::{Button, Icon, IconButton};

use crate::menus;
use crate::shell::Shell;

/// The library's icon of the workbench's icon name; the two share names.
#[must_use]
pub fn icon(name: &str) -> Option<Icon> {
    Icon::ALL.into_iter().find(|icon| icon.name() == name)
}

/// Whether this window can run the action yet. Layer import, artwork
/// import, export and saving a version come with their own views.
const fn offered(action: WindowAction) -> bool {
    !matches!(
        action,
        WindowAction::ImportLayers
            | WindowAction::ImportArtwork
            | WindowAction::ExportPreview
            | WindowAction::SaveVersion
    )
}

impl Shell {
    /// Does what a control asks.
    pub(crate) fn run(
        &mut self,
        action: WindowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            WindowAction::NewModel => self.new_model(&menus::NewModel, window, cx),
            WindowAction::OpenModel => self.open_model(&menus::OpenModel, window, cx),
            WindowAction::Save => self.save(&menus::Save, window, cx),
            WindowAction::SaveAs => self.save_as(&menus::SaveAs, window, cx),
            WindowAction::Undo => self.undo(&menus::Undo, window, cx),
            WindowAction::Redo => self.redo(&menus::Redo, window, cx),
            WindowAction::Duplicate => self.duplicate(&menus::Duplicate, window, cx),
            WindowAction::Delete => self.delete(&menus::Delete, window, cx),
            WindowAction::ZoomOut => self.on_shown(cx, Replica::zoom_out),
            WindowAction::ZoomIn => self.on_shown(cx, Replica::zoom_in),
            WindowAction::Fit => self.fit(cx),
            WindowAction::ToggleGrid => self.on_shown(cx, Replica::toggle_grid),
            WindowAction::SelectTool => self.set_tool(Tool::Select, cx),
            WindowAction::HandTool => self.set_tool(Tool::Hand, cx),
            WindowAction::ShowReview => self.on_replica(cx, Replica::show_review),
            WindowAction::FocusMode => self.on_replica(cx, Replica::toggle_focus),
            WindowAction::CloseTab => self.close_tab(&menus::CloseTab, window, cx),
            WindowAction::SetMode(mode) => self.set_mode(mode, cx),
            WindowAction::ResetPose => self.on_replica(cx, Replica::reset_pose),
            WindowAction::ImportLayers
            | WindowAction::ImportArtwork
            | WindowAction::ExportPreview
            | WindowAction::SaveVersion => {}
        }
    }

    /// A text button for `control`, with its icon.
    pub(crate) fn button(
        &self,
        id: impl Into<ElementId>,
        control: &Control,
        cx: &mut Context<Self>,
    ) -> Button {
        let action = control.action;
        let mut button = Button::new(id, control.label)
            .disabled(!control.enabled || !offered(action))
            .selected(control.pressed == Some(true))
            .on_click(cx.listener(move |this, _, window, cx| this.run(action, window, cx)));
        if let Some(icon) = icon(control.icon) {
            button = button.icon(icon);
        }
        button
    }

    /// An icon button for `control`, its label the tooltip.
    pub(crate) fn icon_button(
        &self,
        id: impl Into<ElementId>,
        control: &Control,
        cx: &mut Context<Self>,
    ) -> IconButton {
        let action = control.action;
        IconButton::new(
            id,
            icon(control.icon).unwrap_or(Icon::More),
            tooltip(control),
        )
        .disabled(!control.enabled || !offered(action))
        .selected(control.pressed == Some(true))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.run(action, window, cx);
            window.focus(&this.viewport_focus, cx);
        }))
    }
}

/// A control's label with its plain-key shortcut, as "Show grid (G)";
/// command shortcuts show in the menus.
fn tooltip(control: &Control) -> String {
    match control.shortcut {
        Some(shortcut) if !shortcut.command => format!("{} ({})", control.label, shortcut.key),
        _ => control.label.to_owned(),
    }
}
