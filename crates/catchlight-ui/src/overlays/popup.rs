//! Popups anchored to a control: where they go, and the web menu's look.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    Anchor, App, Bounds, BoxShadow, Deferred, Div, Hsla, IntoElement, ParentElement as _, Pixels,
    Rgba, Styled as _, Window, anchored, canvas, deferred, div, point, px, rgba,
};

use crate::theme::TOKENS;

/// Draw order among deferred overlays: dialogs, then popups (a menu in a
/// dialog opens over it), then toasts over both.
pub const DIALOG_PRIORITY: usize = 10;
pub const POPUP_PRIORITY: usize = 20;
pub const TOAST_PRIORITY: usize = 30;

/// Where an element was last drawn, measured as it is prepainted.
#[derive(Clone, Default)]
pub struct Measured(Rc<Cell<Option<Bounds<Pixels>>>>);

impl Measured {
    /// An invisible element covering its parent, which must be `relative`,
    /// that records the parent's bounds.
    pub fn probe(&self) -> impl IntoElement + use<> {
        let measured = self.clone();
        canvas(
            move |bounds, _: &mut Window, _: &mut App| measured.0.set(Some(bounds)),
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    pub fn get(&self) -> Option<Bounds<Pixels>> {
        self.0.get()
    }
}

impl std::fmt::Debug for Measured {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Measured").field(&self.0.get()).finish()
    }
}

/// `content` drawn above everything else with its top-left corner 5 px
/// below `target`'s bottom-left, flipped above it where the window has no
/// room below.
pub fn popup(target: Bounds<Pixels>, content: impl IntoElement) -> Deferred {
    deferred(
        anchored()
            .attach(target, Anchor::BottomLeft)
            .offset(point(px(0.0), px(5.0)))
            .snap_to_window_with_margin(px(8.0))
            .child(crate::viewport::covering())
            .child(content),
    )
    .with_priority(POPUP_PRIORITY)
}

/// The web's `--cl-shadow`: `0 16px 64px #0008, 0 1px 4px #0006`.
pub fn shadow() -> Vec<BoxShadow> {
    let shade = |color: Rgba, y: f32, blur: f32| BoxShadow {
        color: Hsla::from(color),
        offset: point(px(0.0), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.0),
        inset: false,
    };
    vec![
        shade(rgba(0x0000_0088), 16.0, 64.0),
        shade(rgba(0x0000_0066), 1.0, 4.0),
    ]
}

/// The web menu's box: the surface, a strong border, 9 px corners.
pub fn panel() -> Div {
    let t = &TOKENS;
    div()
        .flex()
        .flex_col()
        .p(px(4.0))
        .rounded(px(9.0))
        .border_1()
        .border_color(t.border_strong)
        .bg(t.surface)
        .shadow(shadow())
}

/// An item in a menu panel, as the web's menu buttons: 28 px, 12 px text,
/// the raised surface under the pointer or the keyboard.
pub fn item(
    id: impl Into<gpui_kit::ElementId>,
    highlighted: bool,
    disabled: bool,
) -> gpui_kit::Stateful<Div> {
    use gpui_kit::InteractiveElement as _;
    let t = &TOKENS;
    let mut item = div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(7.0))
        .w_full()
        .min_h(t.control_height)
        .px(px(8.0))
        .py(px(4.0))
        .rounded(t.radius)
        .text_size(px(12.0))
        .text_color(t.text);
    if disabled {
        item = item.opacity(crate::common::DISABLED_OPACITY);
    } else if highlighted {
        item = item.bg(t.surface_raised);
    } else {
        item = item.hover(|style| style.bg(TOKENS.surface_raised));
    }
    item
}
