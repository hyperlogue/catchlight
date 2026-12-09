//! Choices: switches, checkboxes and toggle chips.

use std::rc::Rc;

use gpui_kit::component::button::{Button as KitButton, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, Size};
use gpui_kit::{
    App, ElementId, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::basics::Icon;
use crate::common::{DISABLED_OPACITY, ValueHandler, alpha, into_element, tab_stop};
use crate::layout::row;
use crate::theme::TOKENS;

into_element!(Toggle, Checkbox, ToggleChip);

type ToggleHandler = ValueHandler<bool>;

/// A labelled on/off switch, the web's `data-catchlight-toggle`. Its owner
/// keeps the value: the handler hears the value asked for.
#[must_use]
pub struct Toggle {
    id: ElementId,
    label: SharedString,
    on: bool,
    disabled: bool,
    on_change: Option<ToggleHandler>,
}

impl Toggle {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            on: false,
            disabled: false,
            on_change: None,
        }
    }

    pub const fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for Toggle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Toggle")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("on", &self.on)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for Toggle {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        // The extra-small switch is the one whose label is the web toggle's
        // 12px.
        let mut switch = Switch::new(self.id)
            .label(self.label)
            .checked(self.on)
            .disabled(self.disabled)
            .with_size(Size::XSmall)
            .text_color(TOKENS.text_secondary);
        if let Some(handler) = self.on_change {
            switch = switch.on_change(move |on, window, cx| handler(on, window, cx));
        }
        switch
    }
}

/// A checkbox, with a label beside it if given one, as the web's
/// `data-catchlight-toggle` label. Its owner keeps the value: the handler
/// hears the value asked for.
#[must_use]
pub struct Checkbox {
    id: ElementId,
    label: Option<SharedString>,
    checked: bool,
    disabled: bool,
    on_change: Option<ToggleHandler>,
}

impl Checkbox {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            label: None,
            checked: false,
            disabled: false,
            on_change: None,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub const fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for Checkbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Checkbox")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("checked", &self.checked)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for Checkbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let focus = tab_stop(&self.id, !self.disabled, window, cx);
        let asked = !self.checked;
        let mut mark = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(14.0))
            .rounded(px(3.0))
            .border_1();
        mark = if self.checked && self.disabled {
            // Ticked and held so: it must still read as ticked, so the mark
            // keeps its tick at full strength on a quieter fill.
            mark.bg(alpha(t.accent, 0.45))
                .border_color(alpha(t.accent, 0.7))
                .child(Icon::Check.sized(px(12.0)).text_color(t.text))
        } else if self.checked {
            mark.bg(t.accent)
                .border_color(t.accent)
                .child(Icon::Check.sized(px(12.0)).text_color(t.on_accent))
        } else {
            mark.bg(t.surface).border_color(t.text_dim)
        };
        let mut checkbox = row()
            .id(self.id)
            .gap(px(8.0))
            .track_focus(&focus)
            .rounded(px(3.0))
            .focus_visible(super::surface_ring)
            .child(mark);
        if let Some(label) = self.label {
            checkbox = checkbox.child(
                div()
                    .text_size(px(12.0))
                    .text_color(t.text_secondary)
                    .child(label),
            );
        }
        if self.disabled && !self.checked {
            return checkbox.opacity(DISABLED_OPACITY);
        }
        if self.disabled {
            return checkbox;
        }
        if let Some(handler) = self.on_change {
            let keyed = handler.clone();
            checkbox = checkbox
                .cursor_pointer()
                .on_click(move |event, window, cx| {
                    // Space acts as it goes down; gpui's click as it comes
                    // up would act a second time, and Enter doesn't tick a
                    // checkbox.
                    if !event.is_keyboard() {
                        handler(&asked, window, cx);
                    }
                })
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "space" {
                        keyed(&asked, window, cx);
                        cx.stop_propagation();
                    }
                });
        }
        checkbox
    }
}

/// A pressed or unpressed pill that switches a view's option, as the web's
/// motion toggle. Its owner keeps the value: the handler hears the value
/// asked for.
#[must_use]
pub struct ToggleChip {
    id: ElementId,
    label: SharedString,
    icon: Option<Icon>,
    pressed: bool,
    disabled: bool,
    on_change: Option<ToggleHandler>,
}

impl ToggleChip {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            pressed: false,
            disabled: false,
            on_change: None,
        }
    }

    pub const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub const fn pressed(mut self, pressed: bool) -> Self {
        self.pressed = pressed;
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for ToggleChip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToggleChip")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("icon", &self.icon)
            .field("pressed", &self.pressed)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for ToggleChip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let (bg, fg) = if self.pressed {
            (t.accent_soft, t.accent)
        } else {
            (alpha(t.surface, 0.0), t.text_secondary)
        };
        let mut chip = KitButton::new(self.id)
            .accessibility_label(self.label.clone())
            .custom(
                ButtonCustomVariant::new(cx)
                    .foreground(t.text.into())
                    .hover(t.surface_raised.into())
                    .active(t.surface_active.into()),
            )
            .selected(self.pressed)
            .disabled(self.disabled)
            .h(px(24.0))
            .px(px(8.0))
            .gap(px(5.0))
            .rounded(t.radius)
            .text_size(t.font_size_small)
            .bg(bg)
            .text_color(fg);
        if let Some(icon) = self.icon {
            chip = chip.child(icon.sized(px(13.0)).text_color(fg));
        }
        chip = chip.child(div().text_size(t.font_size_small).child(self.label));
        if self.disabled {
            chip = chip.opacity(DISABLED_OPACITY);
        }
        if let Some(handler) = self.on_change {
            let asked = !self.pressed;
            chip = chip.on_click(move |_, window, cx| handler(&asked, window, cx));
        }
        chip
    }
}
