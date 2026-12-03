//! A framed pill naming one thing, as the web's node chip.

use std::rc::Rc;

use gpui_kit::{
    App, ClickEvent, ElementId, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, px,
};

use super::Icon;
use crate::common::{ClickHandler, alpha, into_element, tab_stop};
use crate::inputs::ring;
use crate::layout::row;
use crate::overlays::tooltip;
use crate::theme::TOKENS;

into_element!(Chip);

/// A framed pill naming a node, a parameter or another named thing, as
/// the web's `data-catchlight-body-mark-node`. A click handler makes it a
/// button; a remove handler adds a small close button at its end.
/// [`Chip::outlined`] gives the web's name choices instead: a larger pill
/// drawn as an outline.
#[must_use]
pub struct Chip {
    id: ElementId,
    label: SharedString,
    selected: bool,
    outlined: bool,
    tooltip: Option<SharedString>,
    remove_label: Option<SharedString>,
    on_click: Option<ClickHandler>,
    on_remove: Option<ClickHandler>,
}

impl Chip {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            selected: false,
            outlined: false,
            tooltip: None,
            remove_label: None,
            on_click: None,
            on_remove: None,
        }
    }

    /// Framed in the accent, as the selected node's chip.
    pub const fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// An outline on no fill, 24 px tall with 12 px text, as the web's
    /// `data-catchlight-name-choices` offered when naming something.
    pub const fn outlined(mut self, outlined: bool) -> Self {
        self.outlined = outlined;
        self
    }

    /// Shown on hover, as a node's id under its name.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// Adds the close button, whose tooltip is "Remove" and the label
    /// until [`Self::remove_label`] says otherwise.
    pub fn on_remove(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_remove = Some(Rc::new(handler));
        self
    }

    pub fn remove_label(mut self, label: impl Into<SharedString>) -> Self {
        self.remove_label = Some(label.into());
        self
    }
}

impl std::fmt::Debug for Chip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chip")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

/// Runs `handler` on Enter or Space, as a button does.
fn on_press(handler: ClickHandler) -> impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static {
    move |event, window, cx| {
        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
            handler(&ClickEvent::default(), window, cx);
            cx.stop_propagation();
        }
    }
}

/// Runs `handler` on a pointer's click only: [`on_press`] has acted on
/// the keys already, and gpui's click as they come up would act again.
fn pointer_only(handler: ClickHandler) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |event, window, cx| {
        if !event.is_keyboard() {
            handler(event, window, cx);
        }
    }
}

impl RenderOnce for Chip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let named = |part: &str| ElementId::Name(format!("{}-{part}", self.id).into());
        let mut chip = row()
            .id(self.id.clone())
            .flex_none()
            .max_w(px(160.0))
            .gap(px(2.0))
            .rounded_full()
            .border_1()
            .text_color(t.text)
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(self.label.clone()),
            );
        let (height, inset, size) = if self.outlined {
            (px(24.0), px(9.0), px(12.0))
        } else {
            (px(22.0), px(8.0), t.font_size_small)
        };
        chip = chip
            .h(height)
            .pl(inset)
            .pr(if self.on_remove.is_some() {
                px(3.0)
            } else {
                inset
            })
            .text_size(size);
        chip = match (self.selected, self.outlined) {
            (true, _) => chip.bg(t.accent_soft).border_color(t.accent),
            (false, false) => chip.bg(t.surface).border_color(alpha(t.surface, 0.0)),
            (false, true) => chip
                .bg(alpha(t.surface, 0.0))
                .border_color(t.border_strong)
                .text_color(t.text_secondary),
        };
        if let Some(text) = self.tooltip {
            chip = chip.tooltip(tooltip(text));
        }
        if let Some(handler) = self.on_click {
            let focus = tab_stop(&self.id, true, window, cx);
            // An unchosen outlined chip has no fill for the ring to sit on.
            let transparent = self.outlined && !self.selected;
            chip = chip
                .cursor_pointer()
                .track_focus(&focus)
                .focus_visible(move |style| {
                    if transparent {
                        crate::inputs::surface_ring(style)
                    } else {
                        style.shadow(ring(TOKENS.accent))
                    }
                })
                .on_key_down(on_press(handler.clone()))
                .on_click(pointer_only(handler));
            if !self.selected {
                chip = chip.hover(|style| style.bg(TOKENS.surface_raised));
            }
        }
        if let Some(handler) = self.on_remove {
            let id = named("remove");
            let focus = tab_stop(&id, true, window, cx);
            let label = self
                .remove_label
                .unwrap_or_else(|| format!("Remove {}", self.label).into());
            chip = chip.child(
                div()
                    .id(id)
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .rounded_full()
                    .border_1()
                    .border_color(alpha(t.accent, 0.0))
                    .cursor_pointer()
                    .text_color(t.text_dim)
                    .hover(|style| style.bg(TOKENS.surface_active).text_color(TOKENS.text))
                    .track_focus(&focus)
                    // A ring's spread would fill so small a circle.
                    .focus_visible(|style| style.border_color(TOKENS.accent))
                    .tooltip(tooltip(label))
                    .on_key_down(on_press(handler.clone()))
                    .on_click(move |event, window, cx| {
                        // The chip's own click would select what is removed.
                        cx.stop_propagation();
                        if !event.is_keyboard() {
                            handler(event, window, cx);
                        }
                    })
                    .child(Icon::Close.sized(px(10.0))),
            );
        }
        chip
    }
}
