//! A segmented control: one choice of several, side by side.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button as KitButton, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Selectable as _};
use gpui_kit::{
    App, BoxShadow, ElementId, FocusHandle, Hsla, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div, point,
    px, rgba,
};

use crate::basics::Icon;
use crate::common::{DISABLED_OPACITY, Density, ValueHandler, alpha, into_element, tab_stop};
use crate::theme::TOKENS;

into_element!(Segmented);

/// One choice of a [`Segmented`] control.
#[must_use]
#[derive(Debug, Clone)]
pub struct Segment {
    value: SharedString,
    label: SharedString,
    icon: Option<Icon>,
    disabled: bool,
}

impl Segment {
    pub fn new(value: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            icon: None,
            disabled: false,
        }
    }

    pub const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// One choice of several in a floating island, as the web's workspace
/// modes. Left and right arrows move to the next enabled choice and pick
/// it. Its owner keeps the choice; the handler hears the one asked for.
#[must_use]
pub struct Segmented {
    id: ElementId,
    segments: Vec<Segment>,
    selected: Option<SharedString>,
    compact: bool,
    on_change: Option<ValueHandler<SharedString>>,
}

impl Segmented {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            segments: Vec::new(),
            selected: None,
            compact: false,
            on_change: None,
        }
    }

    /// The dock rows' denser size: 24 px tall with 11 px text.
    pub const fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    pub fn segment(mut self, segment: Segment) -> Self {
        self.segments.push(segment);
        self
    }

    pub fn selected(mut self, value: impl Into<SharedString>) -> Self {
        self.selected = Some(value.into());
        self
    }

    pub fn on_change(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for Segmented {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Segmented")
            .field("id", &self.id)
            .field("segments", &self.segments)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

/// The next enabled choice from `from`, going round, as the web's arrow
/// keys find it; `None` if no other is enabled.
pub fn next_enabled(from: usize, enabled: &[bool], forward: bool) -> Option<usize> {
    let count = enabled.len();
    (1..count)
        .map(|step| {
            if forward {
                (from + step) % count
            } else {
                (from + count - step % count) % count
            }
        })
        .find(|&index| enabled[index])
}

/// The web's `--cl-island-shadow`: `0 6px 18px #0006, 0 1px 2px #0006`.
fn island_shadow() -> Vec<BoxShadow> {
    let shade = |y: f32, blur: f32| BoxShadow {
        color: Hsla::from(rgba(0x0000_0066)),
        offset: point(px(0.0), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.0),
        inset: false,
    };
    vec![shade(6.0, 18.0), shade(1.0, 2.0)]
}

impl RenderOnce for Segmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let density = Density::of(self.compact);
        // The web's segments set 12 px text; compact ones take the dock's.
        let label_size = if self.compact { density.text } else { px(12.0) };
        let focus: Rc<[FocusHandle]> = self
            .segments
            .iter()
            .map(|segment| {
                let id = ElementId::NamedChild(Arc::new(self.id.clone()), segment.value.clone());
                tab_stop(&id, !segment.disabled, window, cx)
            })
            .collect();
        let enabled: Rc<[bool]> = self.segments.iter().map(|s| !s.disabled).collect();
        let values: Rc<[SharedString]> = self.segments.iter().map(|s| s.value.clone()).collect();
        let segments = self
            .segments
            .into_iter()
            .enumerate()
            .map(|(index, segment)| {
                let pressed = self.selected.as_ref() == Some(&segment.value);
                let (bg, fg) = if pressed {
                    (t.surface_active, t.text)
                } else {
                    (alpha(t.surface, 0.0), t.text_secondary)
                };
                let mut button = KitButton::new(ElementId::Name(segment.value.clone()))
                    .accessibility_label(segment.label.clone())
                    .custom(
                        ButtonCustomVariant::new(cx)
                            .foreground(t.text.into())
                            .hover(t.surface_raised.into())
                            .active(t.surface_active.into()),
                    )
                    .track_focus(&focus[index])
                    .selected(pressed)
                    .disabled(segment.disabled)
                    .h(density.height)
                    .px(density.inset)
                    .gap(px(6.0))
                    .rounded(t.radius)
                    .bg(bg)
                    .text_color(fg);
                if let Some(icon) = segment.icon {
                    button = button.child(icon.sized(density.icon.min(px(14.0))).text_color(fg));
                }
                button = button.child(div().text_size(label_size).child(segment.label));
                if segment.disabled {
                    return button.opacity(DISABLED_OPACITY);
                }
                if let Some(handler) = self.on_change.clone() {
                    let value = segment.value;
                    let (keyed, enabled, values) =
                        (handler.clone(), enabled.clone(), values.clone());
                    let focus = focus.clone();
                    let clicked = focus[index].clone();
                    button = button
                        .on_click(move |_, window, cx| {
                            window.focus(&clicked, cx);
                            handler(&value, window, cx);
                        })
                        .on_key_down(move |event: &KeyDownEvent, window, cx| {
                            let forward = match event.keystroke.key.as_str() {
                                "right" => true,
                                "left" => false,
                                _ => return,
                            };
                            cx.stop_propagation();
                            if let Some(next) = next_enabled(index, &enabled, forward) {
                                window.focus(&focus[next], cx);
                                keyed(&values[next], window, cx);
                            }
                        });
                }
                button
            });
        // The outer row keeps the island its own width in a column.
        let island = div()
            .id(self.id)
            .flex()
            .flex_none()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(9.0))
            .border_1()
            .border_color(t.border_strong)
            .bg(alpha(t.surface, 0.86))
            .shadow(island_shadow())
            .children(segments);
        div().flex().child(island)
    }
}

#[cfg(test)]
mod tests {
    use super::next_enabled;

    #[test]
    fn arrows_skip_disabled_choices_and_go_round() {
        let enabled = [true, false, true];
        assert_eq!(next_enabled(0, &enabled, true), Some(2));
        assert_eq!(next_enabled(2, &enabled, true), Some(0));
        assert_eq!(next_enabled(0, &enabled, false), Some(2));
        assert_eq!(next_enabled(0, &[true, false, false], true), None);
    }
}
