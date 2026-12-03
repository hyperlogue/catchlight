//! A scrolling area with the theme's scrollbar.

use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    AnyElement, App, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement,
    RenderOnce, StyleRefinement, Styled, Window, div,
};

use crate::common::into_element;

into_element!(ScrollArea);

/// The directions a [`ScrollArea`] scrolls in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ScrollAxis {
    #[default]
    Vertical,
    Horizontal,
    Both,
}

/// Content that scrolls inside the area's bounds, vertically unless
/// [`ScrollArea::axis`] says otherwise, with thin scrollbars in the theme's
/// colours, as the web's `scrollbar-width: thin`. Size it as any element;
/// its children are the content. Content that scrolls sideways needs a
/// width of its own, as a row that does not shrink.
#[must_use]
pub struct ScrollArea {
    id: ElementId,
    axis: ScrollAxis,
    base: Div,
    children: Vec<AnyElement>,
}

impl ScrollArea {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            axis: ScrollAxis::Vertical,
            base: div(),
            children: Vec::new(),
        }
    }

    pub const fn axis(mut self, axis: ScrollAxis) -> Self {
        self.axis = axis;
        self
    }
}

impl std::fmt::Debug for ScrollArea {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScrollArea")
            .field("id", &self.id)
            .field("axis", &self.axis)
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
        // The kit keys each area's scroll position by the place it was
        // made, which is here for every area; the area's id tells them apart.
        let scroll = ElementId::Name(format!("{} scroll", self.id).into());
        let area = self.base.id(self.id).min_h_0();
        match self.axis {
            ScrollAxis::Vertical => area
                .overflow_y_scrollbar()
                .id(scroll)
                .children(self.children)
                .into_any_element(),
            ScrollAxis::Horizontal => area
                .min_w_0()
                .overflow_x_scrollbar()
                .id(scroll)
                .children(self.children)
                .into_any_element(),
            // gpui-component lays the content of a two-way area out as a
            // row item, which stretches it to the area's height so nothing
            // overflows downwards; started at the top, it keeps its own.
            ScrollAxis::Both => area
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    // As tall as its content, shrunk to the area's height or
                    // greatest height, which a percentage would not follow.
                    div()
                        .w_full()
                        .flex_shrink(1.0)
                        .min_h_0()
                        .self_start()
                        .overflow_scrollbar()
                        .id(scroll)
                        .children(self.children),
                )
                .into_any_element(),
        }
    }
}
