//! Number fields: a typed draft committed on Enter or leaving it.

use std::rc::Rc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext as _, Context, CursorStyle, Div, ElementId, Empty, Entity, FocusHandle,
    Focusable as _, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, relative,
};

use super::draft::{Commit, NumberRules, commit_number, format_number, parse_number, stepped};
use super::field::{bare_input, blur_if_focused, ring};
use super::in_overlay;
use crate::common::{DISABLED_FIELD_OPACITY, Density, Latest, ValueHandler, alpha, into_element};
use crate::layout::row;
use crate::overlays::Measured;
use crate::theme::TOKENS;

into_element!(NumberField);

/// A number input whose owner keeps the value. What is typed is a draft:
/// Enter or leaving the field commits it if it is a valid number that
/// differs from the value; Escape reverts it. An invalid draft shows while
/// it is being typed. Up and Down step the draft, ten steps with Shift,
/// and dragging the prefix or unit sideways steps it as the pointer moves,
/// committing on release.
#[must_use]
pub struct NumberField {
    id: ElementId,
    label: SharedString,
    value: f64,
    prefix: Option<SharedString>,
    unit: Option<SharedString>,
    rules: NumberRules,
    step: f64,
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
            step: 1.0,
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

    /// How far a key or a drag moves the value, 1 until set, as the web's
    /// `step`; the value lands on its multiples from the minimum. A step
    /// that is not positive is ignored.
    pub fn step(mut self, step: f64) -> Self {
        if step > 0.0 && step.is_finite() {
            self.step = step;
        }
        self
    }

    /// The dock rows' denser size, 24 px tall; the text stays at the web's
    /// 12 px.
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
            .field("step", &self.step)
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

/// A number field's draft, kept while the field is shown. Its text input
/// exists only while the field is hovered, holds the focus, is being edited
/// or scrubbed: an idle field draws its value as plain text, which costs a
/// fraction of an input.
struct Draft {
    input: Option<Input>,
    /// Holds the field's place in the Tab order while it has no input, and
    /// hands the focus to the input it makes.
    focus: FocusHandle,
    hovered: bool,
    /// Where the plain value was last drawn, to place the caret from a
    /// press on it.
    plain: Measured,
    value: f64,
    rules: NumberRules,
    step: f64,
    /// Whether the text is the user's rather than the owner's value.
    editing: bool,
    /// Where a drag of the prefix or unit began, and the value then.
    scrub: Option<(Pixels, f64)>,
    on_commit: Latest<ValueHandler<f64>>,
    _focused: Subscription,
}

/// A draft's text input and what it hears from it.
struct Input {
    state: Entity<InputState>,
    _events: Subscription,
}

impl Draft {
    fn new(value: f64, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        // Tab reached the plain value: make the input and move into it.
        let _focused = cx.on_focus(&focus, window, |draft, window, cx| {
            let input = draft.input(window, cx);
            input.update(cx, |input, cx| input.focus(window, cx));
        });
        Self {
            input: None,
            focus,
            hovered: false,
            plain: Measured::default(),
            value,
            rules: NumberRules::default(),
            step: 1.0,
            editing: false,
            scrub: None,
            on_commit: Latest::new(),
            _focused,
        }
    }

    /// The text input, made now if there is none.
    fn input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(input) = &self.input {
            return input.state.clone();
        }
        let text = format_number(self.value);
        let state = cx.new(|cx| InputState::new(window, cx).default_value(text));
        let events = cx.subscribe_in(&state, window, |draft, _, event, window, cx| {
            draft.heard(event, window, cx);
        });
        self.input = Some(Input {
            state: state.clone(),
            _events: events,
        });
        cx.notify();
        state
    }

    /// The draft's text: the input's, or the value's while there is none.
    fn text(&self, cx: &App) -> SharedString {
        match &self.input {
            Some(input) => input.state.read(cx).value(),
            None => format_number(self.value).into(),
        }
    }

    fn input_focused(&self, window: &Window, cx: &App) -> bool {
        self.input
            .as_ref()
            .is_some_and(|input| input.state.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Lets the input go once nothing needs it.
    fn settle(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.input.is_some()
            && !self.hovered
            && !self.editing
            && self.scrub.is_none()
            && !self.input_focused(window, cx)
        {
            self.input = None;
            cx.notify();
        }
    }

    /// A press on the plain value: makes the input and puts the caret
    /// where the press was, as a press on the input would, whether or not
    /// a hover made the input first, as with a pen or a touch.
    fn press(&mut self, x: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let text = format_number(self.value);
        let at = self.plain.get().map_or(text.len(), |bounds| {
            let style = window.text_style();
            let size = px(12.0);
            let run = style.to_run(text.len());
            let line = window
                .text_system()
                .shape_line(text.clone().into(), size, &[run], None);
            // The value is right-aligned inside 8 px of padding.
            let start = bounds.right() - px(8.0) - line.width;
            line.closest_index_for_x(x - start)
        });
        let input = self.input(window, cx);
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.set_selected_range(at..at, cx);
        });
    }

