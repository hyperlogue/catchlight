//! A step indicator: numbered steps joined by lines, as a wizard's.

use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::basics::Icon;
use crate::common::{DISABLED_OPACITY, ValueHandler, into_element};
use crate::overlays::tooltip;
use crate::theme::TOKENS;

into_element!(Steps);

/// One step of [`Steps`].
#[must_use]
#[derive(Debug, Clone)]
pub struct Step {
    value: SharedString,
    number: SharedString,
    label: SharedString,
    current: bool,
    done: bool,
    disabled: bool,
    tooltip: Option<SharedString>,
}

impl Step {
    pub fn new(
        value: impl Into<SharedString>,
        number: impl Into<SharedString>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            value: value.into(),
            number: number.into(),
            label: label.into(),
            current: false,
            done: false,
            disabled: false,
            tooltip: None,
        }
    }

    /// The step shown now.
    pub const fn current(mut self, current: bool) -> Self {
        self.current = current;
        self
    }

    /// Finished: a tick in place of its number.
    pub const fn done(mut self, done: bool) -> Self {
        self.done = done;
        self
    }

    /// Greyed and not clickable, as a step that cannot be reached yet.
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Shown on hover, as why it is off.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }
}

/// Steps in a row, joined by lines. An enabled step that is not the
/// current one is clickable; the handler hears its value, and the owner
/// keeps which step is current.
#[must_use]
pub struct Steps {
    id: ElementId,
    steps: Vec<Step>,
    on_select: Option<ValueHandler<SharedString>>,
}

impl Steps {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            steps: Vec::new(),
            on_select: None,
        }
    }

    pub fn step(mut self, step: Step) -> Self {
        self.steps.push(step);
        self
    }

    pub fn on_select(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for Steps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Steps")
            .field("id", &self.id)
            .field("steps", &self.steps)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for Steps {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let mut drawn = div().id(self.id.clone()).flex().items_center().gap(px(8.0));
        let count = self.steps.len();
        for (index, step) in self.steps.into_iter().enumerate() {
            let mark = div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(20.0))
                .rounded_full()
                .text_size(px(11.0))
                .border_1();
            let mark = if step.current {
                mark.bg(t.accent)
                    .border_color(t.accent)
                    .text_color(t.on_accent)
            } else if step.done {
                mark.bg(t.accent_soft)
                    .border_color(t.accent)
                    .text_color(t.accent)
            } else {
                mark.border_color(t.border_strong)
                    .text_color(t.text_secondary)
            };
            let mark = if step.done {
                let tick = if step.current { t.on_accent } else { t.accent };
                mark.child(Icon::Check.sized(px(11.0)).text_color(tick))
            } else {
                mark.child(step.number.clone())
            };
            let clickable = !step.disabled && !step.current && self.on_select.is_some();
            let item = div()
                .id(ElementId::Name(
                    format!("{}-{}", self.id, step.value).into(),
                ))
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(4.0))
                .py(px(2.0))
                .rounded(t.radius)
                .text_size(t.font_size)
                .text_color(if step.current {
                    t.text
                } else {
                    t.text_secondary
                })
                .when(step.disabled, |item| item.opacity(DISABLED_OPACITY))
                .child(mark)
                .child(step.label.clone())
                .when_some(step.tooltip.clone(), |item, text| {
                    item.tooltip(tooltip(text))
                })
                .when(clickable, |item| {
                    let handler = self.on_select.clone();
                    let value = step.value.clone();
                    item.cursor_pointer()
                        .hover(|style| style.bg(t.row_hover))
                        .on_click(move |_, window, cx| {
                            if let Some(handler) = &handler {
                                handler(&value, window, cx);
                            }
                        })
                });
            drawn = drawn.child(item);
            if index + 1 < count {
                drawn = drawn.child(div().w(px(28.0)).h(px(1.0)).bg(if step.done {
                    t.accent
                } else {
                    t.border_strong
                }));
            }
        }
        drawn
    }
}
