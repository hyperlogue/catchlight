//! The workbench's [`Control`]s as buttons, and what pressing one does.

use catchlight_editor_workbench::chrome::{Control, Ran, WindowAction};
use catchlight_editor_workbench::panels::review::AgentDot;
use catchlight_ui::gpui::{Context, ElementId, Rgba, Window};
use catchlight_ui::{Button, Icon, IconButton, TOKENS};

use crate::shell::Shell;

/// The library's icon of the workbench's icon name; the two share names.
#[must_use]
pub fn icon(name: &str) -> Option<Icon> {
    Icon::ALL.into_iter().find(|icon| icon.name() == name)
}

impl Shell {
    /// Does what a control asks: the workbench runs it, or hands back
    /// what needs this window first.
    pub(crate) fn run(
        &mut self,
        action: WindowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.act(cx, |workbench| workbench.window_action(action)) == Ok(Ran::Window) {
            self.run_in_window(action, window, cx);
        }
    }

    /// What the workbench left to this window after running `action`.
    pub(crate) fn run_in_window(
        &mut self,
        action: WindowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            WindowAction::OpenModel => self.open_model(cx),
            WindowAction::ImportArtwork => self.import_artwork(cx),
            WindowAction::SaveAs => self.save_as(cx),
            WindowAction::ExportModel => self.export_model(cx, false),
            WindowAction::ExportLive => self.export_model(cx, true),
            WindowAction::NewVersion => {
                self.versions
                    .update(cx, |versions, cx| versions.ask_save(window, cx));
            }
            _ => {}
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
            .disabled(!control.enabled)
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
        .disabled(!control.enabled)
        .selected(control.pressed == Some(true))
        .on_click(cx.listener(move |this, _, window, cx| this.run(action, window, cx)))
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

/// The colour of an agent's dot, the same on the chip, the panel and the
/// connect card.
pub const fn agent_dot(dot: AgentDot) -> Rgba {
    match dot {
        AgentDot::Grey => TOKENS.text_dim,
        AgentDot::Green => TOKENS.ok,
        AgentDot::Accent => TOKENS.accent,
        AgentDot::Amber => TOKENS.warn,
    }
}
