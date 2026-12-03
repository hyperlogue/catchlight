//! Popovers anchored to a control.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
    AnyElement, App, DismissEvent, ElementId, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseDownEvent, ParentElement, Pixels, RenderOnce, Styled as _, Window, div, px,
};

use super::dialog::Held;
use super::popup::{Measured, panel, popup};
use crate::common::{ValueHandler, into_element};
use crate::inputs::OVERLAY;

into_element!(Popover);

/// Content that opens in a panel below a control, as the web's version
/// picker. Its owner keeps whether it is open and opens it from the
/// trigger; Escape or a press outside it asks the owner to close it. The
/// focus moves into it while it is open.
#[must_use]
pub struct Popover {
    id: ElementId,
    open: bool,
    trigger: Option<AnyElement>,
    content: Vec<AnyElement>,
    width: Width,
    initial_focus: Option<FocusHandle>,
    on_dismiss: Option<ValueHandler<DismissEvent>>,
}

/// How wide a popover's panel is.
#[derive(Debug, Clone, Copy)]
enum Width {
    Fixed(Pixels),
    /// As wide as its content, up to this.
    Fit(Pixels),
}

impl Popover {
    pub fn new(id: impl Into<ElementId>, open: bool) -> Self {
        Self {
            id: id.into(),
            open,
            trigger: None,
            content: Vec::new(),
            width: Width::Fixed(px(300.0)),
            initial_focus: None,
            on_dismiss: None,
        }
    }

    /// What it opens from; the popover opens below it.
    pub fn trigger(mut self, trigger: impl IntoElement) -> Self {
        self.trigger = Some(trigger.into_any_element());
        self
    }

    /// The panel's width, 300 px as the web's version picker until set.
    pub const fn width(mut self, width: Pixels) -> Self {
        self.width = Width::Fixed(width);
        self
    }

    /// Sizes the panel to its content, no wider than `max`.
    pub const fn fit_content(mut self, max: Pixels) -> Self {
        self.width = Width::Fit(max);
        self
    }

    /// What takes the focus as it opens, as a field to type in, in place
    /// of the panel itself. The focus goes back where it was as it closes.
    pub fn initial_focus(mut self, focus: &FocusHandle) -> Self {
        self.initial_focus = Some(focus.clone());
        self
    }

    pub fn on_dismiss(
        mut self,
        handler: impl Fn(&DismissEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }
}

impl ParentElement for Popover {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.content.extend(elements);
    }
}

impl std::fmt::Debug for Popover {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Popover")
            .field("id", &self.id)
            .field("open", &self.open)
            .field("width", &self.width)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let measured = window
            .use_keyed_state(
                ElementId::NamedChild(Arc::new(self.id.clone()), "trigger".into()),
                cx,
                |_, _| Measured::default(),
            )
            .read(cx)
            .clone();
        let mut anchor = div()
            .id(self.id.clone())
            .relative()
            .flex()
            .flex_none()
            .child(measured.probe())
            .children(self.trigger);
        if !self.open {
            return anchor;
        }
        let Some(bounds) = measured.get() else {
            // Measured as this frame draws; it opens on the next.
            window.refresh();
            return anchor;
        };
        let held = window.use_keyed_state(
            ElementId::NamedChild(Arc::new(self.id), "focus".into()),
            cx,
            Held::taking(self.initial_focus),
        );
        let focus = held.read(cx).focus();
        let dismiss = self.on_dismiss.unwrap_or_else(|| Rc::new(|_, _, _| {}));
        let escaped = dismiss.clone();
        // The web keeps it 8 px inside the window on either side.
        let room = window.viewport_size().width - px(16.0);
        let mut content = panel().id("popover");
        content = match self.width {
            Width::Fixed(width) => content.w(width.min(room)),
            Width::Fit(max) => content.max_w(max.min(room)),
        };
        let content = content
            .track_focus(&focus)
            .key_context(OVERLAY)
            .occlude()
            .on_mouse_down_out(move |event: &MouseDownEvent, window, cx| {
                if !bounds.contains(&event.position) {
                    dismiss(&DismissEvent, window, cx);
                }
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    escaped(&DismissEvent, window, cx);
                    cx.stop_propagation();
                }
            })
            .children(self.content);
        anchor = anchor.child(popup(bounds, content));
        anchor
    }
}
