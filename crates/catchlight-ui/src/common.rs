//! What the control families share: handler shapes, the web's disabled
//! looks and the colours the web mixes from its tokens.

use std::rc::Rc;

use gpui_kit::{App, ClickEvent, ElementId, FocusHandle, Pixels, Rgba, Window, px};

/// What a disabled control's opacity drops to, as the web's
/// `button:disabled`.
pub const DISABLED_OPACITY: f32 = 0.35;
/// What a disabled field's opacity drops to, as the web's
/// `fieldset:disabled`.
pub const DISABLED_FIELD_OPACITY: f32 = 0.6;

pub type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
pub type ValueHandler<T> = Rc<dyn Fn(&T, &mut Window, &mut App)>;

/// What `#[derive(IntoElement)]` writes, which cannot name gpui here.
macro_rules! into_element {
    ($($control:ty),+ $(,)?) => {$(
        impl gpui_kit::IntoElement for $control {
            type Element = gpui_kit::ViewElement<Self>;

            #[track_caller]
            fn into_element(self) -> Self::Element {
                gpui_kit::ViewElement::new(self)
            }
        }
    )+};
}
pub(crate) use into_element;

/// `color` at `alpha`, as the web's `color-mix(in srgb, color N%,
/// transparent)`.
#[must_use]
pub const fn alpha(color: Rgba, alpha: f32) -> Rgba {
    Rgba { a: alpha, ..color }
}

/// `color-mix(in srgb, a N%, b)` with `a`'s share `amount`, both opaque.
#[must_use]
pub fn mix(a: Rgba, amount: f32, b: Rgba) -> Rgba {
    let blend = |x: f32, y: f32| x * amount + y * (1.0 - amount);
    Rgba {
        r: blend(a.r, b.r),
        g: blend(a.g, b.g),
        b: blend(a.b, b.b),
        a: 1.0,
    }
}

/// A focus handle kept while the element with `id` is shown, in the tab
/// order.
pub fn tab_stop(id: &ElementId, window: &mut Window, cx: &mut App) -> FocusHandle {
    let key = ElementId::NamedChild(std::sync::Arc::new(id.clone()), "focus".into());
    window
        .use_keyed_state(key, cx, |_, cx| cx.focus_handle().tab_stop(true))
        .read(cx)
        .clone()
}

/// The sizes a control takes at the two densities: the web's 28 px
/// controls with 13 px text, or the dock rows' 24 px with 11 px text.
#[derive(Debug, Clone, Copy)]
pub struct Density {
    pub height: Pixels,
    pub text: Pixels,
    /// The padding at either end of a button or segment.
    pub inset: Pixels,
    pub icon: Pixels,
}

impl Density {
    pub const fn of(compact: bool) -> Self {
        let t = &crate::theme::TOKENS;
        if compact {
            Self {
                height: t.control_height_compact,
                text: t.font_size_small,
                inset: px(8.0),
                icon: px(13.0),
            }
        } else {
            Self {
                height: t.control_height,
                text: t.font_size,
                inset: px(10.0),
                icon: px(15.0),
            }
        }
    }
}
