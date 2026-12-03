//! Tab strips: a panel's views and the open documents.

use std::rc::Rc;

use gpui_kit::component::button::{Button as KitButton, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Selectable as _};
use gpui_kit::{
    App, ClickEvent, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, px,
};

use crate::basics::{CountBadge, Icon, IconButton, Reveal};
use crate::common::{ClickHandler, DISABLED_OPACITY, ValueHandler, alpha, into_element};
use crate::theme::TOKENS;

into_element!(TabStrip, DocumentTabs);

/// One tab of a [`TabStrip`].
#[must_use]
#[derive(Debug, Clone)]
pub struct Tab {
    value: SharedString,
    label: SharedString,
    icon: Option<Icon>,
    count: Option<usize>,
    attention: bool,
    disabled: bool,
    hidden: bool,
}

impl Tab {
    /// `value` is what the strip's handler hears; `label` what shows.
    pub fn new(value: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            icon: None,
            count: None,
            attention: false,
            disabled: false,
            hidden: false,
        }
    }

    pub const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A count badge after the label, as the web's review count.
    pub const fn count(mut self, count: Option<usize>) -> Self {
        self.count = count;
        self
    }

    /// Shows the count in the agent's colour.
    pub const fn attention(mut self, attention: bool) -> Self {
        self.attention = attention;
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Leaves the tab out, keeping its place in the app's list.
    pub const fn hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }
}

/// A row of tabs over a panel, as the web's `data-catchlight-panel-tabs`:
/// the selected tab is underlined in the accent. Its owner keeps which tab
/// is selected; the handler hears the tab asked for.
#[must_use]
pub struct TabStrip {
    id: ElementId,
    tabs: Vec<Tab>,
    selected: Option<SharedString>,
    pub(super) in_header: bool,
    on_select: Option<ValueHandler<SharedString>>,
}

impl TabStrip {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            tabs: Vec::new(),
            selected: None,
            in_header: false,
            on_select: None,
        }
    }

    pub fn tab(mut self, tab: Tab) -> Self {
        self.tabs.push(tab);
        self
    }

    pub fn selected(mut self, value: impl Into<SharedString>) -> Self {
        self.selected = Some(value.into());
        self
    }

    pub fn on_select(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for TabStrip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TabStrip")
            .field("id", &self.id)
            .field("tabs", &self.tabs)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for TabStrip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let height = if self.in_header { px(36.0) } else { px(38.0) };
        let mut strip = div()
            .id(self.id)
            .flex()
            .items_stretch()
            .flex_none()
            .gap(px(16.0))
            .h(height)
            .px(px(14.0))
            .min_w_0();
        if !self.in_header {
            strip = strip.border_b_1().border_color(t.divider);
        }
        let tabs = self.tabs.into_iter().filter(|tab| !tab.hidden).map(|tab| {
            let active = self.selected.as_ref() == Some(&tab.value);
            let color = if active { t.text } else { t.text_dim };
            let mut button = KitButton::new(ElementId::Name(tab.value.clone()))
                .accessibility_label(tab.label.clone())
                .custom(
                    ButtonCustomVariant::new(cx)
                        .foreground(color.into())
                        .hover(alpha(t.surface, 0.0).into())
                        .active(alpha(t.surface, 0.0).into()),
                )
                .selected(active)
                .disabled(tab.disabled)
                .flex_none()
                .h_full()
                .gap(px(6.0))
                .px(px(1.0))
                .rounded(px(0.0))
                .border_b_2()
                .border_color(if active {
                    t.accent
                } else {
                    alpha(t.accent, 0.0)
                })
                .bg(alpha(t.surface, 0.0))
                .text_color(color);
            if let Some(icon) = tab.icon {
                button = button.child(icon.sized(px(14.0)).text_color(color));
            }
            button = button.child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tab.label),
            );
            if let Some(count) = tab.count {
                button = button.child(CountBadge::new(count).attention(tab.attention));
            }
            if tab.disabled {
                button = button.opacity(DISABLED_OPACITY);
            } else if let Some(handler) = self.on_select.clone() {
                let value = tab.value;
                button = button.on_click(move |_, window, cx| handler(&value, window, cx));
            }
            button
        });
        strip.children(tabs)
    }
}

/// One open document of [`DocumentTabs`].
#[must_use]
#[derive(Debug, Clone)]
pub struct DocumentTab {
    value: SharedString,
    title: SharedString,
    dirty: bool,
    close_label: Option<SharedString>,
}

