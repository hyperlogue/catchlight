//! Rows, cards, disclosure sections and empty states.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement, RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, px, relative,
};

use crate::basics::Icon;
use crate::common::{ClickHandler, ValueHandler, alpha, into_element};
use crate::theme::TOKENS;

into_element!(ListRow, Card, Disclosure, EmptyState);

/// A row of a panel's list, as the web's expression rows: content that
/// lays out in a line, then actions at the right end.
#[must_use]
pub struct ListRow {
    id: ElementId,
    selected: bool,
    warned: bool,
    content: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    on_click: Option<ClickHandler>,
}

impl ListRow {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            selected: false,
            warned: false,
            content: Vec::new(),
            actions: Vec::new(),
            on_click: None,
        }
    }

    pub const fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Edges the row in the warning colour, as a row that needs attention.
    pub const fn warned(mut self, warned: bool) -> Self {
        self.warned = warned;
        self
    }

    /// Adds an action, as a button, at the row's right end.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl ParentElement for ListRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.content.extend(elements);
    }
}

impl std::fmt::Debug for ListRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ListRow")
            .field("id", &self.id)
            .field("selected", &self.selected)
            .field("warned", &self.warned)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for ListRow {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let mut row = div()
            .id(self.id)
            .flex()
            .items_center()
            .gap(px(6.0))
            .min_w_0()
            .min_h(px(30.0))
            .pl(px(8.0))
            .pr(px(4.0))
            .rounded(t.radius)
            .border_1()
            .border_color(alpha(t.warn, 0.0))
            .text_size(px(12.0))
            .text_color(t.text);
        row = if self.selected {
            row.bg(t.accent_soft)
        } else {
            row.hover(|style| style.bg(TOKENS.row_hover))
        };
        if self.warned {
            row = row.border_color(alpha(t.warn, 0.35));
        }
        if let Some(handler) = self.on_click {
            row = row.on_click(move |event, window, cx| handler(event, window, cx));
        }
        row.child(
            div()
                .flex()
                .flex_1()
                .items_center()
                .gap(px(6.0))
                .min_w_0()
                .children(self.content),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.0))
                .children(self.actions),
        )
    }
}

/// A raised box on a panel with its content centred, as the web's model
/// statistics.
#[must_use]
pub struct Card {
    content: Vec<AnyElement>,
}

impl Card {
    pub const fn new() -> Self {
        Self {
            content: Vec::new(),
        }
    }
}

impl Default for Card {
    fn default() -> Self {
        Self::new()
    }
}

impl ParentElement for Card {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.content.extend(elements);
    }
}

impl std::fmt::Debug for Card {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Card").finish_non_exhaustive()
    }
}

impl RenderOnce for Card {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.0))
            .min_w_0()
            .py(px(12.0))
            .px(px(8.0))
            .rounded(px(8.0))
            .bg(t.surface)
            .text_size(t.font_size)
            .text_color(t.text)
            .children(self.content)
    }
}

/// A titled section that opens and closes, as the web's
/// `data-catchlight-disclosure`. Its owner keeps whether it is open.
#[must_use]
pub struct Disclosure {
    id: ElementId,
    title: SharedString,
    open: bool,
    badge: Option<SharedString>,
    content: Vec<AnyElement>,
    on_toggle: Option<ValueHandler<bool>>,
}

impl Disclosure {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>, open: bool) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            open,
            badge: None,
            content: Vec::new(),
            on_toggle: None,
        }
    }

    /// A short figure at the summary's right end, as a count.
    pub fn badge(mut self, badge: impl Into<SharedString>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    /// Hears the state the summary asks for.
    pub fn on_toggle(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }
}

impl ParentElement for Disclosure {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.content.extend(elements);
    }
}

impl std::fmt::Debug for Disclosure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Disclosure")
            .field("id", &self.id)
            .field("title", &self.title)
            .field("open", &self.open)
            .field("badge", &self.badge)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for Disclosure {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let focus = crate::common::tab_stop(&self.id, true, window, cx);
        let chevron = Icon::Chevron.sized(px(11.0)).text_color(t.text_dim);
        let chevron = if self.open {
            chevron.with_transformation(gpui_kit::Transformation::rotate(gpui_kit::radians(
                std::f32::consts::FRAC_PI_2,
            )))
        } else {
            chevron
        };
        let mut summary = div()
            .id("summary")
            .flex()
            .items_center()
            .gap(px(7.0))
            .min_h(px(34.0))
            .py(px(8.0))
            .px(px(14.0))
            .text_size(px(12.0))
            .text_color(t.text_secondary)
            .track_focus(&focus)
            .focus_visible(|style| style.shadow(crate::inputs::ring(TOKENS.accent)))
            .child(chevron)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title),
            );
        if let Some(badge) = self.badge {
            summary = summary.child(
                div()
                    .flex_none()
                    .py(px(2.0))
                    .px(px(7.0))
                    .rounded(px(4.0))
                    .bg(t.surface)
                    .text_size(t.font_size_small)
                    .font_weight(FontWeight::NORMAL)
                    .text_color(t.text_dim)
                    .child(badge),
            );
        }
        if let Some(handler) = self.on_toggle {
            let open = !self.open;
            let keyed = handler.clone();
            summary = summary
                .on_click(move |event, window, cx| {
                    // Enter and Space act as they go down; gpui's click as
                    // they come up would act a second time.
                    if !event.is_keyboard() {
                        handler(&open, window, cx);
                    }
                })
                .on_key_down(move |event: &gpui_kit::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        cx.stop_propagation();
                        keyed(&open, window, cx);
                    }
                });
        }
        let mut section = div()
            .id(self.id)
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(t.border)
            .child(summary);
        if self.open {
            section = section.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .px(px(14.0))
                    .pb(px(12.0))
                    .children(self.content),
            );
        }
        section
    }
}

/// What a panel shows when it has nothing to list, as the web's
/// `data-catchlight-empty-state`: an icon, a title and a line of help.
#[must_use]
#[derive(Debug, Clone)]
pub struct EmptyState {
    icon: Icon,
    title: SharedString,
    body: Option<SharedString>,
}

impl EmptyState {
    pub fn new(icon: Icon, title: impl Into<SharedString>) -> Self {
        Self {
            icon,
            title: title.into(),
            body: None,
        }
    }

    pub fn body(mut self, body: impl Into<SharedString>) -> Self {
        self.body = Some(body.into());
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let mut state = div()
            .flex()
            .flex_col()
            .items_center()
            .py(px(32.0))
            .px(px(20.0))
            .text_color(t.text_dim)
            .child(
                self.icon
                    .sized(px(28.0))
                    .text_color(t.text_dim)
                    .mb(px(12.0)),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight(550.0))
                    .text_color(t.text_secondary)
                    .child(self.title),
            );
        if let Some(body) = self.body {
            state = state.child(
                div()
                    .max_w(px(240.0))
                    .mt(px(7.0))
                    .text_size(px(12.0))
                    .line_height(relative(1.8))
                    .text_center()
                    .child(body),
            );
        }
        state
    }
}
