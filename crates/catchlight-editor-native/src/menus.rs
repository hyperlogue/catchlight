//! The window's menus and their shortcuts: File and Edit as the workbench
//! gives them, and a View menu for what the viewport's buttons do.
//!
//! Only shortcuts with the command modifier are key bindings. Plain keys
//! (V, H, M, R, G, F, +, −, arrows, Delete, Escape, Space) go to the
//! viewport's own key handling first, which uses them by mode and gesture.

use catchlight_editor_workbench::chrome::{Control, WindowAction};
use catchlight_editor_workbench::{Mode, Workbench};
use catchlight_ui::gpui::{Action, App, KeyBinding};

use crate::controls;
use catchlight_ui::{Icon, Menu, MenuBar, MenuItem};

catchlight_ui::actions!(
    editor,
    [
        NewModel,
        OpenModel,
        ImportLayers,
        ImportArtwork,
        Save,
        SaveAs,
        ExportPreview,
        CloseTab,
        Undo,
        Redo,
        Duplicate,
        Delete,
        Arrange,
        EditMesh,
        Record,
        SelectTool,
        HandTool,
        FitView,
        ZoomIn,
        ZoomOut,
        ToggleGrid,
        ResetPose,
        FocusMode,
        ShowReview,
    ]
);

/// Binds the menus' shortcuts, with `secondary` read as the platform's
/// command modifier.
pub fn bind_keys(cx: &mut App) {
    let bindings: [(&str, Box<dyn Action>); 7] = [
        ("secondary-o", Box::new(OpenModel)),
        ("secondary-s", Box::new(Save)),
        ("secondary-shift-s", Box::new(SaveAs)),
        ("secondary-w", Box::new(CloseTab)),
        ("secondary-z", Box::new(Undo)),
        ("secondary-shift-z", Box::new(Redo)),
        ("secondary-d", Box::new(Duplicate)),
    ];
    let bindings: Vec<KeyBinding> = bindings
        .into_iter()
        .filter_map(|(keys, action)| {
            KeyBinding::load(keys, action, None, false, None, cx)
                .inspect_err(|error| eprintln!("catchlight-editor-native: {error}"))
                .ok()
        })
        .collect();
    cx.bind_keys(bindings);
}

/// A menu entry running the gpui action for a workbench control's action.
fn entry(label: &'static str, action: WindowAction) -> MenuItem {
    match action {
        WindowAction::NewModel => MenuItem::new(label, NewModel),
        WindowAction::OpenModel => MenuItem::new(label, OpenModel),
        WindowAction::ImportLayers => MenuItem::new(label, ImportLayers),
        WindowAction::ImportArtwork => MenuItem::new(label, ImportArtwork),
        WindowAction::Save => MenuItem::new(label, Save),
        WindowAction::SaveAs => MenuItem::new(label, SaveAs),
        WindowAction::ExportPreview => MenuItem::new(label, ExportPreview),
        WindowAction::Undo => MenuItem::new(label, Undo),
        WindowAction::Redo => MenuItem::new(label, Redo),
        WindowAction::Duplicate => MenuItem::new(label, Duplicate),
        WindowAction::Delete => MenuItem::new(label, Delete),
        WindowAction::ZoomOut => MenuItem::new(label, ZoomOut),
        WindowAction::ZoomIn => MenuItem::new(label, ZoomIn),
        WindowAction::Fit => MenuItem::new(label, FitView),
        WindowAction::ToggleGrid => MenuItem::new(label, ToggleGrid),
        WindowAction::SelectTool => MenuItem::new(label, SelectTool),
        WindowAction::HandTool => MenuItem::new(label, HandTool),
        WindowAction::ShowReview => MenuItem::new(label, ShowReview),
        WindowAction::FocusMode => MenuItem::new(label, FocusMode),
    }
}

fn item(control: &Control) -> MenuItem {
    let mut item = entry(control.label, control.action).disabled(!control.enabled);
    if let Some(icon) = controls::icon(control.icon) {
        item = item.icon(icon);
    }
    item
}

fn menu(name: &'static str, groups: &[Vec<Control>]) -> Menu {
    groups
        .iter()
        .enumerate()
        .fold(Menu::new(name), |menu, (index, group)| {
            let menu = if index == 0 { menu } else { menu.separator() };
            group
                .iter()
                .fold(menu, |menu, control| menu.item(item(control)))
        })
}

/// File and Edit as the workbench gives them; View gathers the viewport's
/// own controls, with closing the tab and focus mode, which only this
/// window offers.
pub fn menu_bar(workbench: &Workbench) -> MenuBar {
    let menus = workbench.menus();
    let chrome = workbench.canvas_chrome();
    let open = workbench.active().is_some();
    let mut view = Menu::new("View");
    if let Some(modes) = &chrome.modes {
        for button in modes {
            let mut entry = match button.mode {
                Mode::Arrange => MenuItem::new(button.title, Arrange),
                Mode::Mesh => MenuItem::new(button.title, EditMesh),
                Mode::Record => MenuItem::new(button.title, Record),
            }
            .disabled(!button.enabled);
            if let Some(icon) = controls::icon(button.icon) {
                entry = entry.icon(icon);
            }
            view = view.item(entry);
        }
        view = view.separator();
    }
    if let Some(tools) = &chrome.tools {
        view = tools
            .iter()
            .fold(view, |view, control| view.item(item(control)));
        view = view.separator();
    }
    view = [
        &chrome.zoom.fit,
        &chrome.zoom.zoom_in,
        &chrome.zoom.zoom_out,
        &chrome.grid,
    ]
    .into_iter()
    .fold(view, |view, control| view.item(item(control)))
    .item(MenuItem::new("Focus mode", FocusMode).icon(Icon::Panel))
    .separator()
    .item(
        MenuItem::new("Reset pose", ResetPose)
            .icon(Icon::Reset)
            .disabled(
                !workbench
                    .active_replica()
                    .is_some_and(|replica| replica.workspace().reset_pose),
            ),
    );
    MenuBar::new("menus", "Catchlight Editor")
        .menu(
            menu("File", &menus.file).separator().item(
                MenuItem::new("Close tab", CloseTab)
                    .icon(Icon::Close)
                    .disabled(!open),
            ),
        )
        .menu(menu("Edit", &menus.edit))
        .menu(view)
}
