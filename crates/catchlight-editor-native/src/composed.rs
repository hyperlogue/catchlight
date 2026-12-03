//! Parts the versions, review and import views compose from library parts
//! and gpui styling for want of a library control. Each belongs in
//! `catchlight-ui`; until it is there, it is built here and nowhere else.

use catchlight_ui::TOKENS;
use catchlight_ui::gpui::{
    AnyElement, Div, ElementId, IntoElement, ParentElement as _, Rgba, SharedString, Styled as _,
    div, px,
};

/// An element id from text.
pub fn id(text: impl Into<String>) -> ElementId {
    ElementId::Name(SharedString::from(text.into()))
}

/// Text at 11 px in `color`, as the web's `small`.
pub fn small(text: impl Into<SharedString>, color: Rgba) -> Div {
    div()
        .text_size(px(11.0))
        .text_color(color)
        .child(text.into())
}

/// A short tag in a pill, accented while `active`, as the web's version
/// badge ("Now", "v3") and a comment's delivery.
pub fn pill(text: impl Into<SharedString>, active: bool) -> AnyElement {
    let t = &TOKENS;
    div()
        .flex_none()
        .px(px(5.0))
        .rounded(px(4.0))
        .text_size(px(11.0))
        .bg(if active { t.accent_soft } else { t.well })
        .text_color(if active { t.accent } else { t.text_secondary })
        .child(text.into())
        .into_any_element()
}
