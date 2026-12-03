//! What a panel says about itself: a warning box, a folded list of them
//! and a quiet notice.

use std::rc::Rc;

use gpui_kit::{
    App, ClickEvent, ElementId, FontWeight, HighlightStyle, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, RenderOnce, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledText, Transformation, Window, div, px, radians, relative,
};

use super::{Button, Icon};
use crate::common::{ClickHandler, into_element, mix, tab_stop};
use crate::inputs::ring;
use crate::layout::{column, row};
use crate::theme::TOKENS;

into_element!(WarningBox);
into_element!(Notice);
into_element!(WarningList);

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
/// web's `data-catchlight-pair-note` ("Paired with **Blink**"), with an
/// emphasised part after the text when given.
#[must_use]
#[derive(Debug)]
pub struct Notice {
    icon: Option<Icon>,
    text: SharedString,
    emphasis: Option<SharedString>,
}

impl Notice {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            icon: None,
            text: text.into(),
            emphasis: None,
        }
    }

    /// Said after the text in the secondary colour and a medium weight, as
    /// the name in "Paired with **Blink**".
    pub fn emphasis(mut self, emphasis: impl Into<SharedString>) -> Self {
        self.emphasis = Some(emphasis.into());
        self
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
        let text = match self.emphasis {
            Some(emphasis) => {
                let lead = self.text.len() + 1;
                let whole = format!("{} {emphasis}", self.text);
                let end = whole.len();
                StyledText::new(whole)
                    .with_highlights([(
                        lead..end,
                        HighlightStyle {
                            color: Some(t.text_secondary.into()),
                            font_weight: Some(FontWeight::MEDIUM),
                            ..HighlightStyle::default()
                        },
                    )])
                    .into_any_element()
            }
            None => self.text.into_any_element(),
        };
        notice.child(div().min_w_0().child(text))
    }
}

/// Warnings folded under a summary in the warning colour, as the web's
/// `data-catchlight-extension-warnings` atop a panel: the summary, as "3
/// warnings", opens and closes a list of [`WarningBox`]es that scrolls past
/// 120 px. It remembers the person's choice while shown; until they make
/// one it follows [`WarningList::default_open`]. Nothing shows without
/// messages.
#[must_use]
#[derive(Debug)]
pub struct WarningList {
    id: ElementId,
    summary: SharedString,
    messages: Vec<SharedString>,
    default_open: bool,
}

impl WarningList {
    pub fn new(
        id: impl Into<ElementId>,
        summary: impl Into<SharedString>,
        messages: impl IntoIterator<Item = impl Into<SharedString>>,
    ) -> Self {
        Self {
            id: id.into(),
            summary: summary.into(),
            messages: messages.into_iter().map(Into::into).collect(),
            default_open: false,
        }
    }

    /// Whether it shows unfolded before the person opens or closes it.
    pub const fn default_open(mut self, open: bool) -> Self {
        self.default_open = open;
        self
    }
}

impl RenderOnce for WarningList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        if self.messages.is_empty() {
            return div().into_any_element();
        }
        let chosen = window.use_keyed_state(self.id.clone(), cx, |_, _| None::<bool>);
        let open = chosen.read(cx).unwrap_or(self.default_open);
        let focus = tab_stop(&self.id, true, window, cx);
        let chevron = Icon::Chevron.sized(px(12.0)).text_color(t.warn);
        let chevron = if open {
            chevron
                .with_transformation(Transformation::rotate(radians(std::f32::consts::FRAC_PI_2)))
        } else {
            chevron
        };
        let (clicked, keyed) = (chosen.clone(), chosen);
        let summary = row()
            .id(self.id.clone())
            .gap(px(6.0))
            .mb(px(6.0))
            .rounded(t.radius)
            .cursor_pointer()
            .text_size(t.font_size_small)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.warn)
            .track_focus(&focus)
            .focus_visible(|style| style.shadow(ring(TOKENS.accent)))
            .on_click(move |event, _, cx| {
                // Enter and Space act as they go down; gpui's click as
                // they come up would act a second time.
                if event.is_keyboard() {
                    return;
                }
                clicked.update(cx, |chosen, cx| {
                    *chosen = Some(!open);
                    cx.notify();
                });
            })
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    keyed.update(cx, |chosen, cx| {
                        *chosen = Some(!open);
                        cx.notify();
                    });
                    cx.stop_propagation();
                }
            })
            .child(Icon::Warning.sized(px(13.0)).text_color(t.warn))
            .child(self.summary)
            .child(chevron);
        let mut block = column().items_start().child(summary);
        if open {
            let list_id = ElementId::NamedChild(std::sync::Arc::new(self.id), "list".into());
            block = block.child(
                div()
                    .id(list_id)
                    .w_full()
                    .max_h(px(120.0))
                    .overflow_y_scroll()
                    .child(
                        column()
                            .gap(px(6.0))
                            .pb(px(6.0))
                            .children(self.messages.into_iter().map(WarningBox::new)),
                    ),
            );
        }
        block.into_any_element()
    }
}
