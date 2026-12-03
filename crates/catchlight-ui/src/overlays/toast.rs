//! Toasts: a notice that hides itself, or an error that stays.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::{
    App, Context, DismissEvent, ElementId, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, SharedString, Styled as _, Task, Window, div, px,
};

use super::dialog::cover;
use super::popup::{TOAST_PRIORITY, shadow};
use crate::basics::{Icon, IconButton};
use crate::common::{ValueHandler, alpha, into_element, mix};
use crate::theme::TOKENS;

into_element!(Toast);

/// How long a notice shows, as the web's.
pub const NOTICE_TIME: Duration = Duration::from_millis(4500);

/// A message at the bottom centre of the window, above everything else,
/// dialogs included, as the web's `data-catchlight-toast`. Render it while
/// it shows. Its close button asks the owner to dismiss it; a notice asks
/// by itself after 4.5 s, an error stays until dismissed.
#[must_use]
pub struct Toast {
    id: ElementId,
    message: SharedString,
    error: bool,
    on_dismiss: Option<ValueHandler<DismissEvent>>,
}

impl Toast {
    /// Something that went right, as "Saved lan.clm".
    pub fn notice(id: impl Into<ElementId>, message: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            message: message.into(),
            error: false,
            on_dismiss: None,
        }
    }

    /// Something that went wrong, which stays until dismissed.
    pub fn error(id: impl Into<ElementId>, message: impl Into<SharedString>) -> Self {
        Self {
            error: true,
            ..Self::notice(id, message)
        }
    }

    pub fn on_dismiss(
        mut self,
        handler: impl Fn(&DismissEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for Toast {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Toast")
            .field("id", &self.id)
            .field("message", &self.message)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

/// A notice's timer, kept while one message shows.
struct Timer {
    dismiss: Rc<RefCell<Option<ValueHandler<DismissEvent>>>>,
    _task: Task<()>,
}

impl Timer {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dismiss: Rc<RefCell<Option<ValueHandler<DismissEvent>>>> = Rc::default();
        let later = dismiss.clone();
        let task = cx.spawn_in(window, async move |_, cx| {
            cx.background_executor().timer(NOTICE_TIME).await;
            let handler = later.borrow().clone();
            if let Some(handler) = handler {
                cx.update(|window, cx| handler(&DismissEvent, window, cx))
                    .ok();
            }
        });
        Self {
            dismiss,
            _task: task,
        }
    }
}

impl RenderOnce for Toast {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let dismiss = self.on_dismiss.unwrap_or_else(|| Rc::new(|_, _, _| {}));
        if !self.error {
            // Keyed by the message too, so a new notice starts a new timer.
            let key =
                ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), self.message.clone());
            let timer = window.use_keyed_state(key, cx, Timer::new);
            *timer.read(cx).dismiss.borrow_mut() = Some(dismiss.clone());
        }
        let (border, icon, color) = if self.error {
            (alpha(t.danger, 0.4), Icon::Warning, t.danger)
        } else {
            (mix(t.accent, 0.3, t.border_strong), Icon::Check, t.accent)
        };
        let toast = div()
            .id(self.id)
            .flex()
            .items_center()
            .gap(px(10.0))
            .min_w(px(240.0))
            .max_w(px(600.0).min(window.viewport_size().width - px(32.0)))
            .py(px(8.0))
            .px(px(10.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(border)
            .bg(t.surface)
            .shadow(shadow())
            .text_size(t.font_size)
            .text_color(t.text)
            .occlude()
            .child(icon.sized(px(18.0)).text_color(color))
            .child(div().flex_1().min_w_0().child(self.message))
            .child(
                IconButton::new("dismiss", Icon::Close, "Dismiss notification")
                    .on_click(move |_, window, cx| dismiss(&DismissEvent, window, cx)),
            );
        cover(
            window,
            TOAST_PRIORITY,
            div()
                .size_full()
                .flex()
                .flex_col()
                .justify_end()
                .items_center()
                .pb(px(46.0))
                .child(toast),
        )
    }
}
