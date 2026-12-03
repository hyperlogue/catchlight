//! The command palette, as the workbench lists it for what was typed.

use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::chrome::Ran;
use catchlight_editor_workbench::palette::{PaletteEntry, PaletteRun};
use catchlight_ui::gpui::{AnyElement, Context, IntoElement as _, SharedString};
use catchlight_ui::{CommandPalette, PaletteCommand};

use crate::controls;
use crate::menus;
use crate::shell::Shell;

/// A row's id, which keeps the highlight on it as the list changes.
fn id(run: &PaletteRun) -> SharedString {
    match run {
        PaletteRun::Action(action) => format!("action {action:?}").into(),
        PaletteRun::Select(node) => format!("node {node:?}").into(),
    }
}

/// Commands this window has no view for yet are listed, dimmed.
const fn offered(run: &PaletteRun) -> bool {
    match run {
        PaletteRun::Action(action) => controls::offered(*action),
        PaletteRun::Select(_) => true,
    }
}

fn command(entry: &PaletteEntry) -> PaletteCommand {
    let mut command = PaletteCommand::new(id(&entry.run), entry.label.clone())
        .detail(entry.detail.clone())
        .disabled(!entry.enabled || !offered(&entry.run));
    if let Some(icon) = controls::icon(entry.icon) {
        command = command.icon(icon);
    }
    if let Some(shortcut) = entry.shortcut {
        command = command.shortcut(menus::hint(shortcut));
    }
    command
}

impl Shell {
    /// The palette, while the workbench has it open.
    pub(crate) fn palette(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let palette = self
            .bench
            .read(cx)
            .workbench()
            .palette(&self.palette_query)?;
        let mut view = CommandPalette::new("palette")
            .title(palette.title)
            .placeholder(palette.placeholder)
            .commands(palette.results.iter().map(command))
            .on_query(cx.listener(|this, query: &SharedString, _, cx| {
                this.palette_query = query.clone();
                cx.notify();
            }))
            .on_choose(cx.listener(|this, chosen: &SharedString, window, cx| {
                let run = this
                    .bench
                    .read(cx)
                    .workbench()
                    .palette(&this.palette_query)
                    .and_then(|palette| {
                        palette
                            .results
                            .into_iter()
                            .find(|entry| &id(&entry.run) == chosen)
                    })
                    .map(|entry| entry.run);
                let Some(run) = run else {
                    return;
                };
                let ran = this.act(cx, |workbench| workbench.run_palette(&run));
                if ran == Ok(Ran::Window)
                    && let PaletteRun::Action(action) = run
                {
                    this.run_in_window(action, window, cx);
                }
            }))
            .on_close(cx.listener(|this, _, _, cx| {
                this.act(cx, Workbench::close_palette);
            }));
        if let Some((title, body)) = palette.empty {
            view = view.empty(title, Some(body));
        }
        Some(view.into_any_element())
    }
}
