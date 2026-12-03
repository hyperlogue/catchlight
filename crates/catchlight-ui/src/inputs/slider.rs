//! A slider over a range.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
    App, AppContext as _, Bounds, ElementId, Empty, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, ParentElement as _, Pixels, RenderOnce,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, relative,
};

use super::choice::tab_stop;
use super::field::ring;
use crate::common::{ValueHandler, alpha, into_element};
use crate::overlays::Measured;
use crate::theme::TOKENS;

into_element!(Slider);

/// A value on a range, as the web's range input. Its owner keeps the value:
/// `on_change` hears each value while the thumb is dragged or a key moves
/// it, and `on_commit` hears the value once on release.
#[must_use]
pub struct Slider {
    id: ElementId,
    value: f64,
    min: f64,
    max: f64,
    step: Option<f64>,
    disabled: bool,
    on_change: Option<ValueHandler<f64>>,
    on_commit: Option<ValueHandler<f64>>,
}

impl Slider {
    pub fn new(id: impl Into<ElementId>, value: f64, min: f64, max: f64) -> Self {
        Self {
            id: id.into(),
            value,
            min,
            max,
            step: None,
            disabled: false,
            on_change: None,
            on_commit: None,
        }
    }

    /// Snaps values to multiples of `step` from the minimum.
    pub const fn step(mut self, step: f64) -> Self {
        self.step = Some(step);
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(&f64, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }

    pub fn on_commit(mut self, handler: impl Fn(&f64, &mut Window, &mut App) + 'static) -> Self {
        self.on_commit = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for Slider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slider")
            .field("id", &self.id)
            .field("value", &self.value)
            .field("min", &self.min)
            .field("max", &self.max)
            .field("step", &self.step)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

/// The value at `fraction` of the way along `min..=max`, snapped to `step`.
pub fn value_at(fraction: f64, min: f64, max: f64, step: Option<f64>) -> f64 {
    let raw = min + fraction.clamp(0.0, 1.0) * (max - min);
    snap(raw, min, max, step)
}

/// `value` on a step from `min`, inside the range.
pub fn snap(value: f64, min: f64, max: f64, step: Option<f64>) -> f64 {
    let snapped = match step {
        Some(step) if step > 0.0 => min + ((value - min) / step).round() * step,
        _ => value,
    };
    snapped.clamp(min.min(max), max.max(min))
}

/// How far a key moves the value: one step, or a hundredth of the range.
pub fn key_step(min: f64, max: f64, step: Option<f64>) -> f64 {
    step.filter(|step| *step > 0.0)
        .unwrap_or_else(|| (max - min).abs() / 100.0)
}

/// The fraction of the way along `bounds` that `x` lies, for a thumb `inset`
/// from each end.
fn fraction(bounds: Bounds<Pixels>, x: Pixels, inset: Pixels) -> f64 {
    let width = f64::from(f32::from(bounds.size.width - inset * 2.0));
    if width <= 0.0 {
        return 0.0;
    }
    f64::from(f32::from(x - bounds.origin.x - inset)) / width
}

/// What a drag of a slider carries: which slider, since every slider
/// hears every drag of this type.
struct Dragged(ElementId);

/// A press on the slider, kept while it lasts.
#[derive(Default)]
struct Grip {
    pressed: bool,
    /// The value last reported while pressed.
    last: Option<f64>,
}

/// The thumb's radius, which the track leaves at each end.
const THUMB: f32 = 6.0;

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let (min, max, step) = (self.min, self.max, self.step);
        let span = max - min;
        let at = if span == 0.0 {
            0.0
        } else {
            ((self.value - min) / span).clamp(0.0, 1.0)
        };
        let held = self.disabled;
        let (track, thumb, thumb_size) = if held {
            (px(1.0), t.text_dim, px(8.0))
        } else {
            (px(3.0), t.accent, px(12.0))
        };
        let track_color = if held {
            t.border_strong
        } else {
            t.surface_active
        };
        let focus = tab_stop(&self.id, window, cx);
        let focused = focus.is_focused(window) && !held;
        let mut knob = div()
            .absolute()
            .top(px(12.0) - thumb_size / 2.0)
            .left(relative(at as f32))
            .ml(px(THUMB) - thumb_size / 2.0 + px(-(THUMB) * 2.0 * at as f32))
            .size(thumb_size)
            .rounded_full()
            .bg(thumb);
        if !held {
            knob = knob.shadow(if focused {
                ring(t.accent)
            } else {
                ring(alpha(t.accent, 0.086))
            });
        }
        let id = self.id;
        let mut slider = div()
            .id(id.clone())
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(24.0))
            .child(
                div()
                    .absolute()
                    .top(px(12.0) - track / 2.0)
                    .left_0()
                    .right_0()
                    .h(track)
                    .rounded(px(3.0))
                    .bg(track_color),
            )
            .child(knob);
        if held {
            return slider;
        }
        let grip = window.use_keyed_state(
            ElementId::NamedChild(Arc::new(id.clone()), "grip".into()),
            cx,
            |_, _| Grip::default(),
        );
        let measured = Measured::default();
        slider = slider.child(measured.probe());
        let value = self.value;
        let change = self.on_change;
        let commit = self.on_commit;
        let move_to = {
            let grip = grip.clone();
            let change = change.clone();
            move |next: f64, window: &mut Window, cx: &mut App| {
                let moved = grip.update(cx, |grip, _| {
                    let moved = grip.last != Some(next);
                    grip.last = Some(next);
                    moved
                });
                if moved && let Some(handler) = &change {
                    handler(&next, window, cx);
                }
            }
        };
        let move_to = Rc::new(move_to);
        let release = {
            let grip = grip.clone();
            let commit = commit.clone();
            move |window: &mut Window, cx: &mut App| {
                let last = grip.update(cx, |grip, _| {
                    let last = grip.pressed.then_some(grip.last).flatten();
                    grip.pressed = false;
                    last
                });
                if let (Some(last), Some(handler)) = (last, &commit) {
                    handler(&last, window, cx);
                }
            }
        };
        let release = Rc::new(release);
        let (pressed, dragged) = (move_to.clone(), move_to.clone());
        let (up, up_out) = (release.clone(), release);
        let pressed_grip = grip;
        let dragged_id = id.clone();
        slider = slider
            .track_focus(&focus)
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                move |event: &MouseDownEvent, window, cx| {
                    window.focus(&focus, cx);
                    pressed_grip.update(cx, |grip, _| {
                        grip.pressed = true;
                        grip.last = Some(value);
                    });
                    if let Some(bounds) = measured.get() {
                        let next = value_at(
                            fraction(bounds, event.position.x, px(THUMB)),
                            min,
                            max,
                            step,
                        );
                        pressed(next, window, cx);
                    }
                },
            )
            .on_drag(Dragged(id), |_, _, _, cx| cx.new(|_| Empty))
            .on_drag_move::<Dragged>(move |event, window, cx| {
                if event.drag(cx).0 != dragged_id {
                    return;
                }
                let next = value_at(
                    fraction(event.bounds, event.event.position.x, px(THUMB)),
                    min,
                    max,
                    step,
                );
                dragged(next, window, cx);
            })
            .on_mouse_up(MouseButton::Left, move |_, window, cx| up(window, cx))
            .on_mouse_up_out(MouseButton::Left, move |_, window, cx| up_out(window, cx))
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let moved = key_step(min, max, step);
                let next = match event.keystroke.key.as_str() {
                    "left" | "down" => value - moved,
                    "right" | "up" => value + moved,
                    "home" => min,
                    "end" => max,
                    _ => return,
                };
                let next = snap(next, min, max, step);
                cx.stop_propagation();
                if next != value {
                    if let Some(handler) = &change {
                        handler(&next, window, cx);
                    }
                    if let Some(handler) = &commit {
                        handler(&next, window, cx);
                    }
                }
            });
        slider
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_map_to_values_on_the_step() {
        assert_eq!(value_at(0.5, 0.0, 10.0, None), 5.0);
        assert_eq!(value_at(-1.0, 0.0, 10.0, None), 0.0);
        assert_eq!(value_at(2.0, 0.0, 10.0, None), 10.0);
        assert_eq!(value_at(0.33, -1.0, 1.0, Some(0.5)), -0.5);
        assert_eq!(value_at(0.99, 0.0, 10.0, Some(3.0)), 9.0);
    }

    #[test]
    fn keys_move_one_step_or_a_hundredth() {
        assert_eq!(key_step(0.0, 10.0, Some(2.0)), 2.0);
        assert!((key_step(-30.0, 30.0, None) - 0.6).abs() < 1e-9);
    }
}
