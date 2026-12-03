//! The window's menus, as the workbench gives them, and their shortcuts.
//!
//! Only shortcuts with the command modifier are key bindings. Plain keys
//! (V, H, M, R, G, F, +, −, arrows, Delete, Escape, Space) go to the
//! viewport's own key handling first, which uses them by mode and gesture.

use catchlight_editor_workbench::chrome::{Control, WindowAction};
use catchlight_editor_workbench::{Mode, Workbench};
use catchlight_ui::gpui::{Action, App, KeyBinding};

use crate::controls;
use catchlight_ui::{Menu, MenuBar, MenuItem};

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
        SaveVersion,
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
                .inspect_err(|error| tracing::warn!("{error}"))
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
        WindowAction::CloseTab => MenuItem::new(label, CloseTab),
        WindowAction::SaveVersion => MenuItem::new(label, SaveVersion),
        WindowAction::SetMode(Mode::Arrange) => MenuItem::new(label, Arrange),
        WindowAction::SetMode(Mode::Mesh) => MenuItem::new(label, EditMesh),
        WindowAction::SetMode(Mode::Record) => MenuItem::new(label, Record),
        WindowAction::ResetPose => MenuItem::new(label, ResetPose),
    }
}

fn item(control: &Control) -> MenuItem {
    let mut item = entry(control.label, control.action)
        .disabled(!control.enabled || !controls::offered(control.action));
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

/// The menu bar as the workbench gives it.
pub fn menu_bar(workbench: &Workbench) -> MenuBar {
    let menus = workbench.menus();
    MenuBar::new("menus", "Catchlight Editor")
        .menu(menu("File", &menus.file))
        .menu(menu("Edit", &menus.edit))
        .menu(menu("View", &menus.view))
}
