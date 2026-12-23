//! The window's menus and key bindings, as the workbench gives them.

use catchlight_editor_workbench::Mode;
use catchlight_editor_workbench::chrome::{Control, Menus, SHORTCUTS, Shortcut, WindowAction};
use catchlight_ui::gpui::{Action, App, Context, InteractiveElement, KeyBinding, SharedString};

use crate::controls;
use crate::shell::Shell;
use catchlight_ui::{Menu, MenuBar, MenuItem, shortcut_hint};

catchlight_ui::actions!(
    editor,
    [
        NewModel,
        OpenModel,
        NewFromDrawing,
        ImportLayers,
        RecentProjects,
        ImportArtwork,
        Save,
        SaveAs,
        ExportModel,
        EditCopy,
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
        NewVersion,
        Comment,
        ShowShortcuts,
        SendReview,
        BackToCurrent,
        RestoreVersion,
        CommandPalette,
        ToggleManual,
        LookTool,
        NudgeTool,
        InspectTool,
        ConnectAgent,
        OpenSettings,
        ExportLive,
        ToggleCompressExports,
    ]
);

/// Pairs each workbench action with its gpui action, once, for the menu
/// entries, the key bindings and the handlers.
macro_rules! window_actions {
    ($([$($action:tt)+] => $gpui:ident),* $(,)?) => {
        fn entry(label: &'static str, action: WindowAction) -> MenuItem {
            match action {
                $(WindowAction::$($action)+ => MenuItem::new(label, $gpui),)*
            }
        }

        pub fn boxed(action: WindowAction) -> Box<dyn Action> {
            match action {
                $(WindowAction::$($action)+ => Box::new($gpui),)*
            }
        }

        /// Runs each menu and key binding's action through [`Shell::run`].
        pub fn on_actions<E: InteractiveElement>(element: E, cx: &mut Context<Shell>) -> E {
            element
                $(.on_action(cx.listener(|this, _: &$gpui, window, cx| {
                    this.run(WindowAction::$($action)+, window, cx);
                })))*
        }
    };
}

window_actions! {
    [NewModel] => NewModel,
    [OpenModel] => OpenModel,
    [NewFromDrawing] => NewFromDrawing,
    [ImportLayers] => ImportLayers,
    [RecentProjects] => RecentProjects,
    [ImportArtwork] => ImportArtwork,
    [Save] => Save,
    [SaveAs] => SaveAs,
    [ExportModel] => ExportModel,
    [EditCopy] => EditCopy,
    [ExportPreview] => ExportPreview,
    [CloseTab] => CloseTab,
    [Undo] => Undo,
    [Redo] => Redo,
    [Duplicate] => Duplicate,
    [Delete] => Delete,
    [SetMode(Mode::Arrange)] => Arrange,
    [SetMode(Mode::Mesh)] => EditMesh,
    [SetMode(Mode::Record)] => Record,
    [SelectTool] => SelectTool,
    [HandTool] => HandTool,
    [Fit] => FitView,
    [ZoomIn] => ZoomIn,
    [ZoomOut] => ZoomOut,
    [ToggleGrid] => ToggleGrid,
    [ResetPose] => ResetPose,
    [FocusMode] => FocusMode,
    [ShowReview] => ShowReview,
    [NewVersion] => NewVersion,
    [Comment] => Comment,
    [ShowShortcuts] => ShowShortcuts,
    [SendReview] => SendReview,
    [BackToCurrent] => BackToCurrent,
    [RestoreVersion] => RestoreVersion,
    [CommandPalette] => CommandPalette,
    [ToggleManual] => ToggleManual,
    [Look] => LookTool,
    [Nudge] => NudgeTool,
    [Inspect] => InspectTool,
    [ConnectAgent] => ConnectAgent,
    [Settings] => OpenSettings,
    [ExportLive] => ExportLive,
    [ToggleCompressExports] => ToggleCompressExports,
}

/// Binds the workbench's command shortcuts, with `secondary` read as the
/// platform's command modifier. Plain keys go to the workbench's own key
/// handling, which uses them by mode and gesture.
pub fn bind_keys(cx: &mut App) {
    let bindings: Vec<KeyBinding> = SHORTCUTS
        .iter()
        .filter(|(_, shortcut)| shortcut.command)
        .filter_map(|&(action, shortcut)| {
            KeyBinding::load(&keystroke(shortcut), boxed(action), None, false, None, cx)
                .inspect_err(|error| tracing::warn!("{error}"))
                .ok()
        })
        .collect();
    cx.bind_keys(bindings);
}

/// The shortcut in gpui's keystroke syntax, with `secondary` for the
/// platform's command modifier.
/// The shortcut's hint in this platform's spelling.
pub fn hint(shortcut: Shortcut) -> SharedString {
    shortcut_hint(&keystroke(shortcut))
}

fn keystroke(shortcut: Shortcut) -> String {
    let key = match shortcut.key {
        "⌫" => "backspace".to_owned(),
        key => key.to_lowercase(),
    };
    format!(
        "{}{}{}{key}",
        if shortcut.command { "secondary-" } else { "" },
        if shortcut.shift { "shift-" } else { "" },
        if shortcut.alt { "alt-" } else { "" },
    )
}

/// `toggles` says whether the entry's menu holds a toggle, whose entries
/// all keep a check's room so their labels line up.
fn item(control: &Control, toggles: bool) -> MenuItem {
    let mut item = entry(control.label, control.action).disabled(!control.enabled);
    if let Some(icon) = controls::icon(control.icon) {
        item = item.icon(icon);
    }
    // A command shortcut's hint comes from its key binding; a plain key
    // is the workbench's to handle, so it has none.
    if let Some(shortcut) = control.shortcut.filter(|shortcut| !shortcut.command) {
        item = item.shortcut_text(hint(shortcut));
    }
    if toggles {
        item = item.checked(control.pressed == Some(true));
    }
    item
}

fn menu(name: &'static str, groups: &[Vec<Control>]) -> Menu {
    let toggles = groups
        .iter()
        .flatten()
        .any(|control| control.pressed.is_some());
    groups
        .iter()
        .enumerate()
        .fold(Menu::new(name), |menu, (index, group)| {
            let menu = if index == 0 { menu } else { menu.separator() };
            group
                .iter()
                .fold(menu, |menu, control| menu.item(item(control, toggles)))
        })
}

/// The menu bar as the workbench gives it.
pub fn menu_bar(menus: &Menus) -> MenuBar {
    MenuBar::new("menus", "Catchlight Editor")
        .menu(menu("File", &menus.file))
        .menu(menu("Edit", &menus.edit))
        .menu(menu("View", &menus.view))
}
