//! Resizable splits and the bottom dock.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, AppContext as _, ElementId, Empty, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, Pixels, RenderOnce,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::common::{ValueHandler, alpha, into_element, tab_stop};
use crate::theme::TOKENS;

into_element!(Split);

/// The side of a [`Split`] its sized pane sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    const fn horizontal(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    /// Whether moving the handle right or down grows the pane.
    const fn grows_forward(self) -> bool {
        matches!(self, Self::Left | Self::Top)
    }
}

/// How far an arrow key moves a split's handle.
const KEY_STEP: f32 = 12.0;

/// `size` within the split's limits.
pub fn clamp_size(size: Pixels, min: Pixels, max: Pixels) -> Pixels {
    size.max(min).min(max.max(min))
}

/// The pane's size after the pointer moved `moved` along the split from
/// where a drag began at `start`.
pub fn dragged_size(start: Pixels, moved: Pixels, edge: Edge) -> Pixels {
    if edge.grows_forward() {
        start + moved
    } else {
        start - moved
    }
}

/// The pane's size after `key`, or `None` if the key does not move it.
pub fn keyed_size(size: Pixels, default: Pixels, key: &str, edge: Edge) -> Option<Pixels> {
    let (backward, forward) = if edge.horizontal() {
        ("left", "right")
    } else {
        ("up", "down")
    };
    let moved = match key {
        "home" => return Some(default),
        key if key == backward => px(-KEY_STEP),
        key if key == forward => px(KEY_STEP),
        _ => return None,
    };
    Some(dragged_size(size, moved, edge))
}

/// A pane of a size the app keeps beside the rest of a layout, with a
/// handle between them, as the web editor's side panels and dock. Drag the
/// handle, or focus it and press the arrow keys, to resize the pane;
/// double-click it or press Home to restore the default. The app hears
/// each new size, within the limits, so it can keep and remember it.
#[must_use]
pub struct Split {
    id: ElementId,
    edge: Edge,
    size: Pixels,
    min: Pixels,
    max: Pixels,
    default: Pixels,
    gap: Pixels,
    collapsed: bool,
    pane: Option<AnyElement>,
    rest: Option<AnyElement>,
    on_resize: Option<ValueHandler<Pixels>>,
}

impl Split {
    /// A split whose pane sits on `edge`, `size` across.
    pub fn new(id: impl Into<ElementId>, edge: Edge, size: Pixels) -> Self {
        Self {
            id: id.into(),
            edge,
            size,
            min: px(0.0),
            max: px(f32::MAX),
            default: size,
            gap: px(0.0),
            collapsed: false,
            pane: None,
            rest: None,
            on_resize: None,
        }
    }

    pub const fn limits(mut self, min: Pixels, max: Pixels) -> Self {
        self.min = min;
        self.max = max;
        self
    }

    /// The size double-click and Home restore.
    pub const fn default_size(mut self, default: Pixels) -> Self {
        self.default = default;
        self
    }

    /// Space between the pane and the rest, which the handle covers.
    pub const fn gap(mut self, gap: Pixels) -> Self {
        self.gap = gap;
        self
    }

    /// Lets the pane take only the size its content needs, with no handle,
    /// as the web's collapsed dock.
    pub const fn collapsed(mut self, collapsed: bool) -> Self {
        self.collapsed = collapsed;
        self
    }

    pub fn pane(mut self, pane: impl IntoElement) -> Self {
        self.pane = Some(pane.into_any_element());
        self
    }

    pub fn rest(mut self, rest: impl IntoElement) -> Self {
        self.rest = Some(rest.into_any_element());
        self
    }

    pub fn on_resize(mut self, handler: impl Fn(&Pixels, &mut Window, &mut App) + 'static) -> Self {
        self.on_resize = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for Split {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Split")
            .field("id", &self.id)
            .field("edge", &self.edge)
            .field("size", &self.size)
            .field("min", &self.min)
            .field("max", &self.max)
            .field("default", &self.default)
            .field("collapsed", &self.collapsed)
            .finish_non_exhaustive()
    }
}

/// What a drag of a split's handle carries: which split, since every split
/// hears every drag of this type.
struct Dragged(ElementId);

impl RenderOnce for Split {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let edge = self.edge;
        let horizontal = edge.horizontal();
        let (min, max, default) = (self.min, self.max, self.default);
        let size = clamp_size(self.size, min, max);
        let mut pane = div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .min_h_0();
        if !self.collapsed {
            pane = if horizontal {
                pane.w(size).h_full()
            } else {
                pane.h(size).w_full()
            };
        }
        pane = pane.children(self.pane);
        let rest = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .children(self.rest);
        let gap = div().flex_none();
        let gap = if horizontal {
            gap.w(self.gap)
        } else {
            gap.h(self.gap)
        };

