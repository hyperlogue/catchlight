//! Shorthands the versions, review and import views share.

use catchlight_ui::gpui::{AnyElement, ElementId, IntoElement, Rgba, SharedString};
use catchlight_ui::{Label, Tag};

/// An element id from text.
pub fn id(text: impl Into<String>) -> ElementId {
    ElementId::Name(SharedString::from(text.into()))
}

/// Text at 11 px in `color`, as the web's `small`.
pub fn small(text: impl Into<SharedString>, color: Rgba) -> Label {
    Label::new(text).small(true).color(color)
}

/// A short tag, accented while `active`, as a comment's delivery.
pub fn pill(text: impl Into<SharedString>, active: bool) -> AnyElement {
    Tag::new(text).active(active).into_any_element()
}
