//! The overlays section: dialogs, popovers, toasts and tooltips.

use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, Context, IntoElement, ParentElement as _, SharedString, Styled as _, Window, px,
};
use catchlight_ui::{
    Button, ButtonVariant, CommandPalette, Icon, IconButton, Keys, Label, Modal, PaletteCommand,
    Popover, TextField, TextFieldState, Toast, column, format_shortcut, row,
};

use crate::{Gallery, section_panel};

/// What the overlays section shows and its owner keeps.
pub struct Overlays {
    dialog: Option<bool>,
    popover: bool,
    narrow: bool,
    notice: Option<SharedString>,
    error: Option<SharedString>,
    name: TextFieldState,
    version_name: TextFieldState,
    notices: usize,
    palette: bool,
    query: SharedString,
}

impl Overlays {
    pub fn new(window: &mut Window, cx: &mut Context<Gallery>) -> Self {
        let name = TextFieldState::new("File name", window, cx);
        name.set_value("lan.clm", window, cx);
        Self {
            dialog: None,
            popover: false,
            narrow: false,
            notice: None,
            error: None,
            name,
            version_name: TextFieldState::new("Version name", window, cx),
            notices: 0,
            palette: false,
            query: SharedString::default(),
        }
    }
}

impl Gallery {
    /// The section's controls; its open overlays come from
    /// [`Gallery::open_overlays`].
    pub fn overlays(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.overlays;
        let popover =
            Popover::new("version-popover", s.popover)
                .trigger(
                    Button::new("open-popover", "Versions")
                        .icon(Icon::History)
                        .selected(s.popover)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.overlays.popover = !this.overlays.popover;
                            cx.notify();
                        })),
                )
                .initial_focus(&s.version_name.focus_handle(cx))
                .on_dismiss(cx.listener(|this, _, _, cx| {
                    this.overlays.popover = false;
                    this.heard("popover dismissed", cx);
                }))
                .child(
                    column()
                        .gap(px(6.0))
                        .p(px(8.0))
                        .child(TextField::new(&s.version_name).compact(true).on_commit(
                            cx.listener(|this, name: &SharedString, window, cx| {
                                // Sets the field's own state, which the handler may.
                                this.overlays.version_name.set_value("", window, cx);
                                this.heard(format!("saved version {name}"), cx);
                            }),
                        ))
                        .child(Label::new("Version 12 · today"))
                        .child(Label::hint("Saved by you, 3 changes"))
                        .child(
                            Button::new("restore", "Restore")
                                .variant(ButtonVariant::Primary)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.overlays.popover = false;
                                    this.heard("restore from popover", cx);
                                })),
                        ),
                );
        column()
            .gap(px(16.0))
            .child(section_panel(
                "Dialogs",
                row()
                    .gap(px(8.0))
                    .child(
                        Button::new("open-dialog", "Save a copy…").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.overlays.dialog = Some(false);
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        Button::new("open-wide", "Import from layers…").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.overlays.dialog = Some(true);
                                cx.notify();
                            },
                        )),
                    ),
            ))
            .child(section_panel(
                "Command palette",
                row().child(
                    Button::new("open-palette", "Command palette…")
                        .icon(Icon::Search)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.overlays.palette = true;
                            this.overlays.query = SharedString::default();
                            cx.notify();
                        })),
                ),
            ))
            .child(section_panel(
                "Popovers: 300 px, and fitted to their content",
                row().gap(px(8.0)).child(popover).child(
                    Popover::new("narrow-popover", s.narrow)
                        .fit_content(px(240.0))
                        .trigger(
                            Button::new("open-narrow", "Sort")
                                .selected(s.narrow)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.overlays.narrow = !this.overlays.narrow;
                                    cx.notify();
                                })),
                        )
                        .on_dismiss(cx.listener(|this, _, _, cx| {
                            this.overlays.narrow = false;
                            this.heard("narrow popover dismissed", cx);
                        }))
                        .child(
                            column()
                                .p(px(8.0))
                                .gap(px(4.0))
                                .child(Label::new("By name"))
                                .child(Label::new("By date"))
                                .child(Label::hint(
                                    "A longer line wraps once the popover reaches its \
                                     widest, 240 px here.",
                                )),
                        ),
                ),
            ))
            .child(section_panel(
                "Toasts",
                row()
                    .gap(px(8.0))
                    .child(Button::new("notice", "Show a notice").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.overlays.notices += 1;
                            this.overlays.notice =
                                Some(format!("Saved lan.clm ({})", this.overlays.notices).into());
                            cx.notify();
                        },
                    )))
                    .child(
                        Button::new("error", "Show an error")
                            .variant(ButtonVariant::Danger)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlays.error =
                                    Some("lan.clm is not a Catchlight model".into());
                                cx.notify();
                            })),
                    ),
            ))
            .child(section_panel(
                "Tooltips",
                row()
                    .gap(px(8.0))
                    .child(IconButton::new("tip-fit", Icon::Fit, "Fit model (F)"))
                    .child(IconButton::new("tip-grid", Icon::Grid, "Show grid (G)"))
                    .child(
                        Button::new("tip-button", "Hover me")
                            .tooltip("A tooltip on a labelled button"),
                    ),
            ))
            .into_any_element()
    }

    /// The dialog and toasts open now, drawn above the whole window.
    pub fn open_overlays(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let s = &self.overlays;
        let mut open = Vec::new();
        if let Some(wide) = s.dialog {
            let close = cx.listener(|this, _, _, cx| {
                this.overlays.dialog = None;
                this.heard("dialog closed", cx);
            });
            let title = if wide {
                "Import from layers"
            } else {
                "Save a copy"
            };
            open.push(
                Modal::new("dialog", title)
                    .wide(wide)
                    .initial_focus(&s.name.focus_handle(cx))
                    .on_close(close)
                    .child(Label::hint(
                        "Your .clm file contains the complete model and its artwork.",
                    ))
                    .child(
                        column()
                            .mt(px(12.0))
                            .child(TextField::new(&s.name).on_commit(
                                // Reads the field's own state, which the handler may.
                                cx.listener(|this, _: &SharedString, _, cx| {
                                    let name = this.overlays.name.value(cx);
                                    this.heard(format!("file name {name}"), cx);
                                }),
                            )),
                    )
                    .when(wide, |modal| {
                        // Taller than the window: the body scrolls, the
                        // actions stay.
                        modal.child(column().mt(px(12.0)).gap(px(6.0)).children(
                            (1..=40).map(|n| Label::new(format!("Layer {n}: arm_{n}.png"))),
                        ))
                    })
                    .footer(
                        Button::new("show-error", "Fail")
                            .variant(ButtonVariant::Danger)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlays.error = Some("The disk is full".into());
                                cx.notify();
                            })),
                    )
                    .footer(Button::new("cancel", "Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.overlays.dialog = None;
                            this.heard("dialog cancelled", cx);
                        },
                    )))
                    .footer(
                        Button::new("save", "Save model")
                            .variant(ButtonVariant::Primary)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlays.dialog = None;
                                this.heard("dialog saved", cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
        if s.palette {
            open.push(palette(&s.query, cx));
        }
        if let Some(notice) = &s.notice {
            open.push(
                Toast::notice("notice", notice.clone())
                    .on_dismiss(cx.listener(|this, _, _, cx| {
                        this.overlays.notice = None;
                        this.heard("notice dismissed", cx);
                    }))
                    .into_any_element(),
            );
        }
        if let Some(error) = &s.error {
            open.push(
                Toast::error("error", error.clone())
                    .on_dismiss(cx.listener(|this, _, _, cx| {
                        this.overlays.error = None;
                        this.heard("error dismissed", cx);
                    }))
                    .into_any_element(),
            );
        }
        open
    }
}