    fn hover(&mut self, hovered: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.hovered = hovered;
        if hovered {
            self.input(window, cx);
        } else {
            self.settle(window, cx);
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
            InputEvent::Blur => {
                self.commit(window, cx);
                self.settle(window, cx);
            }
        }
        cx.notify();
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editing {
            return;
        }
        self.editing = false;
        let draft = self.text(cx);
        match commit_number(&draft, self.value, self.rules) {
            Commit::Report(next) => {
                if let Some(handler) = self.on_commit.get() {
                    handler(&next, window, cx);
                }
            }
            Commit::Revert => self.show_value(window, cx),
        }
    }

    /// Whether there was an edit to revert.
    fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let edited = self.text(cx) != format_number(self.value);
        self.editing = false;
        self.show_value(window, cx);
        cx.notify();
        edited
    }

    fn show_value(&self, window: &mut Window, cx: &mut App) {
        let Some(input) = &self.input else {
            return;
        };
        let text = format_number(self.value);
        if input.state.read(cx).value() != text {
            input
                .state
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
    }

    /// What the draft spells, or the value when it spells no number.
    fn current(&self, cx: &App) -> f64 {
        let any = NumberRules::default();
        parse_number(&self.text(cx), any).unwrap_or(self.value)
    }

    /// Shows `next` as the user's draft.
    fn show_draft(&mut self, next: f64, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = true;
        let text = format_number(next);
        let input = self.input(window, cx);
        input.update(cx, |input, cx| input.set_value(text, window, cx));
        cx.notify();
    }

    fn step_by(&mut self, steps: f64, window: &mut Window, cx: &mut Context<Self>) {
        let next = stepped(self.current(cx), steps, self.step, self.rules);
        self.show_draft(next, window, cx);
    }

    fn scrub_to(&mut self, x: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let Some((from, start)) = self.scrub else {
            return;
        };
        let steps = ((x - from) / SCRUB_STEP).round();
        let next = stepped(start, f64::from(steps), self.step, self.rules);
        if self.current(cx) != next {
            self.show_draft(next, window, cx);
        }
    }

    fn end_scrub(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scrub.take().is_some() {
            self.commit(window, cx);
            self.settle(window, cx);
        }
    }

    fn invalid(&self, cx: &App) -> bool {
        self.editing && parse_number(&self.text(cx), self.rules).is_none()
    }
}

/// How far the pointer moves for one step while a prefix or unit is
/// dragged.
const SCRUB_STEP: Pixels = px(4.0);

/// What a drag of a number field's prefix or unit carries: which field,
/// since every field hears every drag of this type.
struct Scrubbed(ElementId);

/// Makes `label` a handle that steps `draft` as it is dragged sideways.
fn scrub_handle(label: Div, id: ElementId, draft: &Entity<Draft>) -> impl IntoElement {
    let (pressed, moved, up, up_out) = (draft.clone(), draft.clone(), draft.clone(), draft.clone());
    let dragged = id.clone();
    label
        .id(id.clone())
        .cursor(CursorStyle::ResizeLeftRight)
        .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, cx| {
            pressed.update(cx, |draft, cx| {
                let start = draft.current(cx);
                draft.scrub = Some((event.position.x, start));
            });
        })
        .on_drag(Scrubbed(id), |_, _, _, cx| cx.new(|_| Empty))
        .on_drag_move::<Scrubbed>(move |event, window, cx| {
            if event.drag(cx).0 != dragged {
                return;
            }
            let x = event.event.position.x;
            moved.update(cx, |draft, cx| draft.scrub_to(x, window, cx));
        })
        .on_mouse_up(MouseButton::Left, move |_, window, cx| {
            up.update(cx, |draft, cx| draft.end_scrub(window, cx));
        })
        .on_mouse_up_out(MouseButton::Left, move |_, window, cx| {
            up_out.update(cx, |draft, cx| draft.end_scrub(window, cx));
        })
}

