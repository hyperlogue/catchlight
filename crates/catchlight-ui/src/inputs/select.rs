//! A choice of one option from a list that opens below its trigger.

use std::rc::Rc;

use gpui_kit::{
    App, ElementId, Entity, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, RenderOnce, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use super::field::ring;
use crate::basics::Icon;
use crate::common::{DISABLED_OPACITY, Density, ValueHandler, alpha, into_element, tab_stop};
use crate::overlays::{Measured, item, panel, popup};
use crate::theme::TOKENS;

into_element!(Select);

/// A choice of one option, as the web's `select`. Its owner keeps the
/// value and may change the options between renders: the handler hears the
/// option picked. Closed, up and down change the value; Enter or Space
/// opens the list, where up and down move, Enter picks and Escape closes.
/// Disabled options show dimmed and are passed over.
#[must_use]
pub struct Select {
    id: ElementId,
    /// Each option's value, label and whether it can be picked.
    options: Vec<(SharedString, SharedString, bool)>,
    selected: Option<SharedString>,
    placeholder: SharedString,
    disabled: bool,
    compact: bool,
    width: Option<Pixels>,
    on_change: Option<ValueHandler<SharedString>>,
}

impl Select {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            options: Vec::new(),
            selected: None,
            placeholder: SharedString::default(),
            disabled: false,
            compact: false,
            width: None,
            on_change: None,
        }
    }

    /// Adds an option: `value` is what the handler hears, `label` what shows.
    pub fn option(
        mut self,
        value: impl Into<SharedString>,
        label: impl Into<SharedString>,
    ) -> Self {
        self.options.push((value.into(), label.into(), true));
        self
    }

    /// Adds an option that shows dimmed and can't be picked, as an HTML
    /// `option disabled`.
    pub fn disabled_option(
        mut self,
        value: impl Into<SharedString>,
        label: impl Into<SharedString>,
    ) -> Self {
        self.options.push((value.into(), label.into(), false));
        self
    }

    /// The value shown; one that no option has shows the placeholder.
    pub fn selected(mut self, value: Option<SharedString>) -> Self {
        self.selected = value;
        self
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// The dock rows' denser size: 24 px tall with 11 px text.
    pub const fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    /// A fixed width, which a row does not shrink; without one the select
    /// is as wide as its container lets it be.
    pub const fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_change(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for Select {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Select")
            .field("id", &self.id)
            .field("options", &self.options)
            .field("selected", &self.selected)
            .field("placeholder", &self.placeholder)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Open {
    open: bool,
    highlighted: usize,
    trigger: Measured,
    /// The list's scroll, which follows the highlight.
    scroll: ScrollHandle,
}

/// Where up or down from `at` lands: the nearest option that can be
/// picked that way, or `at` itself at the ends.
pub fn step(at: Option<usize>, enabled: &[bool], down: bool) -> Option<usize> {
    let open = |index: &usize| enabled.get(*index).copied().unwrap_or(false);
    let found = match (at, down) {
        (None, _) => (0..enabled.len()).find(open),
        (Some(at), true) => (at + 1..enabled.len()).find(open),
        (Some(at), false) => (0..at).rev().find(open),
    };
    found.or(at)
}

impl RenderOnce for Select {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let focus = tab_stop(&self.id, !self.disabled, window, cx);
        let state: Entity<Open> =
            window.use_keyed_state(self.id.clone(), cx, |_, _| Open::default());
        let current = self
            .selected
            .as_ref()
            .and_then(|value| self.options.iter().position(|(v, _, _)| v == value));
        let (open, highlighted, trigger, scroll) = {
            let state = state.read(cx);
            (
                state.open && !self.disabled,
                state.highlighted,
                state.trigger.clone(),
                state.scroll.clone(),
            )
        };
        let focused = focus.is_focused(window);
        let enabled: Rc<[bool]> = self.options.iter().map(|(_, _, on)| *on).collect();
        let first = step(None, &enabled, true).unwrap_or(0);
        let options = Rc::new(self.options);
        let on_change = self.on_change;
        let pick = {
            let options = options.clone();
            let state = state.clone();
            move |index: usize, window: &mut Window, cx: &mut App| {
                state.update(cx, |state, cx| {
                    state.open = false;
                    cx.notify();
                });
                if let (Some(handler), Some((value, _, true))) = (&on_change, options.get(index))
                    && Some(index) != current
                {
                    handler(value, window, cx);
                }
            }
        };
        let pick = Rc::new(pick);

        let (text, color) = match current.and_then(|index| options.get(index)) {
            Some((_, label, _)) => (label.clone(), t.text),
            None => (self.placeholder.clone(), alpha(t.text_dim, 0.8)),
        };
        let mut select = div()
            .id(self.id.clone())
            .relative()
            .flex()
            .items_center()
            .gap(px(6.0))
            .min_w_0()
            .h(Density::of(self.compact).height)
            .px(px(8.0))
            .rounded(t.radius)
            .border_1()
            .border_color(alpha(t.surface, 0.0))
            .bg(t.surface)
            .text_size(Density::of(self.compact).text)
            .child(trigger.probe())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .text_color(color)
                    .child(text),
            )
            .child(Icon::Down.sized(px(12.0)).text_color(t.text_dim));
        if let Some(width) = self.width {
            select = select.w(width).flex_none();
        }
        if focused && !self.disabled {
            select = select.shadow(ring(t.accent));
        }
        if self.disabled {
            return select.opacity(DISABLED_OPACITY).into_any_element();
        }
        let toggled = state.clone();
        let keyed = state.clone();
        let key_pick = pick.clone();
        let keyed_enabled = enabled;
        select = select
            .track_focus(&focus)
            .on_click(move |event, window, cx| {
                // Enter and Space act as they go down; gpui's click as
                // they come up would act a second time.
                if event.is_keyboard() {
                    return;
                }
                window.focus(&focus, cx);
                toggled.update(cx, |state, cx| {
                    state.open = !state.open;
                    state.highlighted = current.unwrap_or(first);
                    state.scroll.scroll_to_item(state.highlighted);
                    cx.notify();
                });
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                let (open, highlighted) = {
                    let state = keyed.read(cx);
                    (state.open, state.highlighted)
                };
                match (key, open) {
                    ("up" | "down", false) => {
                        if let Some(next) = step(current, &keyed_enabled, key == "down")
                            && Some(next) != current
                        {
                            key_pick(next, window, cx);
                        }
                    }
                    ("up" | "down", true) => keyed.update(cx, |state, cx| {
                        state.highlighted =
                            step(Some(highlighted), &keyed_enabled, key == "down").unwrap_or(0);
                        state.scroll.scroll_to_item(state.highlighted);
                        cx.notify();
                    }),
                    ("enter" | "space", false) => keyed.update(cx, |state, cx| {
                        state.open = true;
                        state.highlighted = current.unwrap_or(first);
                        state.scroll.scroll_to_item(state.highlighted);
                        cx.notify();
                    }),
                    ("enter" | "space", true) => key_pick(highlighted, window, cx),
                    ("escape", true) => keyed.update(cx, |state, cx| {
                        state.open = false;
                        cx.notify();
                    }),
                    _ => return,
                }
                cx.stop_propagation();
            });
        if open && let Some(bounds) = trigger.get() {
            let closer = state;
            let list = panel()
                .min_w(bounds.size.width)
                .max_h(px(320.0))
                .id("options")
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .occlude()
                .on_mouse_down_out(move |event: &MouseDownEvent, _, cx| {
                    if bounds.contains(&event.position) {
                        return;
                    }
                    closer.update(cx, |state, cx| {
                        state.open = false;
                        cx.notify();
                    });
                })
                .children(options.iter().enumerate().map(|(index, (_, label, on))| {
                    let pick = pick.clone();
                    let mark = if Some(index) == current {
                        Icon::Check.sized(px(13.0)).text_color(t.accent)
                    } else {
                        Icon::Check.sized(px(13.0)).text_color(alpha(t.accent, 0.0))
                    };
                    let row = item(index, *on && index == highlighted, !on)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(mark)
                        .child(label.clone());
                    if *on {
                        row.on_click(move |_, window, cx| pick(index, window, cx))
                    } else {
                        row
                    }
                }));
            select = select.child(popup(bounds, list));
        }
        select.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn arrows_step_through_options_and_stop_at_the_ends() {
        let all = [true; 3];
        assert_eq!(step(None, &all, true), Some(0));
        assert_eq!(step(Some(0), &all, true), Some(1));
        assert_eq!(step(Some(2), &all, true), Some(2));
        assert_eq!(step(Some(0), &all, false), Some(0));
        assert_eq!(step(Some(2), &all, false), Some(1));
        assert_eq!(step(None, &[], true), None);
    }

    #[test]
    fn arrows_pass_over_disabled_options() {
        let some = [false, true, false, true, false];
        assert_eq!(step(None, &some, true), Some(1));
        assert_eq!(step(Some(1), &some, true), Some(3));
        assert_eq!(step(Some(3), &some, true), Some(3), "none past the last");
        assert_eq!(step(Some(3), &some, false), Some(1));
        assert_eq!(step(Some(1), &some, false), Some(1));
        assert_eq!(step(None, &[false, false], true), None);
    }
}
