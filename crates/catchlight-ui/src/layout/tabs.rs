//! Tab strips: a panel's views and the open documents.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button as KitButton, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, FocusableExt as _, Selectable as _};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    KeyContext, KeyDownEvent, ParentElement as _, Pixels, RenderOnce, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, px,
};

use crate::basics::{CountBadge, Icon, IconButton, Reveal};
use crate::common::{ClickHandler, DISABLED_OPACITY, ValueHandler, alpha, into_element, tab_stop};
use crate::overlays::tooltip;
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
    tooltip: Option<SharedString>,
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
            tooltip: None,
        }
    }

    /// Text shown on hover, as why a disabled tab is off.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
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

/// What a strip of tabs that scrolls sideways keeps: where it scrolled,
/// and which tab it last brought into view for the focus and for the
/// choice. Cells, so noting them while drawing writes no entity.
#[derive(Default)]
struct InView {
    scroll: ScrollHandle,
    focused: RefCell<Option<SharedString>>,
    chosen: RefCell<Option<SharedString>>,
    /// The strip's width as last drawn.
    width: Rc<Cell<Pixels>>,
}

/// The key context entry naming a strip's tab, which tells the tab
/// holding the focus.
const STRIP: &str = "catchlight-strip";
const TAB: &str = "catchlight-tab";

/// A strip kept in view: its scroll position, turned to bring into view
/// the tab that took the focus or the chosen tab when the choice changed,
/// the name its tabs give in their key contexts, and the tab focused.
struct Kept {
    scroll: ScrollHandle,
    strip: SharedString,
    focused: Option<SharedString>,
    /// Drawn after the tabs: when the strip's width changed, as a window or
    /// a panel resized, brings the focused or chosen tab back into view.
    probe: AnyElement,
}