impl RenderOnce for NumberField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let value = self.value;
        let draft = window.use_keyed_state(self.id.clone(), cx, |window, cx| {
            Draft::new(value, window, cx)
        });
        // Written only when they change: a write while drawing builds again
        // whatever read the draft.
        let kept = draft.read(cx);
        kept.on_commit.set(self.on_commit);
        if (kept.value, kept.rules, kept.step) != (self.value, self.rules, self.step) {
            draft.update(cx, |draft, _| {
                draft.value = self.value;
                draft.rules = self.rules;
                draft.step = self.step;
            });
        }
        let kept = draft.read(cx);
        if !kept.editing && kept.text(cx).as_ref() != format_number(self.value) {
            draft.update(cx, |draft, cx| draft.show_value(window, cx));
        }
        let state = draft.read(cx);
        let input = state.input.as_ref().map(|input| input.state.clone());
        let focused = state.input_focused(window, cx) && !self.disabled;
        let invalid = state.invalid(cx);
        let (place, shown, plain) = (state.focus.clone(), state.text(cx), state.plain.clone());
        let keyed = draft.clone();
        let side = |text: SharedString| {
            div()
                .flex_none()
                .text_size(t.font_size_small)
                .text_color(t.text_dim)
                .child(text)
        };
        let mut frame = div()
            .id(self.id.clone())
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
                let shift = event.keystroke.modifiers.shift;
                let steps = if shift { 10.0 } else { 1.0 };
                match event.keystroke.key.as_str() {
                    // As a text field's: in a dialog or popover, or with
                    // nothing to revert, Escape passes on.
                    "escape" => {
                        if !keyed.update(cx, |draft, cx| draft.revert(window, cx))
                            || in_overlay(window)
                        {
                            return;
                        }
                    }
                    "up" => keyed.update(cx, |draft, cx| draft.step_by(steps, window, cx)),
                    "down" => keyed.update(cx, |draft, cx| draft.step_by(-steps, window, cx)),
                    _ => return,
                }
                cx.stop_propagation();
            });
        frame = match &input {
            Some(input) => frame.on_mouse_down_out(blur_if_focused(input)),
            // The plain value keeps the field's place in the Tab order.
            None if !self.disabled => frame.track_focus(&place),
            None => frame,
        };
        if !self.disabled {
            let hovered = draft.clone();
            frame = frame.on_hover(move |hovering, window, cx| {
                hovered.update(cx, |draft, cx| draft.hover(*hovering, window, cx));
            });
        }
        if invalid {
            frame = frame
                .border_color(t.danger)
                .shadow(ring(alpha(t.danger, 0.4)));
        } else if focused {
            frame = frame
                .border_color(t.accent_hover)
                .shadow(ring(alpha(t.accent, 0.35)));
        }
        let handle = |label: Div, part: &str| {
            let id = ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), part.into());
            if self.disabled {
                label.into_any_element()
            } else {
                scrub_handle(label, id, &draft).into_any_element()
            }
        };
        if let Some(prefix) = self.prefix {
            let label = side(SharedString::from(prefix.to_uppercase())).ml(px(8.0));
            frame = frame.child(handle(label, "prefix"));
        }
        let text = if invalid { t.danger } else { t.text };
        frame = match &input {
            Some(input) => {
                let mut slot = div()
                    .id("typed")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(plain.probe())
                    .child(
                        bare_input(input, px(12.0), self.disabled)
                            .aria_label(self.label)
                            .size_full()
                            .text_right()
                            .text_color(text),
                    );
                if !self.disabled {
                    // The input takes no press in its own padding: one
                    // there places the caret as on the plain value.
                    let (pressed, typed) = (draft.clone(), input.clone());
                    slot = slot.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                        if typed.read(cx).focus_handle(cx).is_focused(window) {
                            return;
                        }
                        window.prevent_default();
                        let x = event.position.x;
                        pressed.update(cx, |draft, cx| draft.press(x, window, cx));
                    });
                }
                frame.child(slot)
            }
            None => {
                let mut plain = div()
                    .id("plain")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .px(px(8.0))
                    .text_right()
                    .text_size(px(12.0))
                    .line_height(relative(1.4))
                    // A disabled input's text is the kit's muted colour.
                    .text_color(if self.disabled { t.text_dim } else { text })
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(plain.probe())
                    .child(shown);
                if !self.disabled {
                    let pressed = draft.clone();
                    plain = plain.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                        // The input takes the focus, not the frame.
                        window.prevent_default();
                        let x = event.position.x;
                        pressed.update(cx, |draft, cx| draft.press(x, window, cx));
                    });
                }
                frame.child(plain)
            }
        };
        if let Some(unit) = self.unit {
            frame = frame.child(handle(side(unit).ml(px(4.0)).mr(px(8.0)), "unit"));
        }
        if self.disabled {
            frame = frame.opacity(DISABLED_FIELD_OPACITY);
        }
        frame
    }
}
