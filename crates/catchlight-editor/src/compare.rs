//! Compare: the top bar's button and the menu under it, which picks the two
//! sides, the layout and what is linked; and over the viewport, each pane's
//! label and the divider. The divider takes no pointer: a press on it
//! reaches the viewport, and the workbench drags it.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::room::view::{
    CompareButton, CompareMenu, CompareSideRow, CompareView, FlipButton, PaneLabel,
};
use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use catchlight_ui::{
    Button, ButtonVariant, Checkbox, Icon, Label, ListRow, Popover, TOKENS, column, row, tooltip,
};

use crate::chrome::{INSET, island};
use crate::controls;
use crate::shell::Shell;

/// Under the viewport's top row: the divider starts here.
const BELOW_TOP: f32 = INSET + 40.0;
/// The pane labels' top.
const LABEL_TOP: f32 = BELOW_TOP + 4.0;

impl Shell {
    /// The top bar's Compare button and, while open, its menu.
    pub(crate) fn compare_button(
        &self,
        button: &CompareButton,
        menu: Option<&CompareMenu>,
        flip: Option<&FlipButton>,
        session: SessionId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &TOKENS;
        let open = self.compare_open && button.enabled && menu.is_some();
        let enabled = button.enabled;
        let trigger = row()
            .id("compare")
            .h(px(28.0))
            .px(px(8.0))
            .gap(px(6.0))
            .rounded(t.radius)
            .border_1()
            .border_color(if button.active { t.accent } else { t.border })
            .bg(if button.active { t.accent_soft } else { t.well })
            .text_color(if enabled { t.text } else { t.text_dim })
            .tooltip(tooltip(button.title))
            .when(enabled, |trigger| {
                trigger
                    .cursor_pointer()
                    .hover(|style| style.bg(TOKENS.row_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.compare_open = !open;
                        this.compare_side_open = None;
                        cx.notify();
                    }))
            })
            .child(Icon::Panel.sized(px(14.0)).text_color(if button.active {
                t.accent
            } else {
                t.text_secondary
            }))
            .child(div().whitespace_nowrap().child(button.label.clone()))
            .child(Icon::Down.sized(px(12.0)).text_color(t.text_dim));
        let mut popover = Popover::new("compare-popover", open)
            .width(px(260.0))
            .trigger(trigger)
            .on_dismiss(cx.listener(|this, _, _, cx| {
                this.compare_open = false;
                this.compare_side_open = None;
                cx.notify();
            }));
        if open && let Some(menu) = menu {
            popover = popover.child(self.compare_menu(menu, flip, session, cx));
        }
        popover.into_any_element()
    }

    fn compare_menu(
        &self,
        menu: &CompareMenu,
        flip: Option<&FlipButton>,
        session: SessionId,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = &TOKENS;
        let mut body = column().gap(px(2.0));
        for side in &menu.sides {
            body = body.child(self.side_row(side, session, cx));
        }
        body = body.child(rule()).child(heading("Layout"));
        for button in &menu.layouts {
            let layout = button.layout;
            let mut line = row().gap(px(8.0)).child(radio(button.active && menu.on));
            if let Some(icon) = controls::icon(button.icon) {
                line = line.child(icon.sized(px(14.0)).text_color(t.text_secondary));
            }
            body = body.child(
                div()
                    .id(SharedString::from(format!(
                        "compare layout {}",
                        button.label
                    )))
                    .tooltip(tooltip(button.title))
                    .child(
                        ListRow::new(SharedString::from(format!(
                            "compare-layout-{}",
                            button.label
                        )))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(cx, |workbench| {
                                workbench.choose_compare_layout(session, layout).ok()
                            });
                        }))
                        .child(line.child(button.label)),
                    ),
            );
        }
        if let Some(flip) = flip {
            body = body.child(
                div().pl(px(26.0)).child(
                    Button::new("compare-flip", flip.label.clone())
                        .compact(true)
                        .tooltip(flip.title)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(cx, |workbench| workbench.flip(session).ok());
                        })),
                ),
            );
        }
        body = body.child(rule()).child(heading("Linked"));
        for toggle in &menu.links {
            let link = toggle.link;
            body = body.child(
                div()
                    .id(SharedString::from(format!("compare link {}", toggle.label)))
                    .px(px(8.0))
                    .py(px(3.0))
                    .tooltip(tooltip(toggle.title))
                    .child(
                        Checkbox::new(SharedString::from(format!("compare-link-{}", toggle.label)))
                            .label(toggle.label)
                            .checked(toggle.on && menu.on)
                            .disabled(!menu.on)
                            .on_change(cx.listener(move |this, on: &bool, _, cx| {
                                let on = *on;
                                this.act(cx, |workbench| {
                                    workbench.set_link(session, link, on).ok()
                                });
                            })),
                    ),
            );
        }
        body = body.child(rule()).child(
            Button::new("compare-swap", menu.swap)
                .icon(Icon::Arrow)
                .variant(ButtonVariant::Text)
                .full_width(true)
                .disabled(!menu.can_swap)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| workbench.swap_compare_sides(session).ok());
                })),
        );
        if let Some(stop) = menu.stop {
            body = body.child(
                Button::new("compare-stop", stop)
                    .icon(Icon::Close)
                    .variant(ButtonVariant::Text)
                    .full_width(true)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.compare_open = false;
                        this.act(cx, |workbench| workbench.back_to_current(session).ok());
                    })),
            );
        }
        body
    }

    /// A side's row, which unfolds the list of what it can show in place: a
    /// list opened as its own overlay would close the menu it sits in.
    fn side_row(&self, side: &CompareSideRow, session: SessionId, cx: &mut Context<Self>) -> Div {
        let t = &TOKENS;
        let which = side.which;
        let expanded = self.compare_side_open == Some(which);
        let mut rows = column().child(
            div()
                .id(("compare side tip", which as usize))
                .tooltip(tooltip(side.title.clone()))
                .child(
                    ListRow::new(("compare-side", which as usize))
                        .selected(expanded)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.compare_side_open = (!expanded).then_some(which);
                            cx.notify();
                        }))
                        .child(
                            row()
                                .w_full()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex_none()
                                        .w(px(18.0))
                                        .text_color(t.accent)
                                        .child(which.letter()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(side.label.clone()),
                                )
                                .child(
                                    if expanded { Icon::Down } else { Icon::Chevron }
                                        .sized(px(12.0))
                                        .text_color(t.text_dim),
                                ),
                        ),
                ),
        );
        if expanded {
            let mut list = column().pl(px(18.0));
            for (index, choice) in side.choices.iter().enumerate() {
                let chosen = choice.side;
                list = list.child(
                    ListRow::new(SharedString::from(format!(
                        "compare-choice-{}-{index}",
                        which.letter()
                    )))
                    .selected(choice.selected)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.compare_side_open = None;
                        this.act(cx, |workbench| {
                            workbench.choose_compare_side(session, which, chosen).ok()
                        });
                    }))
                    .child(
                        row()
                            .gap(px(6.0))
                            .child(choice.label.clone())
                            .when(choice.selected, |line| {
                                line.child(Icon::Check.sized(px(12.0)).text_color(t.accent))
                            }),
                    ),
                );
            }
            rows = rows.child(list);
        }
        rows
    }

    /// The divider and each pane's label, over the viewport.
    pub(crate) fn compare_chrome(
        &self,
        compare: &CompareView,
        session: SessionId,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = &TOKENS;
        let width = self
            .placed
            .get()
            .map_or(0.0, |placed| placed.size[0] as f32 / placed.scale);
        let mut chrome = Vec::new();
        if let Some(divider) = &compare.divider {
            let color = if divider.draggable {
                t.accent
            } else {
                t.border_strong
            };
            chrome.push(
                div()
                    .absolute()
                    .top(px(BELOW_TOP))
                    .bottom_0()
                    .left(px(divider.x - 1.0))
                    .w(px(2.0))
                    .bg(color)
                    .into_any_element(),
            );
            if divider.draggable {
                // A grip halfway down, wider than the line.
                chrome.push(
                    div()
                        .absolute()
                        .top(px(BELOW_TOP))
                        .bottom_0()
                        .left(px(divider.x - 5.0))
                        .w(px(10.0))
                        .flex()
                        .items_center()
                        .child(div().w(px(10.0)).h(px(40.0)).bg(color))
                        .into_any_element(),
                );
            }
        }
        for label in &compare.labels {
            chrome.push(pane_label(label, width, session, cx));
        }
        chrome
    }
}

