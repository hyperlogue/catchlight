//! Text in the roles the web editor gives it.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, FontWeight, IntoElement, ParentElement as _, RenderOnce, Rgba, SharedString, Styled as _,
    Window, div, px, relative,
};

use crate::common::{into_element, mix};
use crate::theme::TOKENS;

into_element!(Label);

/// Text in one of the roles the web editor gives it.
#[must_use]
#[derive(Debug)]
pub struct Label {
    text: SharedString,
    role: Role,
    small: Option<bool>,
    color: Option<Rgba>,
    uppercase: bool,
}

#[derive(Debug, Clone, Copy)]
enum Role {
    Body,
    Heading,
    Hint,
    Error,
    Warning,
    Mono,
}

impl Label {
    /// Body text, as the web's `.catchlight` root text.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self::with_role(text, Role::Body)
    }

    /// A section heading, as the web inspector's section `h3`.
    pub fn heading(text: impl Into<SharedString>) -> Self {
        Self::with_role(text, Role::Heading)
    }

    /// Guidance and quiet status, as the web's `data-catchlight-hint`.
    pub fn hint(text: impl Into<SharedString>) -> Self {
        Self::with_role(text, Role::Hint)
    }

    /// Something that went wrong, as the web's `data-catchlight-import-error`.
    pub fn error(text: impl Into<SharedString>) -> Self {
        Self::with_role(text, Role::Error)
    }

    /// Something to put right, as the web's `data-catchlight-warning` box.
    pub fn warning(text: impl Into<SharedString>) -> Self {
        Self::with_role(text, Role::Warning)
    }

    /// Ids, paths and JSON in the monospace face, as the web's
    /// `data-catchlight-id`.
    pub fn mono(text: impl Into<SharedString>) -> Self {
        Self::with_role(text, Role::Mono)
    }

    /// At the small size, 11 px as the docked panels' counts, values and
    /// hints, or at the regular 13 px when `false`. Each role has its own
    /// size until this is set.
    pub const fn small(mut self, small: bool) -> Self {
        self.small = Some(small);
        self
    }

    /// In `color` instead of the role's.
    pub const fn color(mut self, color: Rgba) -> Self {
        self.color = Some(color);
        self
    }

    /// Whether a heading is set in capitals, as the inspector's are; the
    /// docked panels' group headings are not. Other roles keep their case.
    pub const fn uppercase(mut self, uppercase: bool) -> Self {
        self.uppercase = uppercase;
        self
    }

    fn with_role(text: impl Into<SharedString>, role: Role) -> Self {
        Self {
            text: text.into(),
            role,
            small: None,
            color: None,
            uppercase: true,
        }
    }
}

impl RenderOnce for Label {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let text = if matches!(self.role, Role::Heading) && self.uppercase {
            SharedString::from(self.text.to_uppercase())
        } else {
            self.text
        };
        let mut label = match self.role {
            Role::Body => div()
                .text_size(t.font_size)
                .line_height(relative(1.5))
                .text_color(t.text)
                .child(text),
            // gpui has no letter-spacing for the web's 0.04em.
            Role::Heading => div()
                .text_size(t.font_size_small)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_dim)
                .child(text),
            Role::Error => div()
                .text_size(t.font_size)
                .line_height(relative(1.5))
                .text_color(t.danger)
                .child(text),
            Role::Hint => div()
                .text_size(px(12.0))
                .line_height(relative(1.55))
                .text_color(t.text_dim)
                .child(text),
            Role::Warning => div()
                .py(px(8.0))
                .px(px(10.0))
                .rounded(t.radius)
                .border_l(px(3.0))
                .border_color(t.warn)
                .bg(mix(t.warn, 0.1, t.mantle))
                .text_size(px(12.0))
                .line_height(relative(1.7))
                .text_color(t.warn)
                .child(text),
            Role::Mono => div()
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(t.font_size_small)
                .line_height(relative(1.5))
                .text_color(t.text_secondary)
                .child(text),
        };
        if let Some(small) = self.small {
            label = label.text_size(if small {
                t.font_size_small
            } else {
                t.font_size
            });
        }
        if let Some(color) = self.color {
            label = label.text_color(color);
        }
        label
    }
}
