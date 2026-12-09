//! Single-line text: the plain field, its commit rules and the search field.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext as _, BoxShadow, Context, Div, ElementId, Entity, FocusHandle,
    Focusable as _, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    Pixels, RenderOnce, Rgba, SharedString, StyleRefinement, Styled as _, Subscription, Window,
    div, point, px, relative,
};

use super::draft::{Commit, commit_text};
use super::in_overlay;
use crate::basics::{Icon, IconButton};
use crate::common::{DISABLED_FIELD_OPACITY, Density, Latest, ValueHandler, alpha, into_element};
use crate::theme::TOKENS;

into_element!(TextField, SearchField);

type TextHandler = ValueHandler<SharedString>;
type EscapeHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a [`TextField`] or [`SearchField`] holds: its text, caret and
/// focus, and the text it last committed. Clones share it.
#[derive(Clone)]
pub struct TextFieldState(Entity<Field>);

struct Field {
    input: Entity<InputState>,
    /// What Escape reverts to: the text last set or committed.
    committed: SharedString,
    /// Set by the element each render, so the latest closure answers.
    on_commit: Latest<TextHandler>,
    on_change: Latest<TextHandler>,
    _events: Subscription,
}

impl Field {
    fn heard(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                if let Some(handler) = self.on_change.get() {
                    let value = self.input.read(cx).value();
                    hand_over(handler, value, window, cx);
                }
            }
            InputEvent::PressEnter {
                secondary: false, ..
            } if self.on_commit.is_set() => {
                // The web field commits as its Enter blurs it.
                window.blur(cx);
                self.commit(window, cx);
            }
            InputEvent::Blur => self.commit(window, cx),
            _ => {}
        }
        cx.notify();
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handler) = self.on_commit.get() else {
            return;
        };
        let draft = self.input.read(cx).value();
        match commit_text(&draft, &self.committed) {
            Commit::Report(value) => {
                let value = SharedString::from(value);
                self.committed = value.clone();
                if value != draft {
                    self.set_text(value.clone(), window, cx);
                }
                hand_over(handler, value, window, cx);
            }
            Commit::Revert => {
                self.revert(window, cx);
            }
        }
    }

    /// Whether there was an edit to revert.
    fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let edited = self.input.read(cx).value() != self.committed;
        if edited {
            self.set_text(self.committed.clone(), window, cx);
        }
        edited
    }

    fn set_text(&self, value: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_value(value, window, cx));
    }
}

/// Calls `handler` once this field is no longer being updated, so it may
/// read or set the [`TextFieldState`] that called it.
fn hand_over(handler: TextHandler, value: SharedString, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| handler(&value, window, cx));
}

impl TextFieldState {
    pub fn new(placeholder: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> Self {
        let placeholder = placeholder.into();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        Self(cx.new(|cx| Field {
            _events: cx.subscribe_in(
                &input,
                window,
                |field: &mut Field, _, event: &InputEvent, window, cx| {
                    field.heard(event, window, cx);
                },
            ),
            input,
            committed: SharedString::default(),
            on_commit: Latest::new(),
            on_change: Latest::new(),
        }))
    }

    #[must_use]
    pub fn value(&self, cx: &App) -> SharedString {
        self.0.read(cx).input.read(cx).value()
    }

    /// Replaces the text, which also becomes what Escape reverts to.
    pub fn set_value(&self, value: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        let value = value.into();
        self.0.update(cx, |field, cx| {
            field.committed = value.clone();
            field.set_text(value, window, cx);
        });
    }

    /// Replaces what shows while it is empty.
    pub fn set_placeholder(
        &self,
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let placeholder = placeholder.into();
        let input = self.input(cx);
        input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
        });
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let input = self.0.read(cx).input.clone();
        input.update(cx, |state, cx| state.focus(window, cx));
    }

    /// The handle that focuses the field, as a dialog's first focus.
    #[must_use]
    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input(cx).read(cx).focus_handle(cx)
    }

    fn input(&self, cx: &App) -> Entity<InputState> {
        self.0.read(cx).input.clone()
    }

    fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.input(cx).read(cx).focus_handle(cx).is_focused(window)
    }
}

impl std::fmt::Debug for TextFieldState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("TextFieldState")
            .field(&self.0.entity_id())
            .finish()
    }
}

/// Re-renders the view showing a field when the field's text or focus
/// changes, so the field's frame follows them.
pub(super) fn watch<T: 'static>(field: &Entity<T>, window: &mut Window, cx: &mut App) {
    let key = ElementId::NamedInteger("catchlight-field".into(), field.entity_id().as_u64());
    window.use_keyed_state(key, cx, |_, cx| {
        let watched = field.clone();
        cx.observe(&watched, |_: &mut Subscription, _, cx| cx.notify())
    });
}

