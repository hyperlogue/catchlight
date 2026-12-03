//! The overlays section: dialogs, popovers, toasts and tooltips.

use catchlight_ui::gpui::{
    AnyElement, Context, IntoElement, ParentElement as _, SharedString, Styled as _, Window, px,
};
use catchlight_ui::{
    Button, ButtonVariant, Icon, IconButton, Label, Modal, Popover, TextField, TextFieldState,
    Toast, column, row,
};

use crate::{Gallery, section_panel};

/// What the overlays section shows and its owner keeps.
pub struct Overlays {
    dialog: Option<bool>,
    popover: bool,
    notice: Option<SharedString>,
    error: Option<SharedString>,
    name: TextFieldState,
    notices: usize,
}

impl Overlays {
    pub fn new(window: &mut Window, cx: &mut Context<Gallery>) -> Self {
        let name = TextFieldState::new("File name", window, cx);
        name.set_value("lan.clm", window, cx);
        Self {
            dialog: None,
            popover: false,
            notice: None,
            error: None,
            name,
            notices: 0,
        }
    }
}

impl Gallery {
    /// The section's controls; its open overlays come from
    /// [`Gallery::open_overlays`].
    pub fn overlays(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.overlays;
        let popover = Popover::new("version-popover", s.popover)
            .trigger(
                Button::new("open-popover", "Versions")
                    .icon(Icon::History)
                    .selected(s.popover)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.overlays.popover = !this.overlays.popover;
                        cx.notify();
                    })),
            )
            .on_dismiss(cx.listener(|this, _, _, cx| {
                this.overlays.popover = false;
                this.heard("popover dismissed", cx);
            }))
            .child(
                column()
                    .gap(px(6.0))
                    .p(px(8.0))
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
            .child(section_panel("Popover", row().child(popover)))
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
                    .on_close(close)
                    .child(Label::hint(
                        "Your .clm file contains the complete model and its artwork.",
                    ))
                    .child(column().mt(px(12.0)).child(TextField::new(&s.name)))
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
