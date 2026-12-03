//! The heading over an inspector.

use gpui_kit::{
    AnyElement, App, FontWeight, IntoElement, ParentElement as _, RenderOnce, Rgba, SharedString,
    Styled as _, Window, div, px, relative,
};

use super::{Icon, Label};
use crate::common::into_element;
use crate::layout::{column, row};
use crate::theme::TOKENS;

into_element!(SelectionHeading);

/// What an inspector shows, as the web's `data-catchlight-selection-heading`:
/// an icon on a tinted square, the name and a line saying what it is, with
/// room for a control at the end.
#[must_use]
pub struct SelectionHeading {
    icon: Icon,
    name: SharedString,
    subtitle: Option<SharedString>,
    icon_color: Rgba,
    end: Option<AnyElement>,
}

impl SelectionHeading {
    pub fn new(icon: Icon, name: impl Into<SharedString>) -> Self {
        Self {
            icon,
            name: name.into(),
            subtitle: None,
            icon_color: TOKENS.accent,
            end: None,
        }
    }

    /// The line under the name, as the node's kind.
    pub fn subtitle(mut self, subtitle: impl Into<SharedString>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// The icon's colour, the accent until set; recording uses the record
    /// marker.
    pub const fn icon_color(mut self, color: Rgba) -> Self {
        self.icon_color = color;
        self
    }

    /// A control after the name, as a comment button.
    pub fn end(mut self, element: impl IntoElement) -> Self {
        self.end = Some(element.into_any_element());
        self
    }
}

impl std::fmt::Debug for SelectionHeading {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelectionHeading")
            .field("icon", &self.icon)
            .field("name", &self.name)
            .field("subtitle", &self.subtitle)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for SelectionHeading {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let mark = div()
            .flex_none()
            .size(px(32.0))
            .rounded(px(8.0))
            .bg(t.accent_soft)
            .flex()
            .items_center()
            .justify_center()
            .child(self.icon.sized(px(16.0)).text_color(self.icon_color));
        let text = column()
            .flex_1()
            .min_w_0()
            .gap(px(1.0))
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(relative(1.3))
                    .text_color(t.text)
                    .child(self.name),
            )
            .children(
                self.subtitle
                    .map(|subtitle| Label::new(subtitle).small(true).color(t.text_secondary)),
            );
        row()
            .gap(px(10.0))
            .pt(px(14.0))
            .px(px(14.0))
            .pb(px(12.0))
            .child(mark)
            .child(text)
            .children(self.end)
    }
}
