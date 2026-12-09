//! The bottom dock: tabs and actions over a body that collapses.

use gpui_kit::{
    AnyElement, App, ElementId, IntoElement, ParentElement as _, Pixels, RenderOnce, Styled as _,
    Window, div, px,
};

use super::{ScrollArea, TabStrip};
use crate::common::into_element;
use crate::theme::TOKENS;

into_element!(Dock);

/// The web editor's posing-tools dock: a 36 px header with a tab strip on
/// the left and actions on the right, over a scrolling body that is left
/// out while the dock is collapsed. Put it in a [`super::Split`] on the
/// bottom edge, collapsed while the dock is.
#[must_use]
pub struct Dock {
    id: ElementId,
    open: bool,
    tabs: Option<TabStrip>,
    actions: Vec<AnyElement>,
    body: Option<AnyElement>,
    bottom_radius: Pixels,
}

impl Dock {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            open: true,
            tabs: None,
            actions: Vec::new(),
            body: None,
            bottom_radius: px(0.0),
        }
    }

    pub const fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn tabs(mut self, tabs: TabStrip) -> Self {
        self.tabs = Some(tabs);
        self
    }

    /// Adds an action to the header's right end.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    /// Rounds its bottom corners, to sit in a rounded frame.
    pub const fn bottom_radius(mut self, radius: Pixels) -> Self {
        self.bottom_radius = radius;
        self
    }

    pub fn body(mut self, body: impl IntoElement) -> Self {
        self.body = Some(body.into_any_element());
        self
    }
}

impl std::fmt::Debug for Dock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dock")
            .field("id", &self.id)
            .field("open", &self.open)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for Dock {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let tabs = self.tabs.map(|mut tabs| {
            tabs.in_header = true;
            tabs
        });
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .h(px(36.0))
            // The strip scrolls sideways itself, so a narrow dock's tabs
            // pass under nothing.
            .child(div().flex().min_w_0().h_full().children(tabs))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.0))
                    .pr(px(8.0))
                    .children(self.actions),
            );
        let mut dock = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .bg(t.mantle)
            .rounded_b(self.bottom_radius)
            .border_t_1()
            .border_color(t.border)
            .child(header);
        if self.open {
            dock = dock.child(ScrollArea::new(self.id).flex_1().children(self.body));
        }
        dock
    }
}
