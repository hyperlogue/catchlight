//! Modal dialogs.

use std::rc::Rc;

use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, Context, DismissEvent, ElementId, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement, RenderOnce,
    SharedString, Styled as _, Window, anchored, deferred, div, point, px, relative, rgba,
};

use super::popup::{DIALOG_PRIORITY, shadow};
use crate::basics::{Icon, IconButton};
use crate::common::{ValueHandler, into_element};
use crate::layout::ScrollArea;
use crate::theme::TOKENS;

into_element!(Modal);

/// A modal dialog, as the web's `Modal`: a title, a body and actions over
/// a dimmed window. Render it while it is open. Escape, a click outside it
/// or its close button asks the owner to close it; the focus moves into it
/// and returns where it was once it is gone. Tab stays inside it.
#[must_use]
pub struct Modal {
    id: ElementId,
    title: SharedString,
    wide: bool,
    body: Vec<AnyElement>,
    footer: Vec<AnyElement>,
    on_close: Option<ValueHandler<DismissEvent>>,
}

impl Modal {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            wide: false,
            body: Vec::new(),
            footer: Vec::new(),
            on_close: None,
        }
    }

    /// 720 px across rather than 480.
    pub const fn wide(mut self, wide: bool) -> Self {
        self.wide = wide;
        self
    }

    /// Adds an action to the row at the bottom right, as the web's
    /// `data-catchlight-dialog-actions`.
    pub fn footer(mut self, action: impl IntoElement) -> Self {
        self.footer.push(action.into_any_element());
        self
    }

    pub fn on_close(
        mut self,
        handler: impl Fn(&DismissEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_close = Some(Rc::new(handler));
        self
    }
}

impl ParentElement for Modal {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl std::fmt::Debug for Modal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Modal")
            .field("id", &self.id)
            .field("title", &self.title)
            .field("wide", &self.wide)
            .finish_non_exhaustive()
    }
}

/// Where the focus was before a dialog took it, given back as the dialog
/// goes.
pub struct Held {
    focus: FocusHandle,
}

impl Held {
    /// Takes the focus for `focus` once this frame is drawn, and gives it
    /// back to what had it when this state is released.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let before = window.focused(cx);
        let handle: AnyWindowHandle = window.window_handle();
        cx.on_release(move |_, cx| {
            if let Some(before) = before {
                cx.defer(move |cx| {
                    handle
                        .update(cx, |_, window, cx| window.focus(&before, cx))
                        .ok();
                });
            }
        })
        .detach();
        let taken = focus.clone();
        window.defer(cx, move |window, cx| window.focus(&taken, cx));
        Self { focus }
    }

    pub fn focus(&self) -> FocusHandle {
        self.focus.clone()
    }
}

/// An element covering the window, above its content and any viewport.
pub fn cover(window: &Window, priority: usize, content: impl IntoElement) -> impl IntoElement {
    let size = window.viewport_size();
    deferred(
        anchored().position(point(px(0.0), px(0.0))).child(
            div()
                .w(size.width)
                .h(size.height)
                .child(crate::viewport::covering())
                .child(content),
        ),
    )
    .with_priority(priority)
}

impl RenderOnce for Modal {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let held = window.use_keyed_state(self.id.clone(), cx, Held::new);
        let focus = held.read(cx).focus();
        let viewport = window.viewport_size();
        let width = px(if self.wide { 720.0 } else { 480.0 }).min(viewport.width - px(32.0));
        let max_height = px(720.0).min(viewport.height - px(64.0));
        let close = self.on_close.unwrap_or_else(|| Rc::new(|_, _, _| {}));
        let (escaped, clicked, outside) = (close.clone(), close.clone(), close);

        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .py(px(16.0))
            .px(px(20.0))
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(relative(1.5))
                    .text_color(t.text)
                    .child(self.title),
            )
            .child(
                IconButton::new("close", Icon::Close, "Close dialog")
                    .on_click(move |_, window, cx| clicked(&DismissEvent, window, cx)),
            );
        let mut body = div()
            .flex()
            .flex_col()
            .p(px(20.0))
            .text_size(t.font_size)
            .text_color(t.text)
            .children(self.body);
        if !self.footer.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .mt(px(24.0))
                    .children(self.footer),
            );
        }
        let dialog = div()
            .id("dialog")
            .flex()
            .flex_col()
            .w(width)
            .max_h(max_height)
            .rounded(t.radius_large)
            .border_1()
            .border_color(t.border_strong)
            .bg(t.mantle)
            .shadow(shadow())
            .overflow_hidden()
            .track_focus(&focus)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    escaped(&DismissEvent, window, cx);
                    cx.stop_propagation();
                }
            })
            .child(header)
            .child(ScrollArea::new("body").flex_shrink(1.0).child(body))
            .focus_trap("trap", &focus);
        // The web's `::backdrop`, less its blur, which gpui cannot draw.
        let backdrop = div()
            .id(self.id)
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x070a_0eb3))
            .occlude()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                outside(&DismissEvent, window, cx);
            })
            .child(dialog);
        cover(window, DIALOG_PRIORITY, backdrop)
    }
}