impl DocumentTab {
    pub fn new(value: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            title: title.into(),
            dirty: false,
            close_label: None,
        }
    }

    /// Names the close button for its tooltip and assistive technology;
    /// "Close" and the title without it.
    pub fn close_label(mut self, label: impl Into<SharedString>) -> Self {
        self.close_label = Some(label.into());
        self
    }

    /// Marks unsaved changes with a dot after the title.
    pub const fn dirty(mut self, dirty: bool) -> Self {
        self.dirty = dirty;
        self
    }
}

/// The open documents as tabs, as the web's open-model tabs: each closable,
/// the current one framed, with a new-document button after them. Its owner
/// keeps the list and which is current.
#[must_use]
pub struct DocumentTabs {
    id: ElementId,
    tabs: Vec<DocumentTab>,
    current: Option<SharedString>,
    new_label: SharedString,
    on_select: Option<ValueHandler<SharedString>>,
    on_close: Option<ValueHandler<SharedString>>,
    on_new: Option<ClickHandler>,
}

impl DocumentTabs {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            tabs: Vec::new(),
            current: None,
            new_label: "New".into(),
            on_select: None,
            on_close: None,
            on_new: None,
        }
    }

    pub fn tab(mut self, tab: DocumentTab) -> Self {
        self.tabs.push(tab);
        self
    }

    pub fn current(mut self, value: Option<SharedString>) -> Self {
        self.current = value;
        self
    }

    pub fn on_select(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }

    pub fn on_close(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_close = Some(Rc::new(handler));
        self
    }

    /// Shows the new-document button, named `label`, as "New model".
    pub fn on_new(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.new_label = label.into();
        self.on_new = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for DocumentTabs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentTabs")
            .field("id", &self.id)
            .field("tabs", &self.tabs)
            .field("current", &self.current)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for DocumentTabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let mut tabs = Vec::with_capacity(self.tabs.len());
        for tab in self.tabs {
            let current = self.current.as_ref() == Some(&tab.value);
            // Another tab's close button is built only while it is hovered.
            let reveal = Reveal::new(
                ElementId::Name(format!("{} close {}", self.id, tab.value).into()),
                window,
                cx,
            )
            .show(current);
            let mut title = div()
                .id("title")
                .flex()
                .items_center()
                .gap(px(4.0))
                .flex_1()
                .min_w_0()
                .h_full()
                .text_size(px(12.0))
                .text_color(if current { t.text } else { t.text_secondary })
                .child(div().min_w_0().text_ellipsis().child(tab.title.clone()));
            if tab.dirty {
                title = title.child(div().flex_none().size(px(4.0)).rounded_full().bg(t.warn));
            }
            if let Some(handler) = self.on_select.clone() {
                let value = tab.value.clone();
                title = title.on_click(move |_, window, cx| handler(&value, window, cx));
            }
            let on_close = self.on_close.clone();
            let button = reveal.build(window, cx, |_, _| {
                let mut button = IconButton::new(
                    ElementId::Name(format!("close-{}", tab.value).into()),
                    Icon::Close,
                    tab.close_label
                        .clone()
                        .unwrap_or_else(|| format!("Close {}", tab.title).into()),
                )
                .compact(true);
                if let Some(handler) = on_close {
                    let value = tab.value.clone();
                    button = button.on_click(move |_, window, cx| handler(&value, window, cx));
                }
                button
            });
            // The compact icon button's size, kept while it is not built.
            let close = div().flex().flex_none().size(px(22.0)).children(button);
            let mut tab_box = reveal
                .host(div().id(ElementId::Name(tab.value)))
                .flex()
                .items_center()
                .gap(px(4.0))
                .min_w_0()
                .max_w(px(200.0))
                .h(t.control_height)
                .pl(px(10.0))
                .pr(px(4.0))
                .rounded(t.radius)
                .border_1()
                .border_color(alpha(t.border_strong, 0.0))
                .child(title)
                .child(close);
            if current {
                tab_box = tab_box.bg(t.surface).border_color(t.border_strong);
            }
            tabs.push(tab_box);
        }
        let mut row = div()
            .id(self.id)
            .flex()
            .items_center()
            .gap(px(2.0))
            .min_w_0()
            .children(tabs);
        if let Some(handler) = self.on_new {
            row = row.child(
                IconButton::new("new", Icon::Plus, self.new_label)
                    .on_click(move |event, window, cx| handler(event, window, cx)),
            );
        }
        row
    }
}
