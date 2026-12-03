//! What the views of the Controls, Expressions, Animations and Model panels
//! share: the folded extension warnings, warning marks and boxes, the
//! unreadable-extension notice, small text in the dock's roles, and a grid
//! whose column count follows its width.
//!
//! Parts marked "composed here" are built from library parts and gpui
//! styling for want of a library control; they belong in `catchlight-ui`.

use std::cell::Cell;
use std::rc::Rc;

use catchlight_editor_workbench::panels::official::{EmptyState, ExtensionWarnings, Unread};
use catchlight_ui::gpui::{
    AnyElement, App, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Rgba, SharedString, StatefulInteractiveElement as _, Styled as _,
    WeakEntity, Window, canvas, div, px, relative, rgba,
};
use catchlight_ui::{Icon, Label, TOKENS, column, row, tooltip};

use crate::controls::icon;

/// `color` at `alpha`, as the web's `color-mix(in srgb, color N%,
/// transparent)`.
pub const fn alpha(color: Rgba, alpha: f32) -> Rgba {
    Rgba { a: alpha, ..color }
}

/// The web's row hover, `#ffffff05`.
pub fn hover_tint() -> Rgba {
    rgba(0xffff_ff05)
}

/// An element id from text.
pub fn id(text: impl Into<String>) -> ElementId {
    ElementId::Name(SharedString::from(text.into()))
}

/// Text at 11 px in `color`, as the dock's counts, values and hints.
pub fn small(text: impl Into<SharedString>, color: Rgba) -> Div {
    div()
        .text_size(px(11.0))
        .text_color(color)
        .child(text.into())
}

/// A group heading in the dock: 11 px, semibold, dim, as the web's
/// control-group and zone `h3`. Composed here: `Label::heading` is the
/// inspector's uppercase heading.
pub fn subheading(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(TOKENS.text_dim)
        .child(text.into())
}

/// A hint at the dock's 11 px. Composed here: `Label::hint` is 12 px.
pub fn small_hint(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(11.0))
        .line_height(relative(1.55))
        .text_color(TOKENS.text_dim)
        .child(text.into())
}

/// The web's `data-catchlight-warning` box with its icon. Composed here:
/// `Label::warning` has no icon.
pub fn warning_box(text: impl Into<SharedString>) -> Div {
    let t = &TOKENS;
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
        .child(
            Icon::Warning
                .sized(px(14.0))
                .text_color(t.warn)
                .flex_none()
                .mt(px(3.0)),
        )
        .child(div().flex_1().min_w_0().child(text.into()))
}

/// `color-mix(in srgb, a N%, b)` with `a`'s share `amount`.
fn mix(a: Rgba, amount: f32, b: Rgba) -> Rgba {
    let blend = |x: f32, y: f32| x.mul_add(amount, y * (1.0 - amount));
    Rgba {
        r: blend(a.r, b.r),
        g: blend(a.g, b.g),
        b: blend(a.b, b.b),
        a: 1.0,
    }
}

/// A warning icon on a card or row whose tooltip is the messages. Composed
/// here: the library has no icon with a tooltip that is not a button.
pub fn warning_mark(key: impl Into<String>, warnings: &[String]) -> Option<AnyElement> {
    if warnings.is_empty() {
        return None;
    }
    Some(
        div()
            .id(id(key))
            .flex_none()
            .tooltip(tooltip(warnings.join("\n")))
            .child(Icon::Warning.sized(px(13.0)).text_color(TOKENS.warn))
            .into_any_element(),
    )
}

/// The panel's empty state, its icon named by the workbench.
pub fn empty_state(empty: &EmptyState) -> catchlight_ui::EmptyState {
    catchlight_ui::EmptyState::new(icon(empty.icon).unwrap_or(Icon::Warning), empty.title)
        .body(empty.text)
}

/// Why this build shows an extension's data as kept: the warning, then the
/// reader's reason.
pub fn unread(unread: &Unread) -> Div {
    column()
        .gap(px(6.0))
        .px(px(10.0))
        .pt(px(4.0))
        .child(warning_box(unread.text.clone()))
        .child(Label::hint(unread.why.clone()))
}

/// The folded list of an extension's warnings atop its panel; `open` is
/// the view's own choice once the person toggled it. Composed here: the
/// library's `Disclosure` is the inspector's section, not this summary in
/// the warning colour.
pub fn extension_warnings(
    key: &str,
    warnings: &ExtensionWarnings,
    open: Option<bool>,
    on_toggle: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Option<Div> {
    if warnings.messages.is_empty() {
        return None;
    }
    let t = &TOKENS;
    let open = open.unwrap_or(warnings.open);
    let chevron = Icon::Chevron.sized(px(12.0)).text_color(t.warn);
    let chevron = if open {
        chevron.with_transformation(catchlight_ui::gpui::Transformation::rotate(
            catchlight_ui::gpui::radians(std::f32::consts::FRAC_PI_2),
        ))
    } else {
        chevron
    };
    let summary = row()
        .id(id(format!("{key}-warnings")))
        .gap(px(6.0))
        .mb(px(6.0))
        .cursor_pointer()
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.warn)
        .child(Icon::Warning.sized(px(13.0)).text_color(t.warn))
        .child(warnings.summary.clone())
        .child(chevron)
        .on_click(move |_, window, cx| on_toggle(&!open, window, cx));
    let mut block = column().px(px(10.0)).items_start().child(summary);
    if open {
        block = block.child(
            div()
                .id(id(format!("{key}-warning-list")))
                .w_full()
                .max_h(px(120.0))
                .overflow_y_scroll()
                .child(
                    column()
                        .gap(px(6.0))
                        .pb(px(6.0))
                        .children(warnings.messages.iter().map(|m| warning_box(m.clone()))),
                ),
        );
    }
    Some(block)
}

/// A grid of as many columns as fit `min` wide each, as CSS
/// `repeat(auto-fill, minmax(min, 1fr))`. It learns its width as it is
/// drawn and redraws its view once when that changes the count.
#[derive(Debug, Clone)]
pub struct Columns {
    width: Rc<Cell<f32>>,
}

impl Default for Columns {
    fn default() -> Self {
        Self {
            width: Rc::new(Cell::new(0.0)),
        }
    }
}

impl Columns {
    /// How many columns of at least `min` with `gap` between fit.
    pub fn count(&self, min: Pixels, gap: Pixels) -> u16 {
        let width = self.width.get();
        let fit = ((width + gap.as_f32()) / (min.as_f32() + gap.as_f32())).floor();
        fit.clamp(1.0, 12.0) as u16
    }

    /// The grid, measuring itself; `view` is redrawn when its width moves
    /// the count.
    pub fn grid<V: 'static>(
        &self,
        view: WeakEntity<V>,
        min: Pixels,
        gap: Pixels,
        children: impl IntoIterator<Item = AnyElement>,
    ) -> Div {
        let cols = self.count(min, gap);
        let width = self.width.clone();
        let probe = canvas(
            move |bounds, _, cx| {
                let now = bounds.size.width.as_f32();
                if (now - width.get()).abs() > 0.5 {
                    width.set(now);
                    cx.defer(move |cx| {
                        view.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div()
            .relative()
            .grid()
            .grid_cols(cols)
            .w_full()
            .child(probe)
            .children(children)
    }
}