/// The frame the web draws around a text input: `height` tall, the surface, 6 px
/// corners and a transparent border that focus and errors colour.
pub(super) fn frame(focused: bool, invalid: bool, height: Pixels) -> Div {
    let t = &TOKENS;
    let mut frame = div()
        .flex()
        .items_center()
        .min_w_0()
        .h(height)
        .rounded(t.radius)
        .border_1()
        .border_color(alpha(t.surface, 0.0))
        .bg(t.surface);
    if invalid {
        frame = frame
            .border_color(t.danger)
            .shadow(ring(alpha(t.danger, 0.4)));
    } else if focused {
        // `:focus-visible` draws a 2 px accent outline at the border.
        frame = frame.shadow(ring(t.accent));
    }
    frame
}

/// A 2 px outline just outside an element's border, as CSS `outline`.
pub fn ring(color: Rgba) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: Hsla::from(color),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(2.0),
        inset: false,
    }]
}

/// The keyboard focus ring on an element with no background of its own:
/// a ring's shadow fills what it surrounds, so it goes over the surface.
pub fn surface_ring(style: StyleRefinement) -> StyleRefinement {
    style.bg(TOKENS.surface).shadow(ring(TOKENS.accent))
}

/// The text input inside a frame, with the frame's look left to it.
pub(super) fn bare_input(input: &Entity<InputState>, size: Pixels, disabled: bool) -> Input {
    Input::new(input)
        .appearance(false)
        .disabled(disabled)
        .small()
        .flex_1()
        .min_w_0()
        .h_full()
        .px(px(8.0))
        .py(px(0.0))
        .text_size(size)
        .line_height(relative(1.4))
        .text_color(TOKENS.text)
}

/// What a disabled field shows in place of the kit's input, which would
/// stay a tab stop: its text, masked as the kit masks it, or else its
/// placeholder, each in the colour the kit dims it to.
pub(super) fn still_text(
    value: SharedString,
    placeholder: &SharedString,
    masked: bool,
    color: Rgba,
) -> (SharedString, Hsla) {
    // The kit draws a disabled input's text at half its colour's alpha.
    let dim = |color: Rgba| Hsla::from(color).opacity(0.5);
    if value.is_empty() {
        (placeholder.clone(), dim(TOKENS.text_dim))
    } else if masked {
        ("•".repeat(value.chars().count()).into(), dim(color))
    } else {
        (value, dim(color))
    }
}

/// Leaves `input` when the pointer goes down outside it, as a web page
/// does, where gpui would keep the focus.
pub(super) fn blur_if_focused<M: 'static>(
    input: &Entity<InputState>,
) -> impl Fn(&M, &mut Window, &mut App) + 'static {
    let input = input.clone();
    move |_, window, cx| {
        if input.read(cx).focus_handle(cx).is_focused(window) {
            window.blur(cx);
        }
    }
}

/// A single-line text input showing a [`TextFieldState`]. Given a commit
/// handler, its text is a draft: Enter or leaving it commits a changed,
/// non-blank text, trimmed. Escape reverts an edit; it closes a dialog or
/// popover around the field too, and with no edit passes on.
#[must_use]
pub struct TextField {
    state: TextFieldState,
    disabled: bool,
    password: bool,
    invalid: Option<SharedString>,
    compact: bool,
    on_commit: Option<TextHandler>,
    on_change: Option<TextHandler>,
    on_escape: Option<EscapeHandler>,
}

impl TextField {
    pub fn new(state: &TextFieldState) -> Self {
        Self {
            state: state.clone(),
            disabled: false,
            password: false,
            invalid: None,
            compact: false,
            on_commit: None,
            on_change: None,
            on_escape: None,
        }
    }

    /// The dock rows' denser size: 24 px tall with 11 px text.
    pub const fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Hides what is typed.
    pub const fn password(mut self, password: bool) -> Self {
        self.password = password;
        self
    }

    /// Marks the text wrong and says why below it.
    pub fn invalid(mut self, message: Option<SharedString>) -> Self {
        self.invalid = message;
        self
    }

    pub fn on_commit(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_commit = Some(Rc::new(handler));
        self
    }

    /// Escape reverts any edit, leaves the field and calls `handler`, and
    /// goes no further: a dialog around the field stays open.
    pub fn on_escape(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_escape = Some(Rc::new(handler));
        self
    }

