//! A control with its label, as the web's `Field`.

use gpui_kit::{
    AnyElement, App, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _,
    Window, div, px, relative,
};

use crate::common::into_element;
use crate::layout::{column, row};
use crate::theme::TOKENS;

into_element!(Field);

/// A control with its label: beside it at the label width, as the web's
/// `data-catchlight-field` rows, or above it, as its
/// `data-catchlight-form-label` in dialogs. A hint may follow the control.
#[must_use]
pub struct Field {
    label: SharedString,
    control: AnyElement,
    hint: Option<SharedString>,
    stacked: bool,
}

impl Field {
    pub fn new(label: impl Into<SharedString>, control: impl IntoElement) -> Self {
        Self {
            label: label.into(),
            control: control.into_any_element(),
            hint: None,
            stacked: false,
        }
    }

    /// Guidance under the control, as the web's `data-catchlight-field-hint`.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Puts the label above the control instead of beside it.
    pub const fn stacked(mut self, stacked: bool) -> Self {
        self.stacked = stacked;
        self
    }
}

impl std::fmt::Debug for Field {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Field")
            .field("label", &self.label)
            .field("hint", &self.hint)
            .field("stacked", &self.stacked)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for Field {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let label = div()
            .text_size(px(12.0))
            .text_color(t.text_secondary)
            .child(self.label);
        let hint = self.hint.map(|hint| {
            div()
                .text_size(px(12.0))
                .line_height(relative(1.55))
                .text_color(t.text_dim)
                .child(hint)
        });
        if self.stacked {
            return column()
                .w_full()
                .gap(px(8.0))
                .child(label)
                .child(self.control)
                .children(hint);
        }
        let line = row()
            .w_full()
            .gap(px(8.0))
            .min_h(t.control_height)
            .child(label.flex_none().w(t.label_width))
            .child(div().flex_1().min_w_0().child(self.control));
        let field = column().w_full().my(px(4.0)).child(line);
        match hint {
            Some(hint) => field.child(hint.ml(t.label_width + px(8.0)).mt(px(2.0))),
            None => field,
        }
    }
}