fn keep_in_view(
    id: &ElementId,
    values: &[SharedString],
    chosen: Option<&SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> Kept {
    let kept = window.use_keyed_state(
        ElementId::NamedChild(Arc::new(id.clone()), "in view".into()),
        cx,
        |_, _| InView::default(),
    );
    let strip: SharedString = kept.entity_id().to_string().into();
    let focused = focused_tab(&strip, window, cx);
    let kept = kept.read(cx);
    let mut target = None;
    if kept.chosen.borrow().as_ref() != chosen {
        kept.chosen.replace(chosen.cloned());
        target = chosen.cloned();
    }
    if *kept.focused.borrow() != focused {
        kept.focused.replace(focused.clone());
        target = focused.clone().or(target);
    }
    let index_of = |value: Option<&SharedString>| {
        value.and_then(|value| values.iter().position(|each| each == value))
    };
    if let Some(index) = index_of(target.as_ref()) {
        kept.scroll.scroll_to_item(index);
    }
    let shown = index_of(focused.as_ref().or(chosen));
    let (scroll, width) = (kept.scroll.clone(), kept.width.clone());
    // After the strip's own prepaint, so its width is this frame's; the
    // scroll it asks for lands on the next frame, which it asks for.
    let probe = canvas(
        move |_, window, _| {
            let now = scroll.bounds().size.width;
            if width.replace(now) != now
                && let Some(index) = shown
            {
                scroll.scroll_to_item(index);
                window.request_animation_frame();
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_0()
    .into_any_element();
    Kept {
        scroll: kept.scroll.clone(),
        strip,
        focused,
        probe,
    }
}

/// The tab of `strip` on the focus path, as the window was last drawn.
fn focused_tab(strip: &SharedString, window: &Window, cx: &App) -> Option<SharedString> {
    // gpui's context stack panics on a frame without the focused element.
    let focused = window.focused(cx)?;
    if !focused.is_rendered(window) {
        return None;
    }
    window.context_stack().iter().find_map(|context| {
        (context.get(STRIP) == Some(strip))
            .then(|| context.get(TAB).cloned())
            .flatten()
    })
}

/// A strip's tab, in a slot whose key context names it and whose `margin`
/// keeps a focus ring drawn outside the tab inside the strip when it is
/// brought into view.
fn tab_slot(
    strip: &SharedString,
    value: &SharedString,
    margin: f32,
    tab: impl IntoElement,
) -> gpui_kit::Div {
    let mut context = KeyContext::default();
    context.set(STRIP, strip.clone());
    context.set(TAB, value.clone());
    div()
        .key_context(context)
        .flex()
        .flex_none()
        .h_full()
        .px(px(margin))
        .child(tab)
}

/// Room around each tab for its 2 px focus ring, so a tab brought into
/// view shows its ring whole.
const SLOT_MARGIN: f32 = 2.0;

impl RenderOnce for TabStrip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let height = if self.in_header { px(36.0) } else { px(38.0) };
        let values: Vec<SharedString> = self
            .tabs
            .iter()
            .filter(|tab| !tab.hidden)
            .map(|tab| tab.value.clone())
            .collect();
        let kept = keep_in_view(&self.id, &values, self.selected.as_ref(), window, cx);
        let (scroll, strip_name) = (kept.scroll, kept.strip);
        let ringed = kept.focused.filter(|_| window.last_input_was_keyboard());
        // Narrower than its tabs, it scrolls sideways, its scrollbar hidden
        // as the web's.
        let mut strip = div()
            .id(self.id)
            .flex()
            .items_stretch()
            .gap(px(16.0 - 2.0 * SLOT_MARGIN))
            .h(height)
            .px(px(14.0 - SLOT_MARGIN))
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&scroll);
        if !self.in_header {
            strip = strip.border_b_1().border_color(t.divider);
        }
        let tabs = self.tabs.into_iter().filter(|tab| !tab.hidden).map(|tab| {
            let active = self.selected.as_ref() == Some(&tab.value);
            let value = tab.value.clone();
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
                .focus_ring(false)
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
            let slot = match tab.tooltip {
                Some(text) => tab_slot(
                    &strip_name,
                    &value,
                    SLOT_MARGIN,
                    div()
                        .id(ElementId::Name(format!("{value}-tooltip").into()))
                        .flex()
                        .h_full()
                        .tooltip(tooltip(text))
                        .child(button),
                ),
                None => tab_slot(&strip_name, &value, SLOT_MARGIN, button),
            };
            // The ring sits inside the slot: one outside the tab would be
            // cut by the strip, which clips as it scrolls and is no taller
            // than the tabs.
            if ringed.as_ref() == Some(&value) {
                slot.relative().child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(3.0))
                        .border_2()
                        .border_color(t.accent),
                )
            } else {
                slot
            }
        });
        strip.children(tabs).child(kept.probe)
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
        let values: Vec<SharedString> = self.tabs.iter().map(|tab| tab.value.clone()).collect();
        let kept = keep_in_view(&self.id, &values, self.current.as_ref(), window, cx);
        let (scroll, strip_name) = (kept.scroll, kept.strip);
        // No tab is wider than the strip as last drawn, so the one brought
        // into view shows whole, its title cut short.
        let room = scroll.bounds().size.width;
        let widest = if room > px(0.0) {
            room.min(px(200.0))
        } else {
            px(200.0)
        };
        let mut tabs = Vec::with_capacity(self.tabs.len());
        for tab in self.tabs {
            let current = self.current.as_ref() == Some(&tab.value);
            let value = tab.value.clone();
            let title_id = ElementId::Name(format!("{} title {}", self.id, tab.value).into());
            let focus = tab_stop(&title_id, true, window, cx);
            // Another tab's close button is built only while it is hovered.
            let reveal = Reveal::new(
                ElementId::Name(format!("{} close {}", self.id, tab.value).into()),
                window,
                cx,
            )
            .show(current);
            let mut title = div()
                .id("title")
                .track_focus(&focus)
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
                let (clicked, keyed) = (tab.value.clone(), tab.value.clone());
                let by_key = handler.clone();
                title = title
                    .on_click(move |event, window, cx| {
                        // Enter and Space choose as they go down.
                        if !event.is_keyboard() {
                            handler(&clicked, window, cx);
                        }
                    })
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            by_key(&keyed, window, cx);
                            cx.stop_propagation();
                        }
                    });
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
                .max_w(widest)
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
            // The title's keyboard focus shows on the tab's own border: a
            // ring's shadow would fill an unchosen tab, which has no
            // background.
            if focus.is_focused(window) && window.last_input_was_keyboard() {
                tab_box = tab_box.border_color(t.accent);
            }
            // A tab keeps its width; where they do not all fit, the strip
            // scrolls rather than squeeze every title to an ellipsis.
            // The focus shows on the tab's own border, inside it.
            tabs.push(tab_slot(&strip_name, &value, 0.0, tab_box));
        }
        // The tabs scroll sideways, the new button beside them staying.
        let strip = div()
            .id(self.id.clone())
            .flex()
            .items_center()
            .gap(px(2.0))
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&scroll)
            .children(tabs)
            .child(kept.probe);
        let mut row = div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .min_w_0()
            .child(strip);
        if let Some(handler) = self.on_new {
            row = row.child(
                IconButton::new("new", Icon::Plus, self.new_label)
                    .on_click(move |event, window, cx| handler(event, window, cx)),
            );
        }
        row
    }
}
