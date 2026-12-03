//! Small marks: a count badge, a tag and a status dot.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, FontWeight, IntoElement, ParentElement as _, RenderOnce, Rgba, SharedString, Styled as _,
    Window, div, px, rgb,
};

use crate::common::into_element;
use crate::theme::TOKENS;

into_element!(CountBadge, Tag, StatusDot);

/// A count in a pill, as the web's tab and review counts.
#[must_use]
#[derive(Debug)]
pub struct CountBadge {
    count: usize,
    attention: bool,
}

impl CountBadge {
    pub const fn new(count: usize) -> Self {
        Self {
            count,
            attention: false,
        }
    }

    /// Calls for a look, in the agent's colour, as the web's replied review.
    pub const fn attention(mut self, attention: bool) -> Self {
        self.attention = attention;
        self
    }
}

impl RenderOnce for CountBadge {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        // The web's literal text colour on the agent's fill.
        let (bg, fg) = if self.attention {
            (t.agent, rgb(0x0017_122b))
        } else {
            (t.surface_raised, t.text_secondary)
        };
        div()
            .flex()
            .flex_none()
            .justify_center()
            .min_w(px(16.0))
            .h(px(16.0))
            .px(px(5.0))
            .rounded(px(8.0))
            .bg(bg)
            .text_color(fg)
            .text_size(px(10.5))
            .font_weight(FontWeight::SEMIBOLD)
            .line_height(px(16.0))
            .child(SharedString::from(self.count.to_string()))
    }
}

/// A short tag in a small box, as the web's version badge ("Now", "v3"):
/// monospace on the raised surface, or the accent while active. It only
/// labels; [`Chip`](super::Chip) is the framed name that can be clicked.
#[must_use]
#[derive(Debug)]
pub struct Tag {
    text: SharedString,
    active: bool,
}

impl Tag {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            active: false,
        }
    }

    /// In the accent, as the version on show.
    pub const fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }
}

impl RenderOnce for Tag {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let (bg, fg) = if self.active {
            (t.accent_soft, t.accent)
        } else {
            (t.surface_raised, t.text_secondary)
        };
        div()
            .flex()
            .flex_none()
            .justify_center()
            .min_w(px(26.0))
            .px(px(5.0))
            .py(px(1.0))
            .rounded(px(4.0))
            .bg(bg)
            .text_color(fg)
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(px(10.5))
            .font_weight(FontWeight(650.0))
            .child(self.text)
    }
}

/// A 5 px dot in a status colour, as the web's save state.
#[must_use]
#[derive(Debug)]
pub struct StatusDot {
    color: Rgba,
}

impl StatusDot {
    pub const fn new(color: Rgba) -> Self {
        Self { color }
    }
}

impl RenderOnce for StatusDot {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .flex_none()
            .size(px(5.0))
            .rounded_full()
            .bg(self.color)
    }
}