fn rule() -> Div {
    div().my(px(4.0)).h(px(1.0)).bg(TOKENS.divider)
}

fn heading(text: &'static str) -> Div {
    div()
        .px(px(8.0))
        .pt(px(2.0))
        .child(Label::new(text).small(true).color(TOKENS.text_dim))
}

/// A radio mark: a ring, filled while chosen.
fn radio(on: bool) -> Div {
    div()
        .flex_none()
        .size(px(12.0))
        .rounded_full()
        .border_1()
        .border_color(if on {
            TOKENS.accent
        } else {
            TOKENS.border_strong
        })
        .flex()
        .items_center()
        .justify_center()
        .when(on, |ring| {
            ring.child(div().size(px(6.0)).rounded_full().bg(TOKENS.accent))
        })
}

/// Which side a pane shows, inside its top corner; `width` is the
/// viewport's, in logical pixels.
fn pane_label(
    label: &PaneLabel,
    width: f32,
    session: SessionId,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let mut tag = island(("pane-label", label.which as usize), cx)
        .top(px(LABEL_TOP))
        .h(px(26.0))
        .px(px(8.0))
        .text_size(px(12.0))
        .text_color(TOKENS.text)
        .child(label.text.clone());
    if let Some(title) = &label.flip {
        tag = tag
            .gap(px(6.0))
            .child(Icon::History.sized(px(12.0)).text_color(TOKENS.text_dim))
            .cursor_pointer()
            .hover(|style| style.bg(TOKENS.row_hover))
            .tooltip(tooltip(title.clone()))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.act(cx, |workbench| workbench.flip(session).ok());
            }));
    }
    if label.at_right {
        tag.right(px(width - label.right + INSET))
    } else {
        tag.left(px(label.left + INSET))
    }
    .into_any_element()
}
