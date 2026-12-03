//! A scrolling area with the theme's scrollbar.

use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    AnyElement, App, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement,
    RenderOnce, StyleRefinement, Styled, Window, div,
};

use crate::common::into_element;

into_element!(ScrollArea);

/// Content that scrolls vertically inside the area's bounds, with a thin
/// scrollbar in the theme's colours, as the web's `scrollbar-width: thin`.
/// Size it as any element; its children are the content.
#[must_use]
pub struct ScrollArea {
    id: ElementId,
    base: Div,
    children: Vec<AnyElement>,
}

impl ScrollArea {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            base: div(),
            children: Vec::new(),
        }
    }
}

impl std::fmt::Debug for ScrollArea {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScrollArea")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl ParentElement for ScrollArea {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl Styled for ScrollArea {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for ScrollArea {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.base
            .id(self.id)
            .min_h_0()
            .overflow_y_scrollbar()
            .children(self.children)
    }
}
