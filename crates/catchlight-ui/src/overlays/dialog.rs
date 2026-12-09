//! Modal dialogs.

use std::rc::Rc;

use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, Context, DismissEvent, ElementId, ExternalPaths, FocusHandle,
    FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    Pixels, RenderOnce, SharedString, Styled as _, Subscription, Window, anchored, deferred, div,
    point, px, relative, rgba,
};

use super::popup::{DIALOG_PRIORITY, shadow};
use crate::basics::{Icon, IconButton};
use crate::common::{ValueHandler, into_element};
use crate::inputs::OVERLAY;
use crate::layout::ScrollArea;
use crate::theme::TOKENS;

into_element!(Modal);

/// A modal dialog, as the web's `Modal`: a title, a body and actions over
/// a dimmed window. Render it while it is open. Escape, a click outside it
/// or its close button asks the owner to close it; the focus moves into it
/// and returns where it was once it is gone. Tab stays inside it. A body
/// taller than the dialog scrolls under its title while its actions stay in
/// view.
#[must_use]
pub struct Modal {
    id: ElementId,
    title: SharedString,
    /// Small and quiet beside the title.
    subtitle: Option<SharedString>,
    /// Left of the title, as a back arrow.
    leading: Option<AnyElement>,
    /// In the middle of the title bar, as a step indicator.
    center: Option<AnyElement>,
    /// Right of the middle, before the close button.
    actions: Vec<AnyElement>,
    wide: bool,
    size: Option<(Pixels, Pixels)>,
    body: Vec<AnyElement>,
    footer: Vec<AnyElement>,
    initial_focus: Option<FocusHandle>,
    on_close: Option<ValueHandler<DismissEvent>>,
    on_escape: Option<ValueHandler<DismissEvent>>,
    on_drop: Option<ValueHandler<ExternalPaths>>,
}

