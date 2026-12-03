//! Text in the roles the web editor gives it.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, FontWeight, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _,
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

    fn with_role(text: impl Into<SharedString>, role: Role) -> Self {
        Self {
            text: text.into(),
            role,
        }
    }
}

impl RenderOnce for Label {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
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
                .child(self.text),
            Role::Mono => div()
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(t.font_size_small)
                .line_height(relative(1.5))
                .text_color(t.text_secondary)
                .child(self.text),
        }
    }
}
