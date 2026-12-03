//! The window's menus and their shortcuts, as the web editor's File and Edit
//! menus, with a View menu for what its canvas buttons do.
//!
//! Only shortcuts with the command modifier are key bindings. Plain keys
//! (V, H, M, R, G, F, +, −, arrows, Delete, Escape, Space) go to the
//! viewport's own key handling first, which uses them by mode and gesture.

use catchlight_ui::gpui::{Action, App, KeyBinding};
use catchlight_ui::{Icon, Menu, MenuBar, MenuItem};

catchlight_ui::actions!(
    editor,
    [
        NewModel, OpenModel, Save, SaveAs, CloseTab, Undo, Redo, Duplicate, Delete, Arrange,
        EditMesh, Record, SelectTool, HandTool, FitView, ZoomIn, ZoomOut, ToggleGrid, ResetPose,
        FocusMode,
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

/// What the menus grey out, as the workbench says it now.
#[derive(Debug, Clone, Copy, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per menu entry the workbench can refuse"
)]
pub struct Offered {
    pub session: bool,
    pub undo: bool,
    pub redo: bool,
    pub duplicate: bool,
    pub delete: bool,
    pub reset_pose: bool,
}

pub fn menu_bar(offered: Offered) -> MenuBar {
    let none = !offered.session;
    MenuBar::new("menus", "Catchlight Editor")
        .menu(
            Menu::new("File")
                .item(MenuItem::new("New model", NewModel).icon(Icon::Plus))
                .item(MenuItem::new("Open model…", OpenModel).icon(Icon::Group))
                .separator()
                .item(MenuItem::new("Save", Save).icon(Icon::Save).disabled(none))
                .item(
                    MenuItem::new("Save as…", SaveAs)
                        .icon(Icon::Save)
                        .disabled(none),
                )
                .separator()
                .item(
                    MenuItem::new("Close tab", CloseTab)
                        .icon(Icon::Close)
                        .disabled(none),
                ),
        )
        .menu(
            Menu::new("Edit")
                .item(
                    MenuItem::new("Undo", Undo)
                        .icon(Icon::Undo)
                        .disabled(!offered.undo),
                )
                .item(
                    MenuItem::new("Redo", Redo)
                        .icon(Icon::Redo)
                        .disabled(!offered.redo),
                )
                .separator()
                .item(
                    MenuItem::new("Duplicate", Duplicate)
                        .icon(Icon::Duplicate)
                        .disabled(!offered.duplicate),
                )
                .item(
                    MenuItem::new("Delete", Delete)
                        .icon(Icon::Trash)
                        .disabled(!offered.delete),
                ),
        )
        .menu(
            Menu::new("View")
                .item(
                    MenuItem::new("Arrange", Arrange)
                        .icon(Icon::Select)
                        .disabled(none),
                )
                .item(
                    MenuItem::new("Edit mesh on artwork", EditMesh)
                        .icon(Icon::Mesh)
                        .disabled(none),
                )
                .item(
                    MenuItem::new("Record parameter keypoints", Record)
                        .icon(Icon::Key)
                        .disabled(none),
                )
                .separator()
                .item(
                    MenuItem::new("Select and move", SelectTool)
                        .icon(Icon::Select)
                        .disabled(none),
                )
                .item(
                    MenuItem::new("Pan", HandTool)
                        .icon(Icon::Hand)
                        .disabled(none),
                )
                .separator()
                .item(
                    MenuItem::new("Fit model in view", FitView)
                        .icon(Icon::Fit)
                        .disabled(none),
                )
                .item(
                    MenuItem::new("Zoom in", ZoomIn)
                        .icon(Icon::Plus)
                        .disabled(none),
                )
                .item(
                    MenuItem::new("Zoom out", ZoomOut)
                        .icon(Icon::Minus)
                        .disabled(none),
                )
                .item(
                    MenuItem::new("Show grid", ToggleGrid)
                        .icon(Icon::Grid)
                        .disabled(none),
                )
                .item(MenuItem::new("Focus mode", FocusMode).icon(Icon::Panel))
                .separator()
                .item(
                    MenuItem::new("Reset pose", ResetPose)
                        .icon(Icon::Reset)
                        .disabled(!offered.reset_pose),
                ),
        )
}