impl Modal {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: None,
            leading: None,
            center: None,
            actions: Vec::new(),
            wide: false,
            size: None,
            body: Vec::new(),
            footer: Vec::new(),
            initial_focus: None,
            on_close: None,
            on_escape: None,
            on_drop: None,
        }
    }

    /// 720 px across rather than 480.
    pub const fn wide(mut self, wide: bool) -> Self {
        self.wide = wide;
        self
    }

    /// This wide and tall, less a margin in a smaller window, rather than
    /// as tall as its body. Its body then fills it and does not scroll: it
    /// lays out its own scrolling parts.
    pub const fn size(mut self, width: Pixels, height: Pixels) -> Self {
        self.size = Some((width, height));
        self
    }

    /// Takes files dropped from the system anywhere in the window while it
    /// is open, on the dialog or on the dimmed window around it, which then
    /// never reach what the dialog covers.
    pub fn on_external_drop(
        mut self,
        handler: impl Fn(&ExternalPaths, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_drop = Some(Rc::new(handler));
        self
    }

    /// Adds an action to the row at the bottom right, as the web's
    /// `data-catchlight-dialog-actions`.
    pub fn footer(mut self, action: impl IntoElement) -> Self {
        self.footer.push(action.into_any_element());
        self
    }

    /// What takes the focus as it opens, as a field to type in, in place
    /// of the dialog itself. The focus goes back where it was as it closes.
    pub fn initial_focus(mut self, focus: &FocusHandle) -> Self {
        self.initial_focus = Some(focus.clone());
        self
    }

    /// Quiet text beside the title, cut short rather than pushing what is
    /// right of it.
    pub fn subtitle(mut self, subtitle: impl Into<SharedString>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Something left of the title, as a back arrow.
    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }

    /// Something centred in the title bar whatever the title's width, as a
    /// step indicator.
    pub fn header_center(mut self, element: impl IntoElement) -> Self {
        self.center = Some(element.into_any_element());
        self
    }

    /// Adds something to the title bar's right, before the close button.
    pub fn header_action(mut self, element: impl IntoElement) -> Self {
        self.actions.push(element.into_any_element());
        self
    }

    /// Escape asks this rather than [`Modal::on_close`], as to step back
    /// inside the dialog before closing it.
    pub fn on_escape(
        mut self,
        handler: impl Fn(&DismissEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_escape = Some(Rc::new(handler));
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
/// goes. While it is open, a focus that leaves it for nothing, as a field
/// committing on Enter or a control going away, falls back to it, so its
/// keys, as Escape, still reach it.
pub struct Held {
    focus: FocusHandle,
    _fallback: Subscription,
}

impl Held {
    /// Takes the focus for `target`, or for its own handle without one,
    /// in the frame the overlay first draws, and gives it back to what had
    /// it when this state is released.
    pub fn taking(
        target: Option<FocusHandle>,
    ) -> impl FnOnce(&mut Window, &mut Context<Self>) -> Self {
        move |window, cx| Self::new(target, window, cx)
    }

    fn new(target: Option<FocusHandle>, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        // Made as the overlay first renders, so focusing now has the field
        // drawn focused in this very frame and keys typed straight after
        // the opening click land in it. Deferred, the focus would arrive a
        // frame late and keys in between would go to what had it before.
        window.focus(&target.unwrap_or_else(|| focus.clone()), cx);
        let own = focus.clone();
        let fallback = cx.on_focus_out(&focus, window, move |_, _, window, cx| {
            let lost = window
                .focused(cx)
                .is_none_or(|focused| !focused.is_rendered(window));
            if lost {
                window.focus(&own, cx);
            }
        });
        Self {
            focus,
            _fallback: fallback,
        }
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
        let held = window.use_keyed_state(self.id.clone(), cx, Held::taking(self.initial_focus));
        let focus = held.read(cx).focus();
        let viewport = window.viewport_size();
        let width = self
            .size
            .map_or_else(|| px(if self.wide { 720.0 } else { 480.0 }), |(w, _)| w)
            .min(viewport.width - px(32.0));
        let max_height = self
            .size
            .map_or_else(|| px(720.0), |(_, h)| h)
            .min(viewport.height - px(64.0));
        let close = self.on_close.unwrap_or_else(|| Rc::new(|_, _, _| {}));
        let escaped = self.on_escape.unwrap_or_else(|| close.clone());
        let (clicked, outside) = (close.clone(), close);

        let title = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            .children(self.leading)
            .child(
                div()
                    .flex_none()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(relative(1.5))
                    .text_color(t.text)
                    .child(self.title),
            )
            .children(self.subtitle.map(|subtitle| {
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(t.font_size)
                    .text_color(t.text_dim)
                    .child(subtitle)
            }));
        let right = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .children(self.actions)
            .child(
                IconButton::new("close", Icon::Close, "Close dialog")
                    .on_click(move |_, window, cx| clicked(&DismissEvent, window, cx)),
            );
        // With something in the middle, both sides take equal shares, so
        // the middle stays centred whatever the title's width.
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .py(px(16.0))
            .px(px(20.0))
            .border_b_1()
            .border_color(t.border);
        let header = match self.center {
            Some(center) => header
                .child(title.flex_1().flex_basis(px(0.0)))
                .child(div().flex_none().child(center))
                .child(right.flex_1().flex_basis(px(0.0))),
            None => header.child(title).child(right.flex_none()),
        };
        let actions = !self.footer.is_empty();
        let fills = self.size.is_some();
        let body = div()
            .flex()
            .flex_col()
            .when(fills, |body| body.flex_1().min_h_0())
            .px(px(20.0))
            .pt(px(20.0))
            .pb(if actions { px(0.0) } else { px(20.0) })
            .text_size(t.font_size)
            .text_color(t.text)
            .children(self.body);
        // The actions stay in view below the body, which scrolls when the
        // dialog meets its greatest height.
        let footer = actions.then(|| {
            div()
                .flex()
                .flex_none()
                .justify_end()
                .gap(px(8.0))
                .px(px(20.0))
                .pt(px(24.0))
                .pb(px(20.0))
                .children(self.footer)
        });
        let body = if fills {
            body.into_any_element()
        } else {
            ScrollArea::new("body")
                .flex_shrink(1.0)
                .child(body)
                .into_any_element()
        };
        let dialog = div()
            .id("dialog")
            .flex()
            .flex_col()
            .w(width)
            .max_h(max_height)
            .when(fills, |dialog| dialog.h(max_height))
            .rounded(t.radius_large)
            .border_1()
            .border_color(t.border_strong)
            .bg(t.mantle)
            .shadow(shadow())
            .overflow_hidden()
            .track_focus(&focus)
            .key_context(OVERLAY)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    escaped(&DismissEvent, window, cx);
                    cx.stop_propagation();
                }
            })
            .child(header)
            .child(body)
            .children(footer)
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
            .when_some(self.on_drop, |backdrop, dropped| {
                backdrop.on_drop(move |paths: &ExternalPaths, window, cx| {
                    cx.stop_propagation();
                    dropped(paths, window, cx);
                })
            })
            .child(dialog);
        cover(window, DIALOG_PRIORITY, backdrop)
    }
}
