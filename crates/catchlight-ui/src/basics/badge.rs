//! Small marks: a count badge and a status dot.

use gpui_kit::{
    App, FontWeight, IntoElement, ParentElement as _, RenderOnce, Rgba, SharedString, Styled as _,
    Window, div, px, rgb,
};

use crate::common::into_element;
use crate::theme::TOKENS;

into_element!(CountBadge, StatusDot);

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