        let mut split = div()
            .id(self.id.clone())
            .relative()
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0();
        split = if horizontal {
            split.flex_row()
        } else {
            split.flex_col()
        };
        let (first, last) = if edge.grows_forward() {
            (pane, rest)
        } else {
            (rest, pane)
        };
        if self.collapsed {
            return split.child(first).child(gap).child(last);
        }

        let resize = self.on_resize;
        let report = move |next: Pixels, window: &mut Window, cx: &mut App| {
            if let Some(handler) = &resize {
                handler(&clamp_size(next, min, max), window, cx);
            }
        };
        let report = Rc::new(report);
        let focus = tab_stop(&self.id, true, window, cx);
        let thickness = self.gap.max(t.gutter);
        let (dragged, keyed, clicked) = (report.clone(), report.clone(), report);
        let id = self.id.clone();
        let hover = alpha(t.accent, 0.45);
        let mut handle = div()
            .id("handle")
            .absolute()
            .track_focus(&focus)
            .hover(move |style| style.bg(hover))
            .focus_visible(move |style| style.bg(hover))
            .on_drag(Dragged(id), |_, _, _, cx| cx.new(|_| Empty))
            .on_mouse_down(MouseButton::Left, {
                let focus = focus.clone();
                move |_, window, cx| window.focus(&focus, cx)
            })
            .on_click(move |event, window, cx| {
                if event.click_count() == 2 {
                    clicked(default, window, cx);
                }
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if let Some(next) = keyed_size(size, default, &event.keystroke.key, edge) {
                    keyed(next, window, cx);
                    cx.stop_propagation();
                }
            });
        // The handle sits centred on the gap, as the web's sits in the
        // panels' gutter, ending 12 px short of a side handle's ends.
        let offset = (thickness - self.gap) / 2.0;
        handle = if horizontal {
            handle
                .cursor_col_resize()
                .w(thickness)
                .top(px(12.0))
                .bottom(px(12.0))
                .rounded(px(3.0))
        } else {
            handle.cursor_row_resize().h(thickness).left_0().right_0()
        };
        handle = match edge {
            Edge::Left => handle.left(size - offset),
            Edge::Right => handle.right(size - offset),
            Edge::Top => handle.top(size - offset),
            Edge::Bottom => handle.bottom(size - offset),
        };
        let this = self.id;
        let half_gap = self.gap / 2.0;
        split
            .on_drag_move::<Dragged>(move |event, window, cx| {
                if event.drag(cx).0 != this {
                    return;
                }
                let position = event.event.position;
                let bounds = event.bounds;
                // The handle's middle follows the pointer.
                let reach = match edge {
                    Edge::Left => position.x - bounds.left(),
                    Edge::Right => bounds.right() - position.x,
                    Edge::Top => position.y - bounds.top(),
                    Edge::Bottom => bounds.bottom() - position.y,
                };
                dragged(reach - half_gap, window, cx);
            })
            .child(first)
            .child(gap)
            .child(last)
            .child(handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_stay_within_limits() {
        assert_eq!(clamp_size(px(100.0), px(180.0), px(400.0)), px(180.0));
        assert_eq!(clamp_size(px(500.0), px(180.0), px(400.0)), px(400.0));
        assert_eq!(clamp_size(px(248.0), px(180.0), px(400.0)), px(248.0));
    }

    #[test]
    fn a_drag_grows_the_pane_toward_the_rest() {
        assert_eq!(dragged_size(px(248.0), px(20.0), Edge::Left), px(268.0));
        assert_eq!(dragged_size(px(304.0), px(20.0), Edge::Right), px(284.0));
        assert_eq!(dragged_size(px(220.0), px(-30.0), Edge::Bottom), px(250.0));
    }

    #[test]
    fn arrow_keys_move_the_handle_12_px_and_home_restores() {
        let keyed = |key, edge| keyed_size(px(248.0), px(200.0), key, edge);
        assert_eq!(keyed("right", Edge::Left), Some(px(260.0)));
        assert_eq!(keyed("left", Edge::Left), Some(px(236.0)));
        assert_eq!(keyed("left", Edge::Right), Some(px(260.0)));
        assert_eq!(keyed("up", Edge::Bottom), Some(px(260.0)));
        assert_eq!(keyed("down", Edge::Bottom), Some(px(236.0)));
        assert_eq!(keyed("up", Edge::Left), None);
        assert_eq!(keyed("home", Edge::Right), Some(px(200.0)));
    }
}
