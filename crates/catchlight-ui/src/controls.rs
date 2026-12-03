//! The controls the native apps are built from, styled after the web
//! editor's. Each wraps a gpui-component control; none exposes it.

use std::rc::Rc;

use gpui_kit::component::button::Button as KitButton;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, Size};
use gpui_kit::{
    App, AppContext as _, ClickEvent, Div, ElementId, Entity, FontWeight, IntoElement,
    ParentElement as _, RenderOnce, SharedString, Styled, ViewElement, Window, div, px, relative,
};

use crate::theme::TOKENS;

/// What a disabled control's opacity drops to, as the web's
/// `button:disabled`.
const DISABLED_OPACITY: f32 = 0.35;
/// What a disabled field's opacity drops to, as the web's
/// `fieldset:disabled`.
const DISABLED_FIELD_OPACITY: f32 = 0.6;

/// What `#[derive(IntoElement)]` writes, which cannot name gpui here.
macro_rules! into_element {
    ($($control:ty),+) => {$(
        impl IntoElement for $control {
            type Element = ViewElement<Self>;

            #[track_caller]
            fn into_element(self) -> Self::Element {
                ViewElement::new(self)
            }
        }
    )+};
}

into_element!(Button, Toggle, TextField, Label);

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type ToggleHandler = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

/// A flex row with its children centred across it.
#[must_use]
pub fn row() -> Div {
    div().flex().flex_row().items_center()
}

/// A flex column.
#[must_use]
pub fn column() -> Div {
    div().flex().flex_col()
}

/// A push button with a text label. A selected button shows the web's
/// `aria-pressed` look.
#[must_use]
pub struct Button {
    id: ElementId,
    label: SharedString,
    selected: bool,
    disabled: bool,
    on_click: Option<ClickHandler>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            selected: false,
            disabled: false,
            on_click: None,
        }
    }

    pub const fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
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

impl std::fmt::Debug for Button {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Button")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("selected", &self.selected)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        // Rest, hover and press colours come from the theme; the instance
        // style set here outranks gpui-component's selected and disabled
        // looks, which differ from the web's.
        let mut button = KitButton::new(self.id)
            .accessibility_label(self.label.clone())
            .child(
                div()
                    .min_w_0()
                    .text_ellipsis()
                    .text_size(t.font_size)
                    .line_height(relative(1.4))
                    .child(self.label),
            )
            .selected(self.selected)
            .disabled(self.disabled)
            .h(t.control_height)
            .px(px(10.0))
            .rounded(t.radius);
        if self.selected {
            button = button.bg(t.accent_soft).text_color(t.selection_text);
        } else if self.disabled {
            button = button.bg(t.surface).text_color(t.text);
        }
        if self.disabled {
            button = button.opacity(DISABLED_OPACITY);
        }
        if let Some(handler) = self.on_click {
            button = button.on_click(move |event, window, cx| handler(event, window, cx));
        }
        button
    }
}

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

/// Text in one of the roles the web editor gives it.
#[must_use]
#[derive(Debug)]
pub struct Label {
    text: SharedString,
    role: Role,
}

#[derive(Debug, Clone, Copy)]
enum Role {
    Body,
    Heading,
    Hint,
    Error,
}

impl Label {
    /// Body text, as the web's `.catchlight` root text.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            role: Role::Body,
        }
    }

    /// A section heading, as the web inspector's section `h3`.
    pub fn heading(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            role: Role::Heading,
        }
    }

    /// Guidance and quiet status, as the web's `data-catchlight-hint`.
    pub fn hint(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            role: Role::Hint,
        }
    }

    /// Something that went wrong, as the web's `data-catchlight-import-error`.
    pub fn error(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            role: Role::Error,
        }
    }
}

impl RenderOnce for Label {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        match self.role {
            Role::Body => div()
                .text_size(t.font_size)
                .line_height(relative(1.5))
                .text_color(t.text)
                .child(self.text),
            // gpui has no letter-spacing for the web's 0.04em.
            Role::Heading => div()
                .text_size(t.font_size_small)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_dim)
                .child(SharedString::from(self.text.to_uppercase())),
            Role::Error => div()
                .text_size(t.font_size)
                .line_height(relative(1.5))
                .text_color(t.danger)
                .child(self.text),
            Role::Hint => div()
                .text_size(px(12.0))
                .line_height(relative(1.55))
                .text_color(t.text_dim)
                .child(self.text),
        }
    }
}