/// The gallery's palette, its commands filtered by `query` as an app would:
/// by name and detail.
fn palette(query: &str, cx: &mut Context<Gallery>) -> AnyElement {
    let save = format_shortcut("secondary-s", Keys::native());
    // Id, name, detail, icon, shortcut, group, disabled.
    let commands = [
        (
            "select",
            "Select",
            "Pick and move nodes",
            Icon::Select,
            Some("V"),
            "Tools",
            false,
        ),
        (
            "hand",
            "Hand",
            "Pan the view",
            Icon::Hand,
            Some("H"),
            "Tools",
            false,
        ),
        (
            "save",
            "Save model",
            "Write the open model to its file",
            Icon::Save,
            Some(save.as_str()),
            "File",
            false,
        ),
        (
            "export",
            "Export preview…",
            "Nothing to export yet",
            Icon::Download,
            None,
            "File",
            true,
        ),
        (
            "grid",
            "Show grid",
            "View",
            Icon::Grid,
            Some("G"),
            "View",
            false,
        ),
        (
            "fit",
            "Fit model",
            "View",
            Icon::Fit,
            Some("F"),
            "View",
            false,
        ),
        ("head", "head", "Part", Icon::Part, None, "Nodes", false),
        (
            "arm.left",
            "arm.left",
            "Part",
            Icon::Part,
            None,
            "Nodes",
            false,
        ),
        (
            "arm.right",
            "arm.right",
            "Part",
            Icon::Part,
            None,
            "Nodes",
            false,
        ),
        ("torso", "torso", "Part", Icon::Part, None, "Nodes", false),
        (
            "leg.left",
            "leg.left",
            "Part",
            Icon::Part,
            None,
            "Nodes",
            false,
        ),
        (
            "leg.right",
            "leg.right",
            "Part",
            Icon::Part,
            None,
            "Nodes",
            false,
        ),
    ];
    let query = query.to_lowercase();
    let shown = commands
        .into_iter()
        .filter(|(_, name, detail, ..)| format!("{name} {detail}").to_lowercase().contains(&query))
        .map(|(id, name, detail, icon, shortcut, group, disabled)| {
            let command = PaletteCommand::new(id, name)
                .detail(detail)
                .icon(icon)
                .group(group)
                .disabled(disabled);
            match shortcut {
                Some(shortcut) => command.shortcut(shortcut.to_owned()),
                None => command,
            }
        })
        // A big model's nodes: the results draw only the lines in view.
        .chain(
            (1..=1000)
                .map(|n| format!("strand_{n:04}"))
                .filter(|name| format!("{name} hair").contains(&query))
                .map(|name| {
                    PaletteCommand::new(name.clone(), name)
                        .detail("Hair")
                        .icon(Icon::Part)
                        .group("Nodes")
                }),
        );
    CommandPalette::new("palette")
        .placeholder("Search commands, tools, and nodes…")
        .commands(shown)
        .empty(
            "No matches",
            Some("Try a node name or an action like \u{201c}fit\u{201d}."),
        )
        .on_query(cx.listener(|this, query: &SharedString, _, cx| {
            this.overlays.query = query.clone();
            cx.notify();
        }))
        .on_choose(cx.listener(|this, id: &SharedString, _, cx| {
            this.overlays.palette = false;
            this.heard(format!("chose {id}"), cx);
        }))
        .on_close(cx.listener(|this, _, _, cx| {
            this.overlays.palette = false;
            this.heard("palette closed", cx);
        }))
        .into_any_element()
}
