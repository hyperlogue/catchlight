//! Number fields: a typed draft committed on Enter or leaving it.

use std::rc::Rc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext as _, Context, Div, ElementId, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, RenderOnce, SharedString, Styled as _,
    Subscription, Window, div, px,
};

use super::draft::{Commit, NumberRules, commit_number, format_number, parse_number};
use super::field::{bare_input, blur_if_focused, ring};
use crate::common::{DISABLED_FIELD_OPACITY, Density, ValueHandler, alpha, into_element};
use crate::layout::row;
use crate::theme::TOKENS;

into_element!(NumberField);

/// A number input whose owner keeps the value. What is typed is a draft:
/// Enter or leaving the field commits it if it is a valid number that
/// differs from the value; Escape reverts it. An invalid draft shows while
/// it is being typed.
#[must_use]
pub struct NumberField {
    id: ElementId,
    label: SharedString,
    value: f64,
    prefix: Option<SharedString>,
    unit: Option<SharedString>,
    rules: NumberRules,
    disabled: bool,
    compact: bool,
    on_commit: Option<ValueHandler<f64>>,
}

impl NumberField {
    /// `label` is its accessible name, as "Deform X".
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, value: f64) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            value,
            prefix: None,
            unit: None,
            rules: NumberRules::default(),
            disabled: false,
            compact: false,
            on_commit: None,
        }
    }

    /// An axis or channel name before the value, as X, Y, Z or R, G, B.
    pub fn prefix(mut self, prefix: impl Into<SharedString>) -> Self {
        self.prefix = Some(prefix.into());
        self
    }

    /// A unit after the value, as °, ×, px, % or s.
    pub fn unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.unit = Some(unit.into());
        self
    }

    pub const fn min(mut self, min: f64) -> Self {
        self.rules.min = Some(min);
        self
    }

    pub const fn max(mut self, max: f64) -> Self {
        self.rules.max = Some(max);
        self
    }

    /// Accepts whole numbers only.
    pub const fn integer(mut self, integer: bool) -> Self {
        self.rules.integer = integer;
        self
    }

    /// The dock rows' denser size: 24 px tall ; the web's number text is 12 px
    /// at either size.
    pub const fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_commit(mut self, handler: impl Fn(&f64, &mut Window, &mut App) + 'static) -> Self {
        self.on_commit = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for NumberField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NumberField")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("value", &self.value)
            .field("prefix", &self.prefix)
            .field("unit", &self.unit)
            .field("rules", &self.rules)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

/// A row of number fields sharing its width, as the web inspector's x, y, z
/// and r, g, b groups.
#[must_use]
pub fn number_group(fields: impl IntoIterator<Item = NumberField>) -> Div {
    row().min_w_0().gap(px(6.0)).children(
        fields
            .into_iter()
            .map(|field| div().flex_1().min_w_0().child(field)),
    )
}

/// A number field's draft, kept while the field is shown.
struct Draft {
    input: Entity<InputState>,
    value: f64,
    rules: NumberRules,
    /// Whether the text is the user's rather than the owner's value.
    editing: bool,
    on_commit: Option<ValueHandler<f64>>,
    _events: Subscription,
}

impl Draft {
    fn new(value: f64, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(format_number(value)));
        Self {
            _events: cx.subscribe_in(&input, window, |draft, _, event, window, cx| {
                draft.heard(event, window, cx);
            }),
            input,
            value,
            rules: NumberRules::default(),
            editing: false,
            on_commit: None,
        }
    }

    fn heard(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Focus | InputEvent::Change => self.editing = true,
            InputEvent::PressEnter { .. } => {
                // The web field commits as its Enter blurs it.
                window.blur(cx);
                self.commit(window, cx);
            }
            InputEvent::Blur => self.commit(window, cx),
        }
        cx.notify();
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editing {
            return;
        }
        self.editing = false;
        let draft = self.input.read(cx).value();
        match commit_number(&draft, self.value, self.rules) {
            Commit::Report(next) => {
                if let Some(handler) = self.on_commit.clone() {
                    handler(&next, window, cx);
                }
            }
            Commit::Revert => self.show_value(window, cx),
        }
    }

    fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = false;
        self.show_value(window, cx);
        cx.notify();
    }

    fn show_value(&self, window: &mut Window, cx: &mut App) {
        let text = format_number(self.value);
        if self.input.read(cx).value() != text {
            self.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
    }

    fn invalid(&self, cx: &App) -> bool {
        self.editing && parse_number(&self.input.read(cx).value(), self.rules).is_none()
    }
}

impl RenderOnce for NumberField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let value = self.value;
        let draft = window.use_keyed_state(self.id.clone(), cx, |window, cx| {
            Draft::new(value, window, cx)
        });
        draft.update(cx, |draft, _| {
            draft.value = self.value;
            draft.rules = self.rules;
            draft.on_commit = self.on_commit;
        });
        if !draft.read(cx).editing {
            draft.update(cx, |draft, cx| draft.show_value(window, cx));
        }
        let state = draft.read(cx);
        let input = state.input.clone();
        let focused = input.read(cx).focus_handle(cx).is_focused(window) && !self.disabled;
        let invalid = state.invalid(cx);
        let escaped = draft.clone();
        let side = |text: SharedString| {
            div()
                .flex_none()
                .text_size(t.font_size_small)
                .text_color(t.text_dim)
                .child(text)
        };
        let mut frame = div()
            .id(self.id)
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .h(Density::of(self.compact).height)
            .rounded(t.radius)
            .border_1()
            .border_color(alpha(t.surface, 0.0))
            .bg(t.surface)
            .hover(|style| style.bg(t.surface_raised))
            .key_context(super::TEXT_ENTRY)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    escaped.update(cx, |draft, cx| draft.revert(window, cx));
                    cx.stop_propagation();
                }
            })
            .on_mouse_down_out(blur_if_focused(&input));
        if invalid {
            frame = frame
                .border_color(t.danger)
                .shadow(ring(alpha(t.danger, 0.4)));
        } else if focused {
            frame = frame
                .border_color(t.accent_hover)
                .shadow(ring(alpha(t.accent, 0.35)));
        }
        if let Some(prefix) = self.prefix {
            frame = frame.child(side(SharedString::from(prefix.to_uppercase())).ml(px(8.0)));
        }
        let text = if invalid { t.danger } else { t.text };
        frame = frame.child(
            bare_input(&input, px(12.0), self.disabled)
                .aria_label(self.label)
                .text_right()
                .text_color(text),
        );
        if let Some(unit) = self.unit {
            frame = frame.child(side(unit).ml(px(4.0)).mr(px(8.0)));
        }
        if self.disabled {
            frame = frame.opacity(DISABLED_FIELD_OPACITY);
        }
        frame
    }
}
