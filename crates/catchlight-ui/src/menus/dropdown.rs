//! A menu that opens below a button.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
    App, ClickEvent, Context, Div, ElementId, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, RenderOnce, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use super::panel::{Line, Run, menu_list};
use super::shortcut::shortcut_hint;
use crate::basics::Icon;
use crate::common::{ClickHandler, DISABLED_OPACITY, into_element, tab_stop};
use crate::overlays::{Measured, popup};
use crate::theme::TOKENS;

into_element!(DropdownMenu);

/// One entry of a [`DropdownMenu`].
#[must_use]
pub struct DropdownItem {
    label: SharedString,
    icon: Option<Icon>,
    shortcut: Option<SharedString>,
    disabled: bool,
    on_click: Option<ClickHandler>,
}

impl DropdownItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            shortcut: None,
            disabled: false,
            on_click: None,
        }
    }

    pub const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The shortcut hint, in gpui's keystroke syntax, as "secondary-s";
    /// it shows in the platform's spelling. The menu does not bind it.
    pub fn shortcut(mut self, keystrokes: &str) -> Self {
        self.shortcut = Some(shortcut_hint(keystrokes));
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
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

impl std::fmt::Debug for DropdownItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DropdownItem")
            .field("label", &self.label)
            .field("icon", &self.icon)
            .field("shortcut", &self.shortcut)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

enum Entry {
    Item(DropdownItem),
    Separator,
}

/// A button that opens a menu below it, as the web's `data-catchlight-menu`
/// summaries. Click, Enter or Space opens it; in it the arrows move, Enter
/// picks and Escape or a click outside closes it.
#[must_use]
pub struct DropdownMenu {
    id: ElementId,
    label: SharedString,
    icon: Option<Icon>,
    disabled: bool,
    entries: Vec<Entry>,
}

impl DropdownMenu {
    /// A text button with a chevron, as the web's File and Edit menus.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            disabled: false,
            entries: Vec::new(),
        }
    }

    /// An icon-only button named `label`, as the web's Add node menu.
    pub fn icon(id: impl Into<ElementId>, icon: Icon, label: impl Into<SharedString>) -> Self {
        Self {
            icon: Some(icon),
            ..Self::new(id, label)
        }
    }

    pub fn item(mut self, item: DropdownItem) -> Self {
        self.entries.push(Entry::Item(item));
        self
    }

    pub fn separator(mut self) -> Self {
        self.entries.push(Entry::Separator);
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl std::fmt::Debug for DropdownMenu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DropdownMenu")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("icon", &self.icon)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

/// A menu's open state, kept while its button is shown.
pub struct MenuState {
    pub open: bool,
    pub highlighted: Option<usize>,
    pub trigger: Measured,
    pub list: FocusHandle,
}

impl MenuState {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            open: false,
            highlighted: None,
            trigger: Measured::default(),
            list: cx.focus_handle(),
        }
    }
}

/// The web's menu summary: secondary text, 12 px, the surface when hovered
/// or open, and the focus ring when the keyboard focused it.
pub fn trigger(id: ElementId, open: bool) -> Stateful<Div> {
    let t = &TOKENS;
    let trigger = div()
        .id(id)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(7.0))
        .h(t.control_height)
        .px(px(8.0))
        .rounded(px(5.0))
        .text_size(px(12.0))
        .text_color(t.text_secondary)
        .hover(|style| style.bg(TOKENS.surface))
        // The ring's shadow fills what it surrounds, so it needs the surface
        // under it.
        .focus_visible(|style| {
            style
                .bg(TOKENS.surface)
                .shadow(crate::inputs::ring(TOKENS.accent))
        });
    if open { trigger.bg(t.surface) } else { trigger }
}

/// Opens or closes `state`'s menu, moving the focus into it or back to
/// `button`.
pub fn set_open(
    state: &Entity<MenuState>,
    open: bool,
    button: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let list = state.update(cx, |state, cx| {
        state.open = open;
        state.highlighted = None;
        cx.notify();
        state.list.clone()
    });
    if open {
        window.focus(&list, cx);
    } else {
        window.focus(button, cx);
    }
}

impl RenderOnce for DropdownMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let button = tab_stop(&self.id, !self.disabled, window, cx);
        let state = window.use_keyed_state(
            ElementId::NamedChild(Arc::new(self.id.clone()), "menu".into()),
            cx,
            |_, cx| MenuState::new(cx),
        );
        let (open, highlighted, measured, list) = {
            let state = state.read(cx);
            (
                state.open && !self.disabled,
                state.highlighted,
                state.trigger.clone(),
                state.list.clone(),
            )
        };
        let mut menu = trigger(self.id.clone(), open)
            .track_focus(&button)
            .child(measured.probe());
        menu = match self.icon {
            Some(icon) => menu.child(icon.sized(px(18.0)).text_color(t.text_secondary)),
            None => menu
                .child(self.label.clone())
                .child(Icon::Down.sized(px(11.0)).text_color(t.text_secondary)),
        };
        if self.disabled {
            return menu.opacity(DISABLED_OPACITY);
        }
        let (clicked, keyed) = (state.clone(), state.clone());
        let (click_button, key_button) = (button.clone(), button.clone());
        menu = menu
            .on_click(move |event, window, cx| {
                // Enter and Space act as they go down; gpui's click as
                // they come up would act a second time.
                if event.is_keyboard() {
                    return;
                }
                let open = !clicked.read(cx).open;
                set_open(&clicked, open, &click_button, window, cx);
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space" | "down") {
                    set_open(&keyed, true, &key_button, window, cx);
                    cx.stop_propagation();
                }
            });
        if open && let Some(bounds) = measured.get() {
            let lines = self
                .entries
                .into_iter()
                .map(|entry| match entry {
                    Entry::Separator => Line::Separator,
                    Entry::Item(item) => {
                        let handler = item.on_click;
                        let run: Run = Rc::new(move |window, cx| {
                            if let Some(handler) = &handler {
                                handler(&ClickEvent::default(), window, cx);
                            }
                        });
                        Line::Entry {
                            label: item.label,
                            icon: item.icon,
                            hint: item.shortcut,
                            checked: None,
                            disabled: item.disabled,
                            run,
                        }
                    }
                })
                .collect();
            let highlight = {
                let state = state.clone();
                Rc::new(move |at: Option<usize>, _: &mut Window, cx: &mut App| {
                    state.update(cx, |state, cx| {
                        state.highlighted = at;
                        cx.notify();
                    });
                })
            };
            let close: Run = {
                Rc::new(move |window: &mut Window, cx: &mut App| {
                    set_open(&state, false, &button, window, cx);
                })
            };
            menu = menu.child(popup(
                bounds,
                menu_list("menu", lines, highlighted, &list, highlight, close, bounds),
            ));
        }
        menu
    }
}
