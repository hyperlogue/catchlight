//! Inputs: text, numbers, choices and switches.

use std::rc::Rc;

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _, Size};
use gpui_kit::{
    App, AppContext as _, ElementId, Entity, IntoElement, RenderOnce, SharedString, Styled, Window,
    px,
};

use crate::common::{DISABLED_FIELD_OPACITY, ValueHandler, into_element};
use crate::theme::TOKENS;

into_element!(Toggle, TextField);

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

/// What a [`TextField`] holds: its text, caret and focus. Clones share it.
#[derive(Clone)]
pub struct TextFieldState(Entity<InputState>);

impl TextFieldState {
    pub fn new(placeholder: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> Self {
        let placeholder = placeholder.into();
        Self(cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)))
    }

    #[must_use]
    pub fn value(&self, cx: &App) -> SharedString {
        self.0.read(cx).value()
    }

    pub fn set_value(&self, value: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        let value = value.into();
        self.0
            .update(cx, |state, cx| state.set_value(value, window, cx));
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.0.update(cx, |state, cx| state.focus(window, cx));
    }
}

impl std::fmt::Debug for TextFieldState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("TextFieldState")
            .field(&self.0.entity_id())
            .finish()
    }
}

/// A single-line text input showing a [`TextFieldState`].
#[must_use]
#[derive(Debug)]
pub struct TextField {
    state: TextFieldState,
    disabled: bool,
}

impl TextField {
    pub fn new(state: &TextFieldState) -> Self {
        Self {
            state: state.clone(),
            disabled: false,
        }
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for TextField {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        // `Input::h` sets a multi-line input's height; this is the box's.
        let input = Styled::h(Input::new(&self.state.0), t.control_height)
            .disabled(self.disabled)
            .px(px(8.0))
            .py(px(3.0))
            .text_size(t.font_size)
            .bg(t.surface)
            .text_color(t.text)
            .rounded(t.radius);
        if self.disabled {
            input.opacity(DISABLED_FIELD_OPACITY)
        } else {
            input
        }
    }
}
