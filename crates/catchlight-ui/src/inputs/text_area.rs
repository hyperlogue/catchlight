//! Multi-line text.

use std::rc::Rc;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, SharedString, Styled as _, Subscription, Window, div, px,
    relative,
};

use super::field::{ring, watch};
use crate::common::{DISABLED_FIELD_OPACITY, ValueHandler, alpha, into_element};
use crate::theme::TOKENS;

into_element!(TextArea);

/// What a [`TextArea`] holds: its text, caret and focus. Clones share it.
#[derive(Clone)]
pub struct TextAreaState(Entity<Area>);

struct Area {
    input: Entity<TextareaState>,
    on_submit: Option<ValueHandler<SharedString>>,
    _events: Subscription,
}

impl TextAreaState {
    /// An empty text area three lines tall that grows to eight with its text.
    pub fn new(placeholder: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> Self {
        let placeholder = placeholder.into();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .placeholder(placeholder)
        });
        Self(cx.new(|cx| Area {
            _events: cx.subscribe_in(&input, window, Area::heard),
            input,
            on_submit: None,
        }))
    }

    #[must_use]
    pub fn value(&self, cx: &App) -> SharedString {
        self.0.read(cx).input.read(cx).value()
    }

    pub fn set_value(&self, value: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        let value = value.into();
        let input = self.0.read(cx).input.clone();
        input.update(cx, |input, cx| input.set_value(value, window, cx));
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let input = self.0.read(cx).input.clone();
        input.update(cx, |input, cx| input.focus(window, cx));
    }
}

impl Area {
    fn heard(
        &mut self,
        _: &Entity<TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let InputEvent::PressEnter {
            secondary: true, ..
        } = event
            && let Some(handler) = self.on_submit.clone()
        {
            let value = self.input.read(cx).value();
            handler(&value, window, cx);
        }
        cx.notify();
    }
}

impl std::fmt::Debug for TextAreaState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("TextAreaState")
            .field(&self.0.entity_id())
            .finish()
    }
}

/// A multi-line text input showing a [`TextAreaState`]. Enter adds a line;
/// Cmd+Enter on macOS, Ctrl+Enter elsewhere, submits.
#[must_use]
pub struct TextArea {
    state: TextAreaState,
    disabled: bool,
    on_submit: Option<ValueHandler<SharedString>>,
}

impl TextArea {
    pub fn new(state: &TextAreaState) -> Self {
        Self {
            state: state.clone(),
            disabled: false,
            on_submit: None,
        }
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Hears the text when Cmd or Ctrl+Enter submits it.
    pub fn on_submit(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_submit = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for TextArea {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextArea")
            .field("state", &self.state)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for TextArea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        self.state
            .0
            .update(cx, |area, _| area.on_submit = self.on_submit);
        watch(&self.state.0, window, cx);
        let input = self.state.0.read(cx).input.clone();
        let focused = input.read(cx).focus_handle(cx).is_focused(window) && !self.disabled;
        let mut frame = div()
            .key_context(super::TEXT_ENTRY)
            .w_full()
            .min_w_0()
            .py(px(3.0))
            .rounded(t.radius)
            .border_1()
            .border_color(alpha(t.surface, 0.0))
            .bg(t.surface)
            .child(
                Textarea::new(&input)
                    .appearance(false)
                    .disabled(self.disabled)
                    .small()
                    .w_full()
                    .px(px(8.0))
                    .text_size(t.font_size)
                    .line_height(relative(1.5))
                    .text_color(t.text),
            );
        if focused {
            frame = frame.shadow(ring(t.accent));
        }
        if self.disabled {
            frame = frame.opacity(DISABLED_FIELD_OPACITY);
        }
        frame
    }
}
