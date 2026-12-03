//! The menus section: the application menu bar and dropdown menus.

use catchlight_ui::gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _,
    SharedString, Styled as _, div, px,
};
use catchlight_ui::{
    Button, DropdownItem, DropdownMenu, Icon, IconButton, Keys, Label, Menu, MenuBar, MenuItem,
    Popover, ScrollArea, Select, column, format_shortcut, row, shortcut_hint,
};

use crate::{Gallery, section_panel};

catchlight_ui::actions!(
    gallery,
    [
        NewModel, OpenModel, Save, Undo, Redo, Duplicate, Delete, SelectTool, HandTool, ToggleGrid,
        FocusMode
    ]
);

/// Binds the gallery's menu actions to their keys.
pub fn bind(cx: &mut App) {
    // gpui's bindings name the platform's modifier.
    macro_rules! secondary {
        ($key:literal) => {
            if cfg!(target_os = "macos") {
                concat!("cmd-", $key)
            } else {
                concat!("ctrl-", $key)
            }
        };
    }
    cx.bind_keys([
        KeyBinding::new(secondary!("o"), OpenModel, None),
        KeyBinding::new(secondary!("s"), Save, None),
        KeyBinding::new(secondary!("z"), Undo, None),
        KeyBinding::new(secondary!("shift-z"), Redo, None),
        KeyBinding::new(secondary!("d"), Duplicate, None),
        KeyBinding::new("backspace", Delete, Some("Gallery")),
    ]);
}

