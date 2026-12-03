//! What a panel says about itself: a warning box and a quiet notice.

use std::rc::Rc;

use gpui_kit::{
    App, ClickEvent, ElementId, FontWeight, IntoElement, ParentElement as _, RenderOnce,
    SharedString, Styled as _, Window, div, px, relative,
};

use super::{Button, Icon};
use crate::common::{ClickHandler, into_element, mix};
use crate::layout::{column, row};
use crate::theme::TOKENS;

into_element!(WarningBox);
into_element!(Notice);

/// Something to put right, with the warning icon, as the web's
/// `data-catchlight-warning` box; a title and an action may join the text,
/// as the mesh editor's "The model changed" box with its reload button.
#[must_use]
pub struct WarningBox {
    text: SharedString,
    title: Option<SharedString>,
    action: Option<(ElementId, SharedString, ClickHandler)>,
}

impl WarningBox {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            title: None,
            action: None,
        }
    }

    /// A bold line above the text.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// A button under the text that puts it right.
    pub fn action(
        mut self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.action = Some((id.into(), label.into(), Rc::new(handler)));
        self
    }
}

impl std::fmt::Debug for WarningBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WarningBox")
            .field("text", &self.text)
            .field("title", &self.title)
            .field(
                "action",
                &self.action.as_ref().map(|(id, label, _)| (id, label)),
            )
            .finish()
    }
}

impl RenderOnce for WarningBox {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let mut body = column().flex_1().min_w_0().items_start();
        if let Some(title) = self.title {
            body = body.child(div().font_weight(FontWeight::BOLD).child(title));
        }
        body = body.child(self.text);
        if let Some((id, label, handler)) = self.action {
            body = body.child(
                div().mt(px(6.0)).child(
                    Button::new(id, label)
                        .compact(true)
                        .on_click(move |event, window, cx| handler(event, window, cx)),
                ),
            );
        }
        row()
            .items_start()
            .gap(px(5.0))
            .py(px(8.0))
            .px(px(10.0))
            .rounded(t.radius)
            .border_l(px(3.0))
            .border_color(t.warn)
            .bg(mix(t.warn, 0.1, t.mantle))
            .text_size(px(12.0))
            .line_height(relative(1.7))
            .text_color(t.warn)
            // The icon sits on the first line's middle.
            .child(Icon::Warning.sized(px(14.0)).text_color(t.warn).mt(px(3.0)))
            .child(body)
    }
}

/// A quiet line beside a control, an icon then 11 px dim text, as the
/// web's `data-catchlight-pair-note` ("Paired with Blink").
#[must_use]
#[derive(Debug)]
pub struct Notice {
    icon: Option<Icon>,
    text: SharedString,
}

impl Notice {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            icon: None,
            text: text.into(),
        }
    }

    pub const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
}

impl RenderOnce for Notice {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let mut notice = row()
            .gap(px(7.0))
            .text_size(t.font_size_small)
            .text_color(t.text_dim);
        if let Some(icon) = self.icon {
            notice = notice.child(icon.sized(px(13.0)).text_color(t.text_dim));
        }
        notice.child(div().min_w_0().child(self.text))
    }
}
