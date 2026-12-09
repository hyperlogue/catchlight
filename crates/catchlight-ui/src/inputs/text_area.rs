//! Multi-line text.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, SharedString, Styled as _, Subscription, Window, div, px,
    relative,
};

use super::field::{ring, still_text, watch};
use crate::common::{DISABLED_FIELD_OPACITY, Latest, ValueHandler, alpha, into_element};
use crate::theme::TOKENS;

into_element!(TextArea);

/// What a [`TextArea`] holds: its text, caret and focus. Clones share it.
#[derive(Clone)]
pub struct TextAreaState(Entity<Area>);

struct Area {
    input: Entity<TextareaState>,
    /// The fewest and most lines it shows as it grows with its text.
    rows: (usize, usize),
    on_submit: Latest<ValueHandler<SharedString>>,
    on_change: Latest<ValueHandler<SharedString>>,
    /// Drawn disabled, without the kit's editor, last time.
    still: Cell<bool>,
    _events: Subscription,
}

/// Three lines tall, growing to eight with the text.
const DEFAULT_ROWS: (usize, usize) = (3, 8);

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
            rows: DEFAULT_ROWS,
            on_submit: Latest::new(),
            on_change: Latest::new(),
            still: Cell::new(false),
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

    /// Replaces what shows while it is empty.
    pub fn set_placeholder(
        &self,
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let placeholder = placeholder.into();
        let input = self.0.read(cx).input.clone();
        input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
        });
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
        let handler = match event {
            InputEvent::PressEnter {
                secondary: true, ..
            } => self.on_submit.get(),
            InputEvent::Change => self.on_change.get(),
            _ => None,
        };
        if let Some(handler) = handler {
            let value = self.input.read(cx).value();
            // Once this area is no longer being updated, so the handler may
            // read or set the state that called it.
            window.defer(cx, move |window, cx| handler(&value, window, cx));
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
    read_only: bool,
    mono: bool,
    rows: (usize, usize),
    on_submit: Option<ValueHandler<SharedString>>,
    on_change: Option<ValueHandler<SharedString>>,
}

impl TextArea {
    pub fn new(state: &TextAreaState) -> Self {
        Self {
            state: state.clone(),
            disabled: false,
            read_only: false,
            mono: false,
            rows: DEFAULT_ROWS,
            on_submit: None,
            on_change: None,
        }
    }

    /// At least `min` lines tall, growing with the text to `max`; three to
    /// eight until set.
    pub fn rows(mut self, min: usize, max: usize) -> Self {
        let min = min.max(1);
        self.rows = (min, max.max(min));
        self
    }

    /// Ids, JSON and code in the monospace face at 12 px, as the web's
    /// extension editor.
    pub const fn mono(mut self, mono: bool) -> Self {
        self.mono = mono;
        self
    }

    /// Text that can be read, selected and copied but not changed: it keeps
    /// full strength on the panel's darker ground rather than dimming as
    /// [`Self::disabled`] does.
    pub const fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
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

    /// Hears the text after each edit.
    pub fn on_change(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for TextArea {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextArea")
            .field("state", &self.state)
            .field("disabled", &self.disabled)
            .field("read_only", &self.read_only)
            .field("mono", &self.mono)
            .field("rows", &self.rows)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for TextArea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let rows = self.rows;
        let area = self.state.0.read(cx);
        area.on_submit.set(self.on_submit);
        area.on_change.set(self.on_change);
        // The editor counts its wrapped lines as it lays them out, so one
        // back after being disabled grows to them on the frame after.
        if area.still.replace(self.disabled) && !self.disabled {
            window.request_animation_frame();
        }
        if area.rows != rows {
            self.state.0.update(cx, |area, cx| {
                area.rows = rows;
                area.input
                    .update(cx, |input, cx| input.set_auto_grow(rows.0, rows.1, cx));
            });
        }
        watch(&self.state.0, window, cx);
        let input = self.state.0.read(cx).input.clone();
        let focused = input.read(cx).focus_handle(cx).is_focused(window) && !self.disabled;
        let (size, leading) = if self.mono {
            (px(12.0), 1.8)
        } else {
            (t.font_size, 1.5)
        };
        let area = if self.disabled {
            // No kit editor, which would stay a tab stop: the text, as many
            // lines as the editor would grow to.
            let shown = input.read(cx);
            let (text, color) = still_text(
                shown.value(),
                shown.presentation().placeholder(),
                false,
                t.text,
            );
            // The kit's editor rounds its line to whole pixels and sits its
            // text 8 px further in, with 2 px above and below.
            let line = (size * leading).round();
            let mut still = div()
                .w_full()
                .min_h(line * rows.0 as f32 + px(4.0))
                .max_h(line * rows.1 as f32 + px(4.0))
                .px(px(16.0))
                .pt(px(2.0))
                .pb(px(2.0))
                .overflow_hidden()
                .text_size(size)
                .line_height(line)
                .text_color(color)
                .child(text);
            if self.mono {
                still = still.font_family(cx.theme().mono_font_family.clone());
            }
            still.into_any_element()
        } else {
            let mut area = Textarea::new(&input)
                .appearance(false)
                .readonly(self.read_only)
                .small()
                .w_full()
                .px(px(8.0))
                .text_color(t.text)
                .text_size(size)
                .line_height(relative(leading));
            if self.mono {
                area = area.font_family(cx.theme().mono_font_family.clone());
            }
            area.into_any_element()
        };
        let mut frame = div()
            .key_context(super::TEXT_ENTRY)
            .w_full()
            .min_w_0()
            .py(px(3.0))
            .rounded(t.radius)
            .border_1()
            .border_color(alpha(t.surface, 0.0))
            .bg(t.surface)
            .child(area);
        if self.read_only {
            frame = frame.bg(t.mantle).border_color(t.border);
        }
        if focused {
            frame = frame.shadow(ring(t.accent));
        }
        if self.disabled {
            frame = frame.opacity(DISABLED_FIELD_OPACITY);
        }
        frame
    }
}
