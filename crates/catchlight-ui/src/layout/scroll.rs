//! A scrolling area with the theme's scrollbar.

use gpui_kit::base::{InteractiveElementExt as _, ScrollableMask, Scrollbar, ScrollbarAxis};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AbsoluteLength, AnyElement, App, DefiniteLength, Div, ElementId, InteractiveElement as _,
    IntoElement, Overflow, ParentElement, Pixels, RenderOnce, ScrollHandle, SizeRefinement,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Window, canvas, div, px,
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

/// Room kept beside the content for the scrollbar's thumb, which is
/// drawn over the content's edge.
const GUTTER: Pixels = px(12.0);

/// The caller's padding on one edge, when given in pixels.
const fn padding(edge: Option<DefiniteLength>) -> Pixels {
    match edge {
        Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(padding))) => padding,
        _ => px(0.0),
    }
}

/// Content that scrolls inside the area's bounds, vertically unless
/// [`ScrollArea::axis`] says otherwise, with thin scrollbars in the theme's
/// colours, as the web's `scrollbar-width: thin`. Size it as any element;
/// its children are the content. Content that scrolls sideways needs a
/// width of its own, as a row that does not shrink. While the content
/// overflows, its padding on the scrollbar's side is at least the thumb's
/// room, so the thumb never covers it.
#[must_use]
pub struct ScrollArea {
    id: ElementId,
    axis: ScrollAxis,
    stable_gutter: bool,
    handle: Option<ScrollHandle>,
    base: Div,
    children: Vec<AnyElement>,
}

impl ScrollArea {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            axis: ScrollAxis::Vertical,
            stable_gutter: false,
            handle: None,
            base: div(),
            children: Vec::new(),
        }
    }

    pub const fn axis(mut self, axis: ScrollAxis) -> Self {
        self.axis = axis;
        self
    }

    /// Keeps the scrollbar's room whether or not the content overflows, so
    /// what lines up at the content's far edge never moves as it starts or
    /// stops scrolling.
    pub const fn stable_gutter(mut self, stable: bool) -> Self {
        self.stable_gutter = stable;
        self
    }

    /// Scrolls through `handle`, which its owner keeps to move the area
    /// itself.
    pub fn handle(mut self, handle: ScrollHandle) -> Self {
        self.handle = Some(handle);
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
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = ElementId::Name(format!("{} scroll", self.id).into());
        let handle = self.handle.take().unwrap_or_else(|| {
            window
                .use_keyed_state(scroll.clone(), cx, |_, _| ScrollHandle::default())
                .read(cx)
                .clone()
        });
        let (vertical, horizontal) = match self.axis {
            ScrollAxis::Vertical => (true, false),
            ScrollAxis::Horizontal => (false, true),
            ScrollAxis::Both => (true, true),
        };
        // As the kit's own scrolling element: an outer box takes the
        // caller's size and place among its siblings, an area inside it
        // scrolls, and the content inside that keeps the caller's other
        // styles. The scrollbar is drawn over the area, beside it.
        let style = self.base.style();
        let mut outer = div().id(self.id).relative().flex();
        {
            let outer = outer.style();
            outer.size = style.size.clone();
            outer.min_size = style.min_size.clone();
            outer.max_size = style.max_size.clone();
            outer.flex_grow = style.flex_grow;
            outer.flex_shrink = style.flex_shrink;
            outer.flex_basis = style.flex_basis;
            outer.align_self = style.align_self;
            outer.overflow.x = horizontal.then_some(Overflow::Hidden);
            outer.overflow.y = vertical.then_some(Overflow::Hidden);
        }
        outer = if horizontal && !vertical {
            outer.flex_row()
        } else {
            outer.flex_col()
        };
        // The content keeps its own size: capped at the area's, it would
        // not overflow, and so would not scroll.
        style.size = SizeRefinement::default();
        style.max_size = SizeRefinement::default();
        style.flex_grow = None;
        style.flex_shrink = None;
        style.flex_basis = None;
        style.align_self = None;
        // While the content overflows, the thumb keeps its own room beside
        // it rather than covering its edge; it shows once laid out.
        let over = handle.max_offset();
        let (over_x, over_y) = (horizontal && over.x > px(0.0), vertical && over.y > px(0.0));
        let right = padding(style.padding.right).max(GUTTER);
        let bottom = padding(style.padding.bottom).max(GUTTER);
        let mut content = self.base.flex_none().children(self.children);
        content = match self.axis {
            ScrollAxis::Vertical => content.h_auto().min_h_full(),
            ScrollAxis::Horizontal => content.w_auto().min_w_full(),
            ScrollAxis::Both => content.size_auto().min_size_full(),
        };
        if over_y || (vertical && self.stable_gutter) {
            content = content.pr(right);
        }
        if over_x || (horizontal && self.stable_gutter) {
            content = content.pb(bottom);
        }
        let mut area = div()
            .id(scroll.clone())
            .size_full()
            .flex()
            .track_scroll(&handle)
            .lock_scroll_axis();
        area = match self.axis {
            ScrollAxis::Vertical => area.flex_col().overflow_y_scroll(),
            ScrollAxis::Horizontal => area.flex_row().overflow_x_scroll(),
            // A row item would be stretched to the area's height, and so
            // never overflow downwards.
            ScrollAxis::Both => area.items_start().overflow_scroll(),
        };
        let watched = handle.clone();
        let probe = canvas(
            move |_, window, _| {
                let now = watched.max_offset();
                if (horizontal && now.x > px(0.0)) != over_x
                    || (vertical && now.y > px(0.0)) != over_y
                {
                    window.refresh();
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_0();
        let axis = match self.axis {
            ScrollAxis::Vertical => ScrollbarAxis::Vertical,
            ScrollAxis::Horizontal => ScrollbarAxis::Horizontal,
            ScrollAxis::Both => ScrollbarAxis::Both,
        };
        outer
            .child(area.child(content))
            // A plain mouse wheel has only a vertical axis, which a
            // sideways area would otherwise ignore.
            .when(horizontal && !vertical, |outer| {
                outer.child(ScrollableMask::vertical_wheel(&handle))
            })
            .child(probe)
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::new(&handle)
                        .id(ElementId::Name(format!("{scroll}bar").into()))
                        .axis(axis)
                        .viewport_from_layout(),
                ),
            )
    }
}
