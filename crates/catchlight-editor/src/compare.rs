//! The view switch atop the viewport and a compare's chrome: the bar that
//! picks its sides, layout and links, each pane's label and the divider.
//! The divider takes no pointer: a press on it reaches the viewport, and
//! the workbench drags it.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::room::view::{
    CompareView, PaneLabel, Side, SideChoice, ViewSwitch,
};
use catchlight_ui::gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use catchlight_ui::{Button, DropdownItem, DropdownMenu, Icon, TOKENS, row, tooltip};

use crate::chrome::{INSET, island};
use crate::controls;
use crate::shell::Shell;

/// The compare bar's top, where a held version's banner sits.
const BAR_TOP: f32 = INSET + 44.0;
/// Just under the compare bar: the divider starts here, clear of the bar
/// and the view switch above it.
const BELOW_BAR: f32 = BAR_TOP + 38.0;
/// The pane labels' top.
const LABEL_TOP: f32 = BELOW_BAR + 4.0;

/// A rounds chip carried onto another chip, or onto Live.
#[derive(Debug, Clone, Copy)]
pub struct DraggedRound(pub Side);

/// What follows the pointer while a chip is dragged.
pub struct Ghost(pub SharedString);

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(7.0))
            .py(px(3.0))
            .bg(TOKENS.surface)
            .border_1()
            .border_color(TOKENS.accent)
            .text_size(px(11.5))
            .text_color(TOKENS.text)
            .child(self.0.clone())
    }
}

/// One version a menu offers, ticked while it is the one shown.
pub fn choice_item(choice: &SideChoice) -> DropdownItem {
    let item = DropdownItem::new(choice.label.clone());
    if choice.selected {
        item.icon(Icon::Check)
    } else {
        item
    }
}

impl Shell {
    /// Live, Version and Compare.
    pub(crate) fn view_switch(
        &self,
        switch: &ViewSwitch,
        session: SessionId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut bar = island("view-switch", cx).relative().flex_none();
        for button in &switch.buttons {
            let mode = button.mode;
            bar = bar.child(
                Button::new(button.label, button.label)
                    .tooltip(button.title)
                    .selected(button.active)
                    .disabled(!button.enabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |workbench| workbench.set_view_mode(session, mode).ok());
                    })),
            );
        }
        bar.into_any_element()
    }

    /// The divider, the compare bar and the pane labels, over the
    /// viewport.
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
                    .top(px(BELOW_BAR))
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
                        .top(px(BELOW_BAR))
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
        chrome.push(self.compare_bar(compare, session, cx));
        for label in &compare.labels {
            chrome.push(pane_label(label, width, cx));
        }
        chrome
    }

    fn compare_bar(
        &self,
        compare: &CompareView,
        session: SessionId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &TOKENS;
        let mut bar = island("compare-bar", cx).relative().flex_none();
        for side in &compare.sides {
            let which = side.which;
            let mut menu = DropdownMenu::new(
                ("compare-side", which as usize),
                format!("{} · {}", which.letter(), side.label),
            );
            for choice in &side.choices {
                let chosen = choice.side;
                menu = menu.item(choice_item(choice).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.act(cx, |workbench| {
                            workbench.set_compare_side(session, which, chosen).ok()
                        });
                    },
                )));
            }
            bar = bar.child(
                div()
                    .id(("compare-side-tip", which as usize))
                    .tooltip(tooltip(side.title.clone()))
                    .child(menu),
            );
        }
        bar = bar.child(separator());
        for button in &compare.layouts {
            let layout = button.layout;
            let mut entry = Button::new(button.label, button.label)
                .tooltip(button.title)
                .selected(button.active)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| {
                        workbench.set_compare_layout(session, layout).ok()
                    });
                }));
            if let Some(icon) = controls::icon(button.icon) {
                entry = entry.icon(icon);
            }
            bar = bar.child(entry);
        }
        if let Some(flip) = &compare.flip {
            bar = bar.child(
                Button::new("compare-flip", flip.label.clone())
                    .tooltip(flip.title)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |workbench| workbench.flip(session).ok());
                    })),
            );
        }
        bar = bar.child(separator()).child(
            div()
                .px(px(4.0))
                .text_size(px(11.0))
                .text_color(t.text_dim)
                .child("Linked"),
        );
        for toggle in &compare.links {
            let (link, on) = (toggle.link, toggle.on);
            bar = bar.child(
                Button::new(toggle.label, toggle.label)
                    .compact(true)
                    .tooltip(toggle.title)
                    .selected(on)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |workbench| workbench.set_link(session, link, !on).ok());
                    })),
            );
        }
        row()
            .absolute()
            .top(px(BAR_TOP))
            .left(px(INSET))
            .right(px(INSET))
            .justify_center()
            .child(bar)
            .into_any_element()
    }
}

fn separator() -> AnyElement {
    div()
        .mx(px(4.0))
        .w(px(1.0))
        .h(px(18.0))
        .bg(TOKENS.border_strong)
        .into_any_element()
}

/// Which side a pane shows, inside its top corner; `width` is the
/// viewport's, in logical pixels.
fn pane_label(label: &PaneLabel, width: f32, cx: &mut Context<Shell>) -> AnyElement {
    let tag = island(("pane-label", label.which as usize), cx)
        .top(px(LABEL_TOP))
        .h(px(26.0))
        .px(px(8.0))
        .text_size(px(12.0))
        .text_color(TOKENS.text)
        .child(label.text.clone());
    if label.at_right {
        tag.right(px(width - label.right + INSET))
    } else {
        tag.left(px(label.left + INSET))
    }
    .into_any_element()
}