impl Gallery {
    /// The gallery's own handlers for the menu actions, on its root.
    pub fn on_menu_actions(
        &self,
        root: catchlight_ui::gpui::Stateful<catchlight_ui::gpui::Div>,
        cx: &mut Context<Self>,
    ) -> catchlight_ui::gpui::Stateful<catchlight_ui::gpui::Div> {
        root.key_context("Gallery")
            .on_action(cx.listener(|this, _: &NewModel, _, cx| this.heard("New model", cx)))
            .on_action(cx.listener(|this, _: &OpenModel, _, cx| this.heard("Open model…", cx)))
            .on_action(cx.listener(|this, _: &Save, _, cx| this.heard("Save", cx)))
            .on_action(cx.listener(|this, _: &Undo, _, cx| this.heard("Undo", cx)))
            .on_action(cx.listener(|this, _: &Redo, _, cx| this.heard("Redo", cx)))
            .on_action(cx.listener(|this, _: &Duplicate, _, cx| this.heard("Duplicate", cx)))
            .on_action(cx.listener(|this, _: &SelectTool, _, cx| {
                this.hand_tool = false;
                this.heard("Select tool", cx);
            }))
            .on_action(cx.listener(|this, _: &HandTool, _, cx| {
                this.hand_tool = true;
                this.heard("Hand tool", cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleGrid, _, cx| {
                this.grid_shown = !this.grid_shown;
                this.heard(
                    format!("grid {}", if this.grid_shown { "on" } else { "off" }),
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &FocusMode, _, cx| {
                this.focus_mode = !this.focus_mode;
                this.heard(
                    format!("focus mode {}", if this.focus_mode { "on" } else { "off" }),
                    cx,
                );
            }))
    }

    pub fn menus(&self, cx: &mut Context<Self>) -> AnyElement {
        let bar = MenuBar::new("menu-bar", "Catchlight gallery")
            .menu(
                Menu::new("File")
                    .item(MenuItem::new("New model", NewModel).icon(Icon::Plus))
                    .item(MenuItem::new("Open model…", OpenModel).icon(Icon::Group))
                    .separator()
                    .item(MenuItem::new("Save", Save).icon(Icon::Save))
                    .item(
                        MenuItem::new("Export preview…", Save)
                            .icon(Icon::Download)
                            .disabled(true),
                    ),
            )
            .menu(
                Menu::new("Edit")
                    .item(MenuItem::new("Undo", Undo).icon(Icon::Undo))
                    .item(MenuItem::new("Redo", Redo).icon(Icon::Redo))
                    .separator()
                    .item(MenuItem::new("Duplicate", Duplicate).icon(Icon::Duplicate))
                    .item(MenuItem::new("Delete (unhandled)", Delete).icon(Icon::Trash)),
            )
            .menu(
                // Plain-key shortcuts the app handles itself, given as text.
                Menu::new("View")
                    .item(
                        MenuItem::new("Select", SelectTool)
                            .checked(!self.hand_tool)
                            .shortcut_text("V"),
                    )
                    .item(
                        MenuItem::new("Hand", HandTool)
                            .checked(self.hand_tool)
                            .shortcut_text("H"),
                    )
                    .separator()
                    .item(
                        MenuItem::new("Grid", ToggleGrid)
                            .checked(self.grid_shown)
                            .shortcut_text("G"),
                    )
                    .item(
                        MenuItem::new("Focus mode", FocusMode)
                            .checked(self.focus_mode)
                            .shortcut_text(format_shortcut("shift-f", Keys::native())),
                    ),
            );
        let kinds = [
            ("Group", Icon::Group, false),
            ("Part", Icon::Part, false),
            ("Composite", Icon::Composite, false),
            ("Mesh group", Icon::Mesh, true),
            ("Motion response", Icon::Response, false),
        ];
        let add = kinds.into_iter().fold(
            DropdownMenu::icon("add-node", Icon::Plus, "Add node"),
            |menu, (label, icon, disabled)| {
                menu.item(
                    DropdownItem::new(label)
                        .icon(icon)
                        .disabled(disabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.heard(format!("add {label}"), cx);
                        })),
                )
            },
        );
        let file = DropdownMenu::new("file-dropdown", "File")
            .item(
                DropdownItem::new("New model")
                    .icon(Icon::Plus)
                    .on_click(cx.listener(|this, _, _, cx| this.heard("dropdown New model", cx))),
            )
            .item(
                DropdownItem::new("Open model…")
                    .icon(Icon::Group)
                    .shortcut("secondary-o")
                    .on_click(cx.listener(|this, _, _, cx| this.heard("dropdown Open model…", cx))),
            )
            .separator()
            .item(
                DropdownItem::new("Save")
                    .icon(Icon::Save)
                    .shortcut("secondary-s")
                    .on_click(cx.listener(|this, _, _, cx| this.heard("dropdown Save", cx))),
            )
            .item(
                DropdownItem::new("Save as…")
                    .icon(Icon::Save)
                    .disabled(true),
            )
            .separator()
            .item(
                DropdownItem::new("Redo")
                    .icon(Icon::Redo)
                    .shortcut("secondary-shift-z")
                    .on_click(cx.listener(|this, _, _, cx| this.heard("dropdown Redo", cx))),
            )
            .item(
                DropdownItem::new("Delete")
                    .icon(Icon::Trash)
                    .shortcut("backspace")
                    .on_click(cx.listener(|this, _, _, cx| this.heard("dropdown Delete", cx))),
            );
        let hints = [
            "secondary-o",
            "secondary-shift-z",
            "secondary-d",
            "backspace",
            "f2",
            "shift-f",
            "secondary-enter",
        ];
        column()
            .gap(px(16.0))
            .child(section_panel(
                "Application menus (the system bar on macOS)",
                column()
                    .gap(px(8.0))
                    .child(div().id("bar-row").flex().child(bar))
                    .child(Label::hint("Actions dispatch from what had the focus; Delete has no handler here, so it is greyed out.")),
            ))
            .child(section_panel(
                "Dropdown menus",
                row()
                    .gap(px(16.0))
                    .child(file)
                    .child(add)
                    .child(DropdownMenu::new("disabled-dropdown", "Disabled").disabled(true)),
            ))
            .child(section_panel("Inside a scroll area, below a header", {
                let kinds = ["Group", "Part", "Composite", "Mesh group"];
                let scrolled_add = kinds.into_iter().fold(
                    DropdownMenu::icon("scrolled-add", Icon::Plus, "Add node"),
                    |menu, label| {
                        menu.item(DropdownItem::new(label).on_click(cx.listener(
                            move |this, _, _, cx| this.heard(format!("scrolled add {label}"), cx),
                        )))
                    },
                );
                let kind = self.scrolled_kind.clone();
                let select = Select::new("scrolled-select")
                    .placeholder("Kind")
                    .option("group", "Group")
                    .option("part", "Part")
                    .option("composite", "Composite")
                    .selected(kind)
                    .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                        this.scrolled_kind = Some(value.clone());
                        this.heard(format!("scrolled select {value}"), cx);
                    }));
                column()
                    .w(px(420.0))
                    .child(
                        div()
                            .h(px(36.0))
                            .flex()
                            .items_center()
                            .child(Label::heading("A panel header")),
                    )
                    .child(
                        ScrollArea::new("menus-scroll")
                            .h(px(260.0))
                            .children((1..=6).map(|n| Label::new(format!("Line above {n}"))))
                            .child(
                                row()
                                    .gap(px(8.0))
                                    .child(scrolled_add)
                                    .child(div().w(px(160.0)).child(select))
                                    .child(IconButton::new(
                                        "scrolled-tip",
                                        Icon::Fit,
                                        "A tooltip in a scroll area",
                                    ))
                                    .child(
                                        Popover::new("scrolled-popover", self.scrolled_popover)
                                            .trigger(
                                                Button::new("scrolled-popover-open", "Popover")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.scrolled_popover =
                                                            !this.scrolled_popover;
                                                        cx.notify();
                                                    })),
                                            )
                                            .on_dismiss(cx.listener(|this, _, _, cx| {
                                                this.scrolled_popover = false;
                                                cx.notify();
                                            }))
                                            .child(Button::new("scrolled-popover-act", "Act").on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.scrolled_popover = false;
                                                    this.heard("scrolled popover act", cx);
                                                }),
                                            )),
                                    ),
                            )
                            .children((1..=30).map(|n| Label::hint(format!("Line below {n}")))),
                    )
            }))
            .child(section_panel(
                "Shortcut hints: this platform, macOS, elsewhere",
                column().gap(px(4.0)).children(hints.map(|keys| {
                    row()
                        .gap(px(16.0))
                        .child(div().w(px(160.0)).child(Label::mono(keys)))
                        .child(div().w(px(120.0)).child(Label::new(shortcut_hint(keys))))
                        .child(div().w(px(120.0)).child(Label::new(format_shortcut(keys, Keys::Mac))))
                        .child(Label::new(format_shortcut(keys, Keys::Words)))
                })),
            ))
            .into_any_element()
    }
}
