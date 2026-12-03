//! Tooltips: the web's `title` text, shown on hover.

use gpui_kit::{
    AnyView, App, AppContext as _, Context, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div, px, relative,
};

use crate::theme::TOKENS;

/// A tooltip builder for gpui's `tooltip` on an element with an id:
/// `div().id("fit").tooltip(tooltip("Fit model (F)"))`.
pub fn tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| TooltipView(text.clone())).into()
}

struct TooltipView(SharedString);

impl Render for TooltipView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = &TOKENS;
        // The web shows the platform's own tooltip; this is the look of its
        // menus, smaller.
        div()
            .max_w(px(320.0))
            .px(px(8.0))
            .py(px(4.0))
            .rounded(t.radius)
            .border_1()
            .border_color(t.border_strong)
            .bg(t.surface)
            .text_size(t.font_size_small)
            .line_height(relative(1.45))
            .text_color(t.text)
            .child(crate::viewport::covering())
            .child(self.0.clone())
    }
}