    /// Hears the draft after each edit, as a form validates while the
    /// person types.
    pub fn on_change(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for TextField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextField")
            .field("state", &self.state)
            .field("disabled", &self.disabled)
            .field("password", &self.password)
            .field("invalid", &self.invalid)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for TextField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let commits = self.on_commit.is_some();
        let field = self.state.0.read(cx);
        field.on_commit.set(self.on_commit);
        field.on_change.set(self.on_change);
        watch(&self.state.0, window, cx);
        let input = self.state.input(cx);
        if input.read(cx).presentation().is_masked() != self.password {
            let password = self.password;
            input.update(cx, |input, cx| input.set_masked(password, window, cx));
        }
        let focused = self.state.is_focused(window, cx);
        let field = self.state.0.clone();
        let on_escape = self.on_escape;
        let escaped_input = input.clone();
        let density = Density::of(self.compact);
        let mut frame = frame(
            focused && !self.disabled,
            self.invalid.is_some(),
            density.height,
        )
        .key_context(super::TEXT_ENTRY)
        .w_full()
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if let Some(on_escape) = &on_escape
                && event.keystroke.key == "escape"
            {
                if commits {
                    field.update(cx, |field, cx| field.revert(window, cx));
                }
                if escaped_input.read(cx).focus_handle(cx).is_focused(window) {
                    window.blur(cx);
                }
                cx.stop_propagation();
                on_escape(window, cx);
                return;
            }
            // Escape reverts an edit and stops there. In a dialog or
            // popover it also cancels that, as the web's, and with nothing
            // to revert it passes on, to clear a selection or a drag.
            if commits
                && event.keystroke.key == "escape"
                && field.update(cx, |field, cx| field.revert(window, cx))
                && !in_overlay(window)
            {
                cx.stop_propagation();
            }
        })
        .on_mouse_down_out(blur_if_focused(&input));
        frame = if self.disabled {
            let shown = input.read(cx);
            let (text, color) = still_text(
                shown.value(),
                shown.presentation().placeholder(),
                shown.presentation().is_masked(),
                TOKENS.text,
            );
            frame.child(
                // Clipped inside the padding, where the kit clips its text.
                div().flex_1().min_w_0().h_full().px(px(8.0)).child(
                    div()
                        .flex()
                        .items_center()
                        .size_full()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(density.text)
                        .line_height(relative(1.4))
                        .text_color(color)
                        .child(text),
                ),
            )
        } else {
            frame.child(bare_input(&input, density.text, false))
        };
        if self.disabled {
            frame = frame.opacity(DISABLED_FIELD_OPACITY);
        }
        match self.invalid {
            Some(message) => div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .w_full()
                .child(frame)
                .child(
                    div()
                        .text_size(t.font_size_small)
                        .line_height(relative(1.5))
                        .text_color(t.danger)
                        .child(message),
                )
                .into_any_element(),
            None => frame.into_any_element(),
        }
    }
}

/// A text input for filtering, with a search icon and a clear button,
/// showing a [`TextFieldState`]. Escape clears it; Escape when it is
/// already empty is left to the views around it.
#[must_use]
pub struct SearchField {
    id: ElementId,
    state: TextFieldState,
    label: SharedString,
    on_change: Option<TextHandler>,
}

impl SearchField {
    /// `label` names what it searches, as in "Clear search nodes".
    pub fn new(
        id: impl Into<ElementId>,
        state: &TextFieldState,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            label: label.into(),
            on_change: None,
        }
    }

    /// Hears the text after each edit, and the empty text a clear leaves.
    pub fn on_change(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for SearchField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchField")
            .field("id", &self.id)
            .field("state", &self.state)
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

/// Empties a search, telling its owner, and keeps the focus in it.
fn clear(state: &TextFieldState, window: &mut Window, cx: &mut App) {
    state.set_value("", window, cx);
    state.focus(window, cx);
    if let Some(handler) = state.0.read(cx).on_change.get() {
        handler(&SharedString::default(), window, cx);
    }
}

impl RenderOnce for SearchField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        self.state.0.read(cx).on_change.set(self.on_change);
        watch(&self.state.0, window, cx);
        let input = self.state.input(cx);
        let focused = self.state.is_focused(window, cx);
        let empty = self.state.value(cx).is_empty();
        let escaped = self.state.clone();
        let mut frame = div()
            .id(self.id.clone())
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            .h(t.control_height)
            .pl(px(8.0))
            .rounded(t.radius)
            .border_1()
            .border_color(if focused { t.accent } else { t.border })
            .bg(t.well)
            .key_context(super::TEXT_ENTRY)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && !escaped.value(cx).is_empty() {
                    clear(&escaped, window, cx);
                    cx.stop_propagation();
                }
            })
            .child(Icon::Search.sized(px(14.0)).text_color(t.text_dim))
            .child(bare_input(&input, px(12.0), false).px(px(0.0)));
        frame = if empty {
            frame.pr(px(8.0))
        } else {
            let cleared = self.state.clone();
            let label = format!("Clear {}", self.label.to_lowercase());
            frame.child(
                IconButton::new(
                    ElementId::NamedChild(Arc::new(self.id), "clear".into()),
                    Icon::Close,
                    label,
                )
                .compact(true)
                .on_click(move |_, window, cx| clear(&cleared, window, cx)),
            )
        };
        let element: AnyElement = frame.into_any_element();
        element
    }
}
